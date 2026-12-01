//! "Bắt video từ trang" (app Video Translate) — cho trang yt-dlp không đọc được (trình phát JavaScript / iframe, trang
//! xem phim, Cloudflare chặn trình tải): mở trang trong cửa sổ trình duyệt THẬT của app (WebView2), người dùng bấm Play,
//! app nghe mọi phản hồi mạng của cửa sổ đó (`WebResourceResponseReceived` của WebView2 — gồm cả iframe khác tên miền)
//! và nhận ra luồng video: HLS (`.m3u8`), DASH (`.mpd`), file `.mp4/.webm…`. UI chọn một luồng → `media_download_stream`
//! tải bằng ffmpeg với đúng Referer / User-Agent / cookie của cửa sổ đó (trang tin như chính trình duyệt).
//!
//! An toàn: trang ngoài là mã không tin cậy — cửa sổ `sniff-*` KHÔNG được cấp quyền gọi lệnh nào của app (không có
//! capability cho remote URL), cửa sổ bật lên (quảng cáo) bị chặn. App chỉ ĐỌC URL + header của phản hồi.

use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    pub url: String,
    /// hls | dash | file
    pub kind: String,
    pub mime: String,
    /// Byte (file: Content-Range / Content-Length).
    pub size: Option<u64>,
    /// HLS: thời lượng (giây, playlist media) / số bản chất lượng + độ phân giải cao nhất (playlist master).
    pub duration: Option<f64>,
    pub variants: Option<u32>,
    pub height: Option<u32>,
    /// HLS mã hoá kiểu DRM (SAMPLE-AES / Widevine / FairPlay) — ffmpeg không giải được.
    pub drm: bool,
    pub referer: Option<String>,
    pub origin: Option<String>,
    pub ua: Option<String>,
    /// Playlist master: URL các bản con (để lấy thời lượng từ bản con đã bắt).
    #[serde(skip)]
    pub children: Vec<String>,
}

/// URL bỏ query / fragment (token trong query hay đổi giữa các lần tải).
fn bare(u: &str) -> &str {
    u.split(['?', '#']).next().unwrap_or(u)
}

struct Sess {
    owner: String,
    streams: Vec<Stream>,
    seen: HashSet<String>,
    title: String,
}

fn sessions() -> &'static Mutex<HashMap<String, Sess>> {
    static S: OnceLock<Mutex<HashMap<String, Sess>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SniffEvent {
    label: String,
    title: String,
    streams: Vec<Stream>,
    closed: bool,
}

/// URL + Content-Type → loại luồng (None = không phải video đáng bắt: đoạn .ts/.m4s, ảnh, script…).
fn classify(url: &str, mime: &str) -> Option<&'static str> {
    let low = url.to_ascii_lowercase();
    if !(low.starts_with("http://") || low.starts_with("https://")) {
        return None;
    }
    let path = low.split(['?', '#']).next().unwrap_or("");
    let mime = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ends = |exts: &[&str]| exts.iter().any(|e| path.ends_with(e));
    if mime.contains("mpegurl") || ends(&[".m3u8", ".m3u"]) {
        return Some("hls");
    }
    if mime == "application/dash+xml" || ends(&[".mpd"]) {
        return Some("dash");
    }
    // Đoạn nhỏ của HLS / DASH — bỏ (đã bắt playlist).
    if ends(&[".ts", ".m4s", ".aac", ".vtt", ".key"]) || mime == "video/mp2t" || mime.contains("iso.segment") {
        return None;
    }
    if mime.starts_with("video/") || ends(&[".mp4", ".m4v", ".webm", ".mov", ".mkv", ".flv"]) {
        return Some("file");
    }
    None
}

