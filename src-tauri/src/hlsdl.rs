//! Bộ tải HLS riêng cho "Bắt video trong trình duyệt" (kiểu IDM) — thay cho `ffmpeg -i playlist.m3u8` vì trang xem
//! phim hay làm khó trình tải:
//! - đoạn video ngụy trang đuôi `.html/.jpg/.png` và **chèn vài byte rác ở đầu đoạn** (trình phát JS của trang tự cắt) →
//!   ffmpeg báo "Invalid data found when processing input". Ở đây cắt tới mốc đồng bộ TS thật (`0x47` lặp mỗi 188 byte)
//!   / hộp MP4 đầu tiên (`moof`/`styp`…).
//! - tải **song song** (8 đoạn một lúc, giữ đúng thứ tự khi ghi) → phim 2 tiếng vài GB nhanh hơn nhiều so với ffmpeg tải
//!   lần lượt; mỗi đoạn thử lại 3 lần; thiếu một đoạn là báo lỗi (không tạo file thiếu âm thầm).
//! - mã hoá AES-128 (`#EXT-X-KEY:METHOD=AES-128`) tự giải; SAMPLE-AES / Widevine / FairPlay = DRM → báo không tải được.
//! - playlist master → bản băng thông cao nhất; bản có tiếng riêng (`#EXT-X-MEDIA:TYPE=AUDIO,URI=…`) tải cả hai rồi ghép.
//! Mọi request gửi kèm User-Agent / Referer / Origin của trình duyệt + cookie của cửa sổ trang (theo từng tên miền).

use futures_util::stream::{self, StreamExt};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::ipc::Channel;
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

/// Lấy cookie (dạng header `Cookie:`) cho một URL — từ cửa sổ trang.
pub type CookieFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct Ctx {
    client: reqwest::Client,
    referer: Option<String>,
    origin: Option<String>,
    cookie_fn: CookieFn,
    cookies: Arc<Mutex<HashMap<String, Option<String>>>>,
}

impl Ctx {
    pub fn new(ua: Option<String>, referer: Option<String>, origin: Option<String>, cookie_fn: CookieFn) -> Result<Self, String> {
        let mut b = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).connect_timeout(std::time::Duration::from_secs(15));
        if let Some(ua) = ua {
            b = b.user_agent(ua);
        }
        Ok(Ctx { client: b.build().map_err(|e| e.to_string())?, referer, origin, cookie_fn, cookies: Default::default() })
    }

    fn cookie_for(&self, url: &str) -> Option<String> {
        let host = tauri::Url::parse(url).ok()?.host_str()?.to_string();
        if let Some(c) = self.cookies.lock().unwrap().get(&host) {
            return c.clone();
        }
        let c = (self.cookie_fn)(url);
        self.cookies.lock().unwrap().insert(host, c.clone());
        c
    }

    /// GET có thử lại (3 lần, trừ 403/404/410). Lỗi: `__FORBIDDEN__` / `__STREAM_EXPIRED__` + dòng chi tiết.
    pub async fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut last = String::new();
        for attempt in 0..4u32 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(500 * attempt as u64)).await;
            }
            let mut rq = self.client.get(url);
            if let Some(r) = &self.referer {
                rq = rq.header("Referer", r);
            }
            if let Some(o) = &self.origin {
                rq = rq.header("Origin", o);
            }
            if let Some(c) = self.cookie_for(url) {
                rq = rq.header("Cookie", c);
            }
            match rq.send().await {
                Ok(r) => {
                    let st = r.status();
                    if st.is_success() {
                        match r.bytes().await {
                            Ok(b) => return Ok(b.to_vec()),
                            Err(e) => last = e.without_url().to_string(),
                        }
                    } else {
                        let host = tauri::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
                        let detail = format!("HTTP {} ({host})", st.as_u16());
                        match st.as_u16() {
                            401 | 403 => return Err(format!("__FORBIDDEN__\n{detail}")),
                            404 | 410 => return Err(format!("__STREAM_EXPIRED__\n{detail}")),
                            _ => last = detail,
                        }
                    }
                }
                Err(e) => last = e.without_url().to_string(),
            }
        }
        Err(format!("__NETWORK__\n{last}"))
    }
}

/// Thuộc tính kiểu `A=1,B="x,y",C=0x..` của thẻ HLS.
fn attrs(s: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    let mut rest = s;
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else { break };
        let k = rest[..eq].trim().trim_start_matches(',').trim().to_ascii_uppercase();
        let after = &rest[eq + 1..];
        let (v, next) = if let Some(q) = after.strip_prefix('"') {
            let end = q.find('"').unwrap_or(q.len());
            (q[..end].to_string(), q.get(end + 1..).unwrap_or(""))
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (after[..end].trim().to_string(), &after[end..])
        };
        m.insert(k, v);
        rest = next.trim_start_matches(',');
    }
    m
}

fn join(base: &str, rel: &str) -> String {
    tauri::Url::parse(base).and_then(|b| b.join(rel.trim())).map(|u| u.to_string()).unwrap_or_else(|_| rel.trim().to_string())
}

/// Playlist master → (URL bản băng thông cao nhất, URL tiếng riêng nếu có). Không phải master → None.
pub fn pick_variant(text: &str, base: &str) -> Option<(String, Option<String>)> {
    let mut audio: HashMap<String, String> = HashMap::new(); // GROUP-ID → URI (ưu tiên DEFAULT=YES)
    let mut best: Option<(u64, String, Option<String>)> = None;
    let mut pending: Option<(u64, Option<String>)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(a) = line.strip_prefix("#EXT-X-MEDIA:") {
            let a = attrs(a);
            if a.get("TYPE").map(String::as_str) == Some("AUDIO") {
                if let (Some(g), Some(u)) = (a.get("GROUP-ID"), a.get("URI")) {
                    if !audio.contains_key(g) || a.get("DEFAULT").map(String::as_str) == Some("YES") {
                        audio.insert(g.clone(), join(base, u));
                    }
                }
            }
        } else if let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let a = attrs(a);
            let bw = a.get("AVERAGE-BANDWIDTH").or(a.get("BANDWIDTH")).and_then(|b| b.parse().ok()).unwrap_or(0);
            pending = Some((bw, a.get("AUDIO").cloned()));
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some((bw, group)) = pending.take() {
                if best.as_ref().is_none_or(|b| bw >= b.0) {
                    best = Some((bw, join(base, line), group));
                }
            }
        }
    }
    let (_, url, group) = best?;
    Some((url, group.and_then(|g| audio.get(&g).cloned())))
}

#[derive(Clone, Debug, PartialEq)]
struct Key {
    uri: String,
    iv: Option<[u8; 16]>,
}

#[derive(Debug)]
struct Seg {
    uri: String,
    key: Option<Key>,
    seq: u64,
}

#[derive(Debug)]
struct Media {
    segs: Vec<Seg>,
    map: Option<String>,
    duration: f64,
}

fn parse_iv(s: &str) -> Option<[u8; 16]> {
    let h = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    if h.len() > 32 {
        return None;
    }
    let h = format!("{h:0>32}");
    let mut iv = [0u8; 16];
    for (i, b) in iv.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(iv)
}

fn parse_media(text: &str, base: &str) -> Result<Media, String> {
    let mut segs = Vec::new();
    let mut key: Option<Key> = None;
    let mut map = None;
    let mut seq: u64 = 0;
    let mut duration = 0.0;
    let mut pending = false;
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = v.trim().parse().unwrap_or(0);
        } else if let Some(a) = line.strip_prefix("#EXT-X-KEY:") {
            let a = attrs(a);
            match a.get("METHOD").map(|m| m.to_ascii_uppercase()).as_deref() {
                None | Some("NONE") => key = None,
                Some("AES-128") => {
                    let uri = a.get("URI").ok_or("Playlist thiếu URI khoá")?;
                    key = Some(Key { uri: join(base, uri), iv: a.get("IV").and_then(|v| parse_iv(v)) });
                }
                // SAMPLE-AES / SAMPLE-AES-CTR (Widevine, FairPlay) = DRM.
                Some(_) => return Err("__DRM__".into()),
            }
        } else if let Some(a) = line.strip_prefix("#EXT-X-MAP:") {
            map = attrs(a).get("URI").map(|u| join(base, u));
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            duration += v.split(',').next().and_then(|d| d.trim().parse::<f64>().ok()).unwrap_or(0.0);
            pending = true;
        } else if !line.is_empty() && !line.starts_with('#') && pending {
            segs.push(Seg { uri: join(base, line), key: key.clone(), seq });
            seq += 1;
            pending = false;
        }
    }
    if segs.is_empty() {
        return Err("Playlist không có đoạn video nào".into());
    }
    Ok(Media { segs, map, duration })
}