/// Đọc nhanh nội dung playlist HLS: master (số bản, độ phân giải cao nhất) / media (tổng thời lượng), DRM.
fn hls_info(s: &mut Stream, text: &str) {
    if !text.trim_start().starts_with("#EXTM3U") {
        return;
    }
    let up = text.to_ascii_uppercase();
    s.drm = up.contains("METHOD=SAMPLE-AES") || up.contains("KEYFORMAT=\"COM.APPLE.STREAMINGKEYDELIVERY\"") || up.contains("WIDEVINE") || up.contains("EDEF8BA9");
    let mut variants = 0u32;
    let mut height = 0u32;
    let mut dur = 0.0f64;
    let mut next_is_child = false;
    for line in text.lines().map(str::trim) {
        if next_is_child && !line.is_empty() && !line.starts_with('#') {
            next_is_child = false;
            if let Ok(u) = tauri::Url::parse(&s.url).and_then(|b| b.join(line)) {
                s.children.push(u.to_string());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            variants += 1;
            next_is_child = true;
            if let Some(r) = rest.split(',').find_map(|kv| kv.trim().strip_prefix("RESOLUTION=")) {
                if let Some(h) = r.split('x').nth(1).and_then(|h| h.trim().parse::<u32>().ok()) {
                    height = height.max(h);
                }
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            dur += rest.split(',').next().and_then(|d| d.trim().parse::<f64>().ok()).unwrap_or(0.0);
        }
    }
    if variants > 0 {
        s.variants = Some(variants);
        s.height = (height > 0).then_some(height);
    } else if dur > 0.0 {
        s.duration = Some(dur);
    }
}

fn emit(app: &AppHandle, label: &str, closed: bool) {
    let (owner, ev) = {
        let g = sessions().lock().unwrap();
        let Some(s) = g.get(label) else { return };
        (s.owner.clone(), SniffEvent { label: label.into(), title: s.title.clone(), streams: s.streams.clone(), closed })
    };
    let _ = app.emit_to(owner.as_str(), "sniff-media", ev);
}

/// Thêm luồng (bỏ trùng URL) → báo UI + đổi tiêu đề cửa sổ trang (người dùng biết đã bắt được, quay lại app chọn).
fn add_stream(app: &AppHandle, label: &str, s: Stream) {
    let n = {
        let mut g = sessions().lock().unwrap();
        let Some(sess) = g.get_mut(label) else { return };
        if let Some(old) = sess.streams.iter_mut().find(|x| x.url == s.url) {
            // Cập nhật thông tin đọc được sau (nội dung playlist về muộn hơn header).
            if s.variants.is_some() || s.duration.is_some() || s.drm {
                *old = s;
            } else {
                return;
            }
        } else {
            if !sess.seen.insert(s.url.clone()) || sess.streams.len() >= 60 {
                return;
            }
            sess.streams.push(s);
        }
        // Playlist master chưa có thời lượng → lấy của bản con dài nhất đã bắt (để xếp hạng / hiện %).
        let durs: Vec<(String, f64)> = sess.streams.iter().filter_map(|x| x.duration.map(|d| (bare(&x.url).to_string(), d))).collect();
        for m in sess.streams.iter_mut().filter(|x| x.variants.is_some() && x.duration.is_none()) {
            let d = m.children.iter().filter_map(|c| durs.iter().find(|(u, _)| u == bare(c)).map(|(_, d)| *d)).fold(0.0f64, f64::max);
            if d > 0.0 {
                m.duration = Some(d);
            }
        }
        sess.streams.len()
    };
    emit(app, label, false);
    if let Some(w) = app.get_webview_window(label) {
        let t = format!("DevStation — {n} video stream(s) captured · return to Video Translate to pick one");
        // Không gọi set_title ngay trong callback COM (đang ở luồng giao diện) — đẩy sang luồng khác.
        std::thread::spawn(move || {
            let _ = w.set_title(&t);
        });
    }
}

#[cfg(windows)]
fn install(app: AppHandle, label: String, wv: tauri::webview::PlatformWebview) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows_core::{Interface, PWSTR};

    unsafe fn header_req(h: &ICoreWebView2HttpRequestHeaders, name: &str) -> Option<String> {
        let mut v = PWSTR::null();
        let n = windows_core::HSTRING::from(name);
        h.GetHeader(&n, &mut v).ok()?;
        Some(take_pwstr(v)).filter(|s| !s.is_empty())
    }
    unsafe fn header_resp(h: &ICoreWebView2HttpResponseHeaders, name: &str) -> Option<String> {
        let mut v = PWSTR::null();
        let n = windows_core::HSTRING::from(name);
        h.GetHeader(&n, &mut v).ok()?;
        Some(take_pwstr(v)).filter(|s| !s.is_empty())
    }

    let res = (|| -> windows_core::Result<()> {
        let core = unsafe { wv.controller().CoreWebView2()? };
        let core2: ICoreWebView2_2 = core.cast()?;
        let mut token = 0i64;
        let (app2, label2) = (app.clone(), label.clone());
        unsafe {
            core2.add_WebResourceResponseReceived(
                &WebResourceResponseReceivedEventHandler::create(Box::new(move |webview, args| {
                    let Some(args) = args else { return Ok(()) };
                    let req = args.Request()?;
                    let mut uri = PWSTR::null();
                    req.Uri(&mut uri)?;
                    let url = take_pwstr(uri);
                    let resp = args.Response()?;
                    let mut status = 0i32;
                    resp.StatusCode(&mut status)?;
                    if !(200..300).contains(&status) {
                        return Ok(());
                    }
                    let rh = resp.Headers()?;
                    let mime = header_resp(&rh, "Content-Type").unwrap_or_default();
                    let Some(kind) = classify(&url, &mime) else { return Ok(()) };
                    let qh = req.Headers()?;
                    // Dung lượng chỉ có nghĩa với file video (playlist HLS/DASH chỉ vài KB).
                    let size = if kind != "file" { None } else { header_resp(&rh, "Content-Range")
                        .and_then(|r| r.rsplit('/').next().and_then(|t| t.trim().parse::<u64>().ok()))
                        .or_else(|| header_resp(&rh, "Content-Length").and_then(|l| l.trim().parse::<u64>().ok())) };
                    // File nhỏ (< 300 KB) thường là quảng cáo / ảnh động — bỏ.
                    if kind == "file" && size.is_some_and(|s| s < 300_000) {
                        return Ok(());
                    }
                    let s = Stream {
                        url,
                        kind: kind.into(),
                        mime,
                        size,
                        referer: header_req(&qh, "Referer"),
                        origin: header_req(&qh, "Origin"),
                        ua: header_req(&qh, "User-Agent"),
                        ..Default::default()
                    };
                    if let Some(wv) = webview {
                        let mut t = PWSTR::null();
                        if wv.DocumentTitle(&mut t).is_ok() {
                            let t = take_pwstr(t);
                            if let Some(sess) = sessions().lock().unwrap().get_mut(&label2) {
                                if !t.is_empty() {
                                    sess.title = t;
                                }
                            }
                        }
                    }
                    if kind == "hls" {
                        // Đọc nội dung playlist (nhỏ) để biết master / thời lượng / DRM.
                        let (app3, label3, s2) = (app2.clone(), label2.clone(), s.clone());
                        let _ = resp.GetContent(&WebResourceResponseViewGetContentCompletedHandler::create(Box::new(move |hr, stream| {
                            let mut s2 = s2;
                            if hr.is_ok() {
                                if let Some(st) = stream {
                                    let mut buf = vec![0u8; 256 * 1024];
                                    let mut read = 0u32;
                                    if st.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut read)).is_ok() {
                                        hls_info(&mut s2, &String::from_utf8_lossy(&buf[..read as usize]));
                                    }
                                }
                            }
                            add_stream(&app3, &label3, s2);
                            Ok(())
                        })));
                        return Ok(());
                    }
                    add_stream(&app2, &label2, s);
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    })();
    if let Err(e) = res {
        eprintln!("sniff: không gắn được bộ nghe mạng: {e}");
    }
}

/// Mở `url` trong cửa sổ trình duyệt riêng `sniff-<n>` và bắt luồng video. Trả nhãn cửa sổ.
#[tauri::command]
pub async fn sniff_open(app: AppHandle, window: tauri::Window, url: String) -> Result<String, String> {
    let u = url.trim();
    let parsed: tauri::Url = u.parse().map_err(|_| "__BAD_URL__".to_string())?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("__BAD_URL__".into());
    }
    static N: AtomicU64 = AtomicU64::new(1);
    let label = format!("sniff-{}", N.fetch_add(1, Ordering::Relaxed));
    sessions().lock().unwrap().insert(label.clone(), Sess { owner: window.label().to_string(), streams: Vec::new(), seen: HashSet::new(), title: String::new() });
    let host = parsed.host_str().unwrap_or("").to_string();
    let w = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(parsed))
        .title(format!("DevStation — Capture video · {host} · press Play on the video"))
        .inner_size(1200.0, 820.0)
        // Trang xem phim hay bật cửa sổ quảng cáo khi bấm Play → chặn mọi cửa sổ mới.
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build()
        .map_err(|e| {
            sessions().lock().unwrap().remove(&label);
            e.to_string()
        })?;
    #[cfg(windows)]
    {
        let (a, l) = (app.clone(), label.clone());
        w.with_webview(move |pw| install(a, l, pw)).map_err(|e| e.to_string())?;
    }
    let (a, l) = (app.clone(), label.clone());
    w.on_window_event(move |ev| {
        if let tauri::WindowEvent::Destroyed = ev {
            emit(&a, &l, true);
            sessions().lock().unwrap().remove(&l);
        }
    });
    crate::owners::track(&app, window.label(), crate::owners::Kind::Sniff, &label);
    let _ = w.set_focus();
    Ok(label)
}

#[tauri::command]
pub fn sniff_close(app: AppHandle, label: String) {
    if !label.starts_with("sniff-") {
        return;
    }
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.destroy();
    }
}

/// Cookie của cửa sổ trang cho `url` dạng header `Cookie:` (bộ tải HLS riêng gọi theo từng tên miền).
pub(crate) fn cookie_header(app: &AppHandle, label: &str, url: &str) -> Option<String> {
    let w = app.get_webview_window(label)?;
    let list = w.cookies_for_url(url.parse().ok()?).ok()?;
    let v: Vec<String> = list.iter().filter(|c| !c.value().contains(['\r', '\n', ';'])).map(|c| format!("{}={}", c.name(), c.value())).collect();
    (!v.is_empty()).then(|| v.join("; "))
}

/// Cookie của cửa sổ trang cho `url`, dạng chuỗi cho tuỳ chọn `-cookies` của ffmpeg (mỗi cookie một dòng kiểu
/// Set-Cookie, có domain → ffmpeg chỉ gửi đúng tên miền, kể cả khi đoạn video nằm ở máy chủ khác).
pub(crate) fn ffmpeg_cookies(app: &AppHandle, label: &str, url: &str) -> Option<String> {
    let w = app.get_webview_window(label)?;
    let u: tauri::Url = url.parse().ok()?;
    let host = u.host_str()?.to_string();
    let list = w.cookies_for_url(u).ok()?;
    let lines: Vec<String> = list
        .iter()
        .filter(|c| !c.value().contains(['\r', '\n']))
        .map(|c| {
            let domain = c.domain().map(|d| d.trim_start_matches('.').to_string()).unwrap_or_else(|| host.clone());
            format!("{}={}; path={}; domain={}", c.name(), c.value(), c.path().unwrap_or("/"), domain)
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_urls() {
        assert_eq!(classify("https://a.com/v/master.m3u8?t=1", ""), Some("hls"));
        assert_eq!(classify("https://a.com/play", "application/vnd.apple.mpegurl"), Some("hls"));
        assert_eq!(classify("https://a.com/x.mpd", ""), Some("dash"));
        assert_eq!(classify("https://a.com/seg-1.ts", "video/mp2t"), None);
        assert_eq!(classify("https://a.com/v.mp4", "video/mp4"), Some("file"));
        assert_eq!(classify("https://a.com/x.js", "application/javascript"), None);
        assert_eq!(classify("blob:https://a.com/1", "video/mp4"), None);
    }

    #[test]
    fn hls_master_and_media() {
        let mut s = Stream { url: "https://a.com/v/master.m3u8?t=1".into(), ..Default::default() };
        hls_info(&mut s, "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1920x1080\nhi.m3u8\n");
        assert_eq!((s.variants, s.height, s.drm), (Some(2), Some(1080), false));
        assert_eq!(s.children, ["https://a.com/v/low.m3u8", "https://a.com/v/hi.m3u8"]);
        let mut m = Stream::default();
        hls_info(&mut m, "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:10.0,\na.ts\n#EXTINF:5.5,\nb.ts\n#EXT-X-ENDLIST\n");
        assert_eq!((m.duration, m.drm), (Some(15.5), false));
        let mut d = Stream::default();
        hls_info(&mut d, "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n#EXTINF:4,\na.ts\n");
        assert!(d.drm);
    }
}