/// Bỏ byte rác trước dữ liệu thật: TS → mốc `0x47` lặp ở +188, +376; fMP4 → hộp `moof/styp/sidx/ftyp/moov` đầu tiên.
fn strip_junk(b: &[u8], fmp4: bool) -> &[u8] {
    let lim = b.len().min(256 * 1024);
    if fmp4 {
        for i in 4..lim.saturating_sub(4) {
            let n = &b[i..i + 4];
            if n == b"moof" || n == b"styp" || n == b"sidx" || n == b"ftyp" || n == b"moov" || n == b"emsg" {
                return &b[i - 4..];
            }
        }
        return b;
    }
    let sync = |i: usize| b[i] == 0x47 && i + 376 < b.len() && b[i + 188] == 0x47 && b[i + 376] == 0x47;
    if b.len() > 376 && sync(0) {
        return b;
    }
    (0..lim).find(|&i| sync(i)).map(|i| &b[i..]).unwrap_or(b)
}

fn decrypt(data: &mut Vec<u8>, key: &[u8], iv: &[u8; 16]) -> Result<(), String> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    type Dec = cbc::Decryptor<aes::Aes128>;
    if key.len() != 16 {
        return Err("Khoá AES không hợp lệ".into());
    }
    let len = data.len() - data.len() % 16;
    data.truncate(len);
    let out = Dec::new(key.into(), iv.into()).decrypt_padded_mut::<Pkcs7>(data).map(|p| p.len());
    match out {
        Ok(n) => data.truncate(n),
        // Đoạn không có padding chuẩn → giải không padding (giữ nguyên độ dài).
        Err(_) => {
            use aes::cipher::block_padding::NoPadding;
            let mut d2 = data.clone();
            Dec::new(key.into(), iv.into()).decrypt_padded_mut::<NoPadding>(&mut d2).map_err(|_| "Giải mã AES lỗi".to_string())?;
            *data = d2;
        }
    }
    Ok(())
}

/// Tải một playlist media vào `out` (đoạn nối liền nhau). `progress(done, total)`.
async fn fetch_media(ctx: &Ctx, url: &str, out: &Path, cancel: &Notify, progress: &(dyn Fn(usize, usize) + Sync)) -> Result<f64, String> {
    let text = String::from_utf8_lossy(&ctx.get(url).await?).into_owned();
    let m = parse_media(&text, url)?;
    let fmp4 = m.map.is_some();
    let keys: Arc<tokio::sync::Mutex<HashMap<String, Vec<u8>>>> = Default::default();
    let total = m.segs.len();
    let mut f = tokio::fs::File::create(out).await.map_err(|e| e.to_string())?;
    if let Some(map) = &m.map {
        let init = ctx.get(map).await?;
        f.write_all(strip_junk(&init, true)).await.map_err(|e| e.to_string())?;
    }
    let mut st = stream::iter(m.segs.into_iter().map(|s| {
        let (ctx, keys) = (ctx.clone(), keys.clone());
        async move {
            let mut data = ctx.get(&s.uri).await?;
            if let Some(k) = &s.key {
                let kb = {
                    let mut g = keys.lock().await;
                    if let Some(v) = g.get(&k.uri) {
                        v.clone()
                    } else {
                        let v = ctx.get(&k.uri).await?;
                        g.insert(k.uri.clone(), v.clone());
                        v
                    }
                };
                let iv = k.iv.unwrap_or_else(|| {
                    let mut iv = [0u8; 16];
                    iv[8..].copy_from_slice(&s.seq.to_be_bytes());
                    iv
                });
                decrypt(&mut data, &kb, &iv)?;
            }
            let body = strip_junk(&data, fmp4).to_vec();
            Ok::<Vec<u8>, String>(body)
        }
    }))
    .buffered(8);
    let mut done = 0usize;
    loop {
        tokio::select! {
            x = st.next() => match x {
                None => break,
                Some(Ok(b)) => {
                    f.write_all(&b).await.map_err(|e| e.to_string())?;
                    done += 1;
                    progress(done, total);
                }
                Some(Err(e)) => return Err(e),
            },
            _ = cancel.notified() => return Err("__CANCELLED__".into()),
        }
    }
    f.flush().await.map_err(|e| e.to_string())?;
    Ok(m.duration)
}

/// Tải luồng HLS `url` vào thư mục `dir`: trả (file hình [+tiếng], file tiếng riêng nếu có).
/// `progress`: 0..1 theo số đoạn (hình chiếm phần lớn khi có tiếng riêng).
pub async fn download(ctx: &Ctx, url: &str, dir: &Path, cancel: Arc<Notify>, progress: Channel<f64>) -> Result<(std::path::PathBuf, Option<std::path::PathBuf>), String> {
    let text = String::from_utf8_lossy(&ctx.get(url).await?).into_owned();
    let (media_url, audio_url) = match pick_variant(&text, url) {
        Some(v) => v,
        None => (url.to_string(), None),
    };
    let share = if audio_url.is_some() { 0.85 } else { 1.0 };
    let video = dir.join("stream.ts");
    let p1 = progress.clone();
    fetch_media(ctx, &media_url, &video, &cancel, &move |d, t| {
        let _ = p1.send(d as f64 / t as f64 * share);
    })
    .await?;
    let audio = match audio_url {
        Some(a) => {
            let path = dir.join("audio.ts");
            let p2 = progress.clone();
            fetch_media(ctx, &a, &path, &cancel, &move |d, t| {
                let _ = p2.send(share + d as f64 / t as f64 * (1.0 - share));
            })
            .await?;
            Some(path)
        }
        None => None,
    };
    Ok((video, audio))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_pick() {
        let m = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"en\",DEFAULT=YES,URI=\"a/en.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,AUDIO=\"aud\"\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1920x1080,CODECS=\"avc1.64,mp4a\",AUDIO=\"aud\"\nhi/index.m3u8\n";
        let (v, a) = pick_variant(m, "https://x.com/p/master.m3u8?t=1").unwrap();
        assert_eq!(v, "https://x.com/p/hi/index.m3u8");
        assert_eq!(a.as_deref(), Some("https://x.com/p/a/en.m3u8"));
        assert!(pick_variant("#EXTM3U\n#EXTINF:4,\na.ts\n", "https://x.com/").is_none());
    }

    #[test]
    fn media_parse() {
        let t = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:5\n#EXTINF:4.0,\nseg000.html?si=0\n#EXT-X-KEY:METHOD=AES-128,URI=\"/k.key\",IV=0x01\n#EXTINF:6,\nhttps://cdn.y/seg001.html\n#EXT-X-ENDLIST\n";
        let m = parse_media(t, "https://x.com/pl/playlist.m3u8").unwrap();
        assert_eq!(m.segs.len(), 2);
        assert_eq!(m.segs[0].uri, "https://x.com/pl/seg000.html?si=0");
        assert_eq!((m.segs[0].seq, m.segs[1].seq), (5, 6));
        assert!(m.segs[0].key.is_none());
        let k = m.segs[1].key.as_ref().unwrap();
        assert_eq!(k.uri, "https://x.com/k.key");
        assert_eq!(k.iv.unwrap()[15], 1);
        assert_eq!(m.duration, 10.0);
        assert_eq!(parse_media("#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://a\"\n#EXTINF:4,\na.ts\n", "https://x/").unwrap_err(), "__DRM__");
    }

    #[test]
    fn junk_strip() {
        // 8 byte "PNG" giả + 3 gói TS.
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        for _ in 0..3 {
            let mut p = vec![0u8; 188];
            p[0] = 0x47;
            b.extend(p);
        }
        assert_eq!(strip_junk(&b, false).len(), 188 * 3);
        let clean = &b[8..];
        assert_eq!(strip_junk(clean, false).len(), 188 * 3);
        let mut f = b"GARBAGE".to_vec();
        f.extend([0, 0, 0, 16]);
        f.extend(b"moof");
        f.extend([0u8; 8]);
        assert_eq!(&strip_junk(&f, true)[4..8], b"moof");
    }

    #[test]
    fn aes_roundtrip() {
        use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        let key = [7u8; 16];
        let iv = [3u8; 16];
        let plain = b"hello hls segment data!!".to_vec();
        let mut buf = vec![0u8; 32];
        buf[..plain.len()].copy_from_slice(&plain);
        let ct = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &iv.into()).encrypt_padded_mut::<Pkcs7>(&mut buf, plain.len()).unwrap().to_vec();
        let mut d = ct;
        decrypt(&mut d, &key, &iv).unwrap();
        assert_eq!(d, plain);
    }
}
