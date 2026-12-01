//! Đọc **phụ đề in sẵn trên hình** (hardsub) bằng OCR của Windows (`Windows.Media.Ocr` — có sẵn trong Windows 10+,
//! không AI đám mây, không thư viện ngoài).
//!
//! Vì sao: video đã có phụ đề in cứng (vd. anime có sẵn phụ đề tiếng Anh) mà nhận dạng giọng nói (Vosk) nghe nhầm
//! — nhất là tiếng Nhật có nhạc nền — thì dịch từ chữ trên hình chính xác hơn nhiều.
//!
//! Cách làm: ffmpeg cắt dải dưới (hoặc trên) của khung hình, 4 khung/giây, thang xám, cỡ cố định → đọc từng khung từ
//! stdout → **lọc chữ phụ đề** (điểm sáng có viền tối quanh nó — kiểu phụ đề chữ trắng/vàng viền đen; nền sáng không
//! viền bị bỏ) → so với khung trước, giống thì dùng lại chữ cũ (chỉ OCR khi phụ đề đổi) → OCR song song nhiều luồng
//! → gộp các khung liên tiếp cùng câu thành một câu phụ đề có mốc thời gian.

use serde::Serialize;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use tauri::ipc::Channel;
use tauri::Manager;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Khung/giây lấy mẫu.
const FPS: f64 = 4.0;
/// Bề rộng khung đem OCR (chữ phụ đề video 1080p cao ~30px ở cỡ này — vừa cho OCR, đủ nhanh).
const TW: usize = 1280;
/// Phần chiều cao khung hình chứa phụ đề.
const BAND: f64 = 0.3;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct OcrCue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OcrEvent {
    Progress { ratio: f64 },
}

#[derive(Serialize)]
pub struct OcrLang {
    pub tag: String,
    pub name: String,
}

/// Ngôn ngữ OCR cài trên máy (Windows: gói ngôn ngữ có tính năng OCR).
#[tauri::command]
pub async fn ocr_langs() -> Result<Vec<OcrLang>, String> {
    tauri::async_runtime::spawn_blocking(|| imp::langs()).await.map_err(|e| e.to_string())?
}

/// Đọc phụ đề in sẵn. `lang`: en | ja… (tiền tố thẻ ngôn ngữ). `region`: bottom | top. `width/height`: kích thước
/// video (tính tỉ lệ dải cắt). Huỷ bằng `stt_cancel(id)` (dùng chung bảng job với nhận dạng giọng nói).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ocr_subs(
    window: tauri::Window,
    id: String,
    input: String,
    lang: String,
    region: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<f64>,
    on_event: Channel<OcrEvent>,
) -> Result<Vec<OcrCue>, String> {
    let cancel = crate::stt::job_start(&id);
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Stt, &id);
    let top = region.as_deref() == Some("top");
    let res = tauri::async_runtime::spawn_blocking(move || run(&input, &lang, top, width, height, duration, &cancel, &on_event))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    crate::stt::job_end(&id);
    res
}

/// Chiều cao dải cắt sau khi thu về bề rộng `TW` (số chẵn).
fn band_height(w: Option<u32>, h: Option<u32>) -> usize {
    let (w, h) = match (w, h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w as f64, h as f64),
        _ => (16.0, 9.0),
    };
    let th = (TW as f64 * h * BAND / w).round() as usize;
    (th.clamp(64, 1200) / 2) * 2
}

#[allow(clippy::too_many_arguments)]
fn run(input: &str, lang: &str, top: bool, w: Option<u32>, h: Option<u32>, duration: Option<f64>, cancel: &Arc<AtomicBool>, ev: &Channel<OcrEvent>) -> Result<Vec<OcrCue>, String> {
    // Kiểm ngôn ngữ OCR trước khi chạy ffmpeg (máy thiếu gói ngôn ngữ → báo ngay).
    let tag = imp::pick_lang(lang)?;
    let th = band_height(w, h);
    let ff = crate::media::ffmpeg_path().ok_or("__NEED_FFMPEG__")?;
    let y = if top { "0".to_string() } else { format!("ih*{}", 1.0 - BAND) };
    // -skip_frame noref: bỏ giải mã khung không làm tham chiếu (B-frame) — nhanh ~30%, phụ đề hiện ≥1s nên không mất câu.
    let vf = format!("fps={FPS},crop=iw:ih*{BAND}:0:{y},scale={TW}:{th},format=gray");
    let mut cmd = std::process::Command::new(ff);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-skip_frame", "noref", "-i", input, "-an", "-sn", "-dn", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Không chạy được ffmpeg: {e}"))?;
    crate::procjob::adopt(Some(child.id()));
    let mut out = child.stdout.take().ok_or("ffmpeg: không có stdout")?;
    let mut err_pipe = child.stderr.take();
    let err_th = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(e) = err_pipe.as_mut() {
            let _ = e.read_to_end(&mut b);
        }
        String::from_utf8_lossy(&b).trim().to_string()
    });

    // Luồng OCR: số lõi / 2, 1..4 (mỗi lượt OCR một khung ~20–60ms, ffmpeg giải mã cũng cần CPU).
    let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).div_ceil(2).clamp(1, 4);
    let (job_tx, job_rx) = mpsc::sync_channel::<(usize, Vec<u8>)>(n * 2);
    let job_rx = Arc::new(std::sync::Mutex::new(job_rx));
    let (res_tx, res_rx) = mpsc::channel::<(usize, Result<String, String>)>();
    let mut workers = Vec::new();
    for _ in 0..n {
        let rx = job_rx.clone();
        let tx = res_tx.clone();
        let tag = tag.clone();
        let cancel = cancel.clone();
        workers.push(std::thread::spawn(move || {
            let eng = match imp::Engine::new(&tag) {
                Ok(e) => e,
                Err(e) => {
                    let _ = tx.send((usize::MAX, Err(e)));
                    return;
                }
            };
            loop {
                let job = rx.lock().unwrap().recv();
                let Ok((g, img)) = job else { break };
                if cancel.load(Ordering::Relaxed) {
                    continue;
                }
                let _ = tx.send((g, eng.recognize(&img, TW, th)));
            }
        }));
    }
    drop(res_tx);

    // Đọc khung, lọc chữ, so với khung trước → nhóm (mỗi nhóm = một lần OCR).
    let fsz = TW * th;
    let mut buf = vec![0u8; fsz];
    let mut samples: Vec<Option<usize>> = Vec::new(); // nhóm của từng khung (None = không có chữ)
    let mut groups = 0usize;
    let mut prev: Option<(Vec<u8>, usize, usize)> = None; // (mặt nạ, số điểm chữ, nhóm)
    let mut prev_raw: Option<Vec<u8>> = None;
    let mut fail: Option<String> = None;
    let total = duration.filter(|d| *d > 0.0);
    let mut last_emit = std::time::Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            fail = Some("__CANCELLED__".into());
            break;
        }
        if read_full(&mut out, &mut buf).is_err() {
            break;
        }
        // Chữ phụ đề ĐỨNG YÊN: chỉ giữ điểm có trong cả khung này và khung trước — nền anime chuyển động (nét vẽ
        // đen cạnh mảng sáng cũng qua được bộ lọc viền) bị loại → ít rác, ít lần OCR.
        let (raw, _) = text_mask(&buf, TW, th);
        let (mask, cnt) = match prev_raw.as_ref() {
            Some(pr) => {
                let m: Vec<u8> = raw.iter().zip(pr).map(|(a, b)| a & b).collect();
                let c = m.iter().filter(|&&x| x != 0).count();
                (m, c)
            }
            None => (vec![0u8; raw.len()], 0),
        };
        prev_raw = Some(raw);
        let g = if cnt < MIN_TEXT_PX {
            prev = None;
            None
        } else if let Some((_, _, pg)) = prev.as_ref().filter(|(pm, pc, _)| same_mask(pm, *pc, &mask, cnt)) {
            Some(*pg)
        } else {
            let g = groups;
            groups += 1;
            // Ảnh đem OCR: chữ đen trên nền trắng (OCR đọc tốt nhất kiểu này).
            let img: Vec<u8> = mask.iter().map(|&m| if m != 0 { 0 } else { 255 }).collect();
            if job_tx.send((g, img)).is_err() {
                break;
            }
            prev = Some((mask, cnt, g));
            Some(g)
        };
        samples.push(g);
        if last_emit.elapsed().as_millis() >= 300 {
            last_emit = std::time::Instant::now();
            if let Some(t) = total {
                let _ = ev.send(OcrEvent::Progress { ratio: ((samples.len() as f64 / FPS) / t).min(0.99) });
            }
        }
    }
    drop(job_tx);
    if fail.is_some() {
        let _ = child.kill();
    }
    let status = child.wait();
    let ff_err = err_th.join().unwrap_or_default();
    let mut texts: Vec<String> = vec![String::new(); groups];
    for (g, r) in res_rx {
        match r {
            Ok(t) if g < groups => texts[g] = t,
            Ok(_) => {}
            Err(e) => {
                if fail.is_none() {
                    fail = Some(e);
                }
            }
        }
    }
    for w in workers {
        let _ = w.join();
    }
    if let Some(e) = fail {
        return Err(e);
    }
    if samples.is_empty() {
        let ok = status.map(|s| s.success()).unwrap_or(false);
        return Err(if ff_err.is_empty() || ok { "ffmpeg không đọc được khung hình nào".into() } else { ff_err });
    }
    if std::env::var("DS_OCR_STATS").is_ok() {
        eprintln!("[ocr] khung={} có-chữ={} lần-OCR={}", samples.len(), samples.iter().filter(|g| g.is_some()).count(), groups);
    }
    let cjk = tag.starts_with("ja") || tag.starts_with("zh") || tag.starts_with("ko");
    let seq: Vec<String> = samples.iter().map(|g| g.map(|g| clean_text(&texts[g], cjk)).unwrap_or_default()).collect();
    Ok(build_cues(&seq, 1.0 / FPS, cjk))
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<()> {
    r.read_exact(buf)
}

/// Ít hơn chừng này điểm chữ → coi như khung không có phụ đề.
const MIN_TEXT_PX: usize = 120;

/// Mặt nạ chữ phụ đề: điểm SÁNG (≥ 185 — trắng, vàng) có điểm TỐI (≤ 70, viền) trong bán kính 5 điểm.
/// Phụ đề chữ sáng viền đen giữ lại nguyên; mảng nền sáng (trời, áo trắng) không có viền đen sát bên → bỏ.
fn text_mask(g: &[u8], w: usize, h: usize) -> (Vec<u8>, usize) {
    const R: usize = 5;
    // Giãn mặt nạ điểm tối theo ngang rồi dọc (max lọc hộp tách được).
    let dark: Vec<u8> = g.iter().map(|&p| (p <= 70) as u8).collect();
    let mut hor = vec![0u8; w * h];
    for y in 0..h {
        let row = &dark[y * w..(y + 1) * w];
        // Tổng tiền tố để biết đoạn [x-R, x+R] có điểm tối không.
        let mut pre = vec![0u32; w + 1];
        for x in 0..w {
            pre[x + 1] = pre[x] + row[x] as u32;
        }
        for x in 0..w {
            let a = x.saturating_sub(R);
            let b = (x + R + 1).min(w);
            hor[y * w + x] = (pre[b] > pre[a]) as u8;
        }
    }
    let mut mask = vec![0u8; w * h];
    let mut cnt = 0;
    let mut col = vec![0u32; h + 1];
    for x in 0..w {
        for y in 0..h {
            col[y + 1] = col[y] + hor[y * w + x] as u32;
        }
        for y in 0..h {
            if g[y * w + x] >= 185 {
                let a = y.saturating_sub(R);
                let b = (y + R + 1).min(h);
                if col[b] > col[a] {
                    mask[y * w + x] = 1;
                    cnt += 1;
                }
            }
        }
    }
    (mask, cnt)
}

/// Hai khung cùng phụ đề: số điểm khác nhau ít (≤ 4% số điểm chữ — chịu được nén video làm rung viền).
fn same_mask(a: &[u8], ca: usize, b: &[u8], cb: usize) -> bool {
    let lim = (ca.max(cb) as f64 * 0.04) as usize + 30;
    if ca.abs_diff(cb) > lim {
        return false;
    }
    let mut d = 0;
    for (x, y) in a.iter().zip(b) {
        if x != y {
            d += 1;
            if d > lim {
                return false;
            }
        }
    }
    true
}

/// Chuẩn hoá chữ OCR: gộp khoảng trắng; ngôn ngữ viết liền (Nhật) bỏ dấu cách OCR chèn giữa ký tự;
/// ít hơn 2 chữ cái/chữ số → rác (vệt sáng bị đọc thành ký tự) → rỗng.
fn clean_text(s: &str, cjk: bool) -> String {
    let mut t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    // Dấu nháy / gạch đứng lẻ ở đầu câu thường là viền chữ bị đọc thành ký tự.
    t = t.trim_start_matches(['\'', '|', '`', '‘', '’', '"']).trim_start().to_string();
    if cjk {
        t = t.replace(' ', "");
    }
    let alnum = t.chars().filter(|c| c.is_alphanumeric()).count();
    if alnum < 2 { String::new() } else { t }
}

/// Độ giống hai chuỗi (0..1) theo khoảng cách chỉnh sửa trên ký tự thường hoá.
fn similar(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.to_lowercase().chars().filter(|c| !c.is_whitespace()).take(300).collect();
    let b: Vec<char> = b.to_lowercase().chars().filter(|c| !c.is_whitespace()).take(300).collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let c = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - prev[b.len()] as f64 / a.len().max(b.len()) as f64
}

/// Từ (chữ/số, thường hoá, ≥ 2 ký tự) của một câu — so khớp mảnh câu bị OCR đọc thiếu / lẫn rác.
fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| w.chars().count() >= 2)
        .collect()
}

/// Cùng một câu phụ đề? Giống theo ký tự ≥ 0,7, HOẶC ≥ 60% từ của câu ngắn hơn có trong câu dài hơn (OCR đọc mất nửa
/// câu khi nền sáng, hoặc chèn vài từ rác — "son. Have faith in the God" ⊂ "You're my son. Have faith in the God").
/// Câu ngắn (≤ 3 từ) bắt buộc giống theo ký tự (tránh "Father?" khớp nhầm câu dài có chữ Father).
fn same_line(a: &str, b: &str) -> bool {
    if similar(a, b) >= 0.7 {
        return true;
    }
    let (wa, wb) = (words(a), words(b));
    let (short, long) = if wa.len() <= wb.len() { (wa, wb) } else { (wb, wa) };
    if short.len() < 3 {
        return false;
    }
    let hit = short.iter().filter(|w| long.contains(w)).count();
    hit as f64 / short.len() as f64 >= 0.6
}

/// Độ "sạch" của chữ OCR (0..1): tỉ lệ ký tự hay gặp trong phụ đề. Latin: chữ ASCII, số, dấu câu thường; ký tự lạ
/// (ö ß $ „ |) là dấu hiệu OCR đọc lẫn nền. Ngôn ngữ viết liền (Nhật…) không chấm theo cách này (luôn 1).
fn cleanliness(s: &str, cjk: bool) -> f64 {
    if cjk {
        return 1.0;
    }
    let ws: Vec<&str> = s.split_whitespace().collect();
    if ws.is_empty() {
        return 0.0;
    }
    // Tính theo TỪ: một ký tự lạ làm bẩn cả từ (OCR đọc lẫn nền thường hỏng nhiều từ liền).
    let ok = ws.iter().filter(|w| w.chars().all(|c| c.is_ascii_alphanumeric() || ".,!?'\"-…—():;".contains(c))).count();
    ok as f64 / ws.len() as f64
}

/// Gộp chuỗi chữ theo từng khung (`step` giây/khung) thành câu phụ đề.
/// - Khung liên tiếp cùng câu (`same_line`) là một câu; hở ≤ 2 khung (OCR trượt / nền nháy) vẫn nối.
/// - Chữ của câu = bản có điểm cao nhất: số lần đọc được × độ sạch⁴ (bản đọc rác nhiều lần không thắng bản sạch).
/// - Bỏ câu chỉ một khung và câu mà bản tốt nhất vẫn bẩn (< 75% từ sạch — vệt sáng nền bị đọc thành chữ).
/// - Mặt nạ chữ lấy theo 2 khung liên tiếp → chữ được phát hiện trễ một khung → lùi mốc đầu một khung.
/// - Câu liền nhau cùng nội dung gộp lại; câu hiện tối thiểu 1s (không lấn sang câu sau).
fn build_cues(seq: &[String], step: f64, cjk: bool) -> Vec<OcrCue> {
    struct Seg {
        first: usize,
        last: usize,
        n: usize,
        variants: Vec<(String, usize)>,
    }
    // Chọn bản đọc theo ĐỒNG THUẬN giữa các khung: điểm = tổng, trên mỗi từ của bản đọc, số lần từ đó được đọc ra
    // (trong mọi bản của câu) × độ sạch². Từ đúng xuất hiện ở nhiều khung → nhiều điểm; từ rác do nền ("mypsons")
    // chỉ có một lần → gần như không cộng; bản đọc đủ câu có nhiều từ được xác nhận hơn bản thiếu nửa câu.
    let best = |s: &Seg| -> String {
        let vs = &s.variants;
        let toks: Vec<Vec<String>> = vs.iter().map(|v| if cjk { v.0.chars().map(|c| c.to_string()).collect() } else { words(&v.0) }).collect();
        let support = |w: &String| -> usize { vs.iter().zip(&toks).filter(|(_, t)| t.contains(w)).map(|(v, _)| v.1).sum() };
        vs.iter()
            .zip(&toks)
            .map(|(v, t)| {
                let mut seen: Vec<&String> = Vec::new();
                let mut sc = 0usize;
                for w in t {
                    if !seen.contains(&w) {
                        seen.push(w);
                        sc += support(w);
                    }
                }
                (sc as f64 * cleanliness(&v.0, cjk).powi(2), v)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1 .1.cmp(&b.1 .1)).then(a.1 .0.len().cmp(&b.1 .0.len())))
            .map(|(_, v)| v.0.clone())
            .unwrap_or_default()
    };
    let mut segs: Vec<Seg> = Vec::new();
    for (i, t) in seq.iter().enumerate() {
        if t.is_empty() {
            continue;
        }
        let join = segs.last().is_some_and(|s| i - s.last <= 3 && same_line(&best(s), t));
        if join {
            let s = segs.last_mut().unwrap();
            s.last = i;
            s.n += 1;
            if let Some(v) = s.variants.iter_mut().find(|v| v.0 == *t) {
                v.1 += 1;
            } else {
                s.variants.push((t.clone(), 1));
            }
        } else {
            segs.push(Seg { first: i, last: i, n: 1, variants: vec![(t.clone(), 1)] });
        }
    }
    let mut out: Vec<OcrCue> = Vec::new();
    for s in segs.iter().filter(|s| s.n >= 2) {
        let text = best(s);
        if cleanliness(&text, cjk) < 0.75 {
            continue;
        }
        let start = s.first.saturating_sub(1) as f64 * step;
        let end = (s.last + 1) as f64 * step;
        // Câu trước cùng nội dung và sát nhau (nền nháy làm đứt) → nối dài câu trước.
        if let Some(p) = out.last_mut() {
            // Chồng thời gian (cùng dải phụ đề thì không thể là hai câu) hoặc liền nhau cùng nội dung → gộp,
            // giữ bản sạch hơn / dài hơn.
            if start < p.end - 0.01 || (start - p.end <= 1.0 && same_line(&p.text, &text)) {
                p.end = p.end.max(end);
                let (cn, cp) = (cleanliness(&text, cjk), cleanliness(&p.text, cjk));
                if cn > cp || (cn == cp && text.len() > p.text.len()) {
                    p.text = text;
                }
                continue;
            }
        }
        out.push(OcrCue { start, end, text });
    }
    // Hiện tối thiểu 1s (không đè câu sau).
    for i in 0..out.len() {
        let next = out.get(i + 1).map(|c| c.start).unwrap_or(f64::MAX);
        let c = &mut out[i];
        if c.end - c.start < 1.0 {
            c.end = (c.start + 1.0).min(next).max(c.end);
        }
    }
    out
}

#[cfg(windows)]
mod imp {
    use super::OcrLang;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    fn com() {
        // Luồng chạy WinRT phải khởi tạo COM (MTA); gọi lại nhiều lần vô hại.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    pub fn langs() -> Result<Vec<OcrLang>, String> {
        com();
        let list = OcrEngine::AvailableRecognizerLanguages().map_err(|e| e.message())?;
        let mut v = Vec::new();
        for l in list {
            v.push(OcrLang { tag: l.LanguageTag().map(|s| s.to_string()).unwrap_or_default(), name: l.DisplayName().map(|s| s.to_string()).unwrap_or_default() });
        }
        Ok(v)
    }

    /// Thẻ ngôn ngữ OCR có trên máy khớp `lang` (en → en-US…). Không có → `__OCR_NO_LANG__:<lang>`.
    pub fn pick_lang(lang: &str) -> Result<String, String> {
        let l = lang.to_lowercase();
        langs()?
            .into_iter()
            .map(|x| x.tag)
            .find(|t| {
                let t = t.to_lowercase();
                t == l || t.starts_with(&format!("{l}-"))
            })
            .ok_or_else(|| format!("__OCR_NO_LANG__:{lang}"))
    }

    pub struct Engine(OcrEngine);

    impl Engine {
        pub fn new(tag: &str) -> Result<Self, String> {
            com();
            let lang = Language::CreateLanguage(&HSTRING::from(tag)).map_err(|e| e.message())?;
            OcrEngine::TryCreateFromLanguage(&lang).map(Engine).map_err(|_| format!("__OCR_NO_LANG__:{tag}"))
        }

        /// OCR ảnh xám `w`×`h`; các dòng nối bằng dấu cách.
        pub fn recognize(&self, img: &[u8], w: usize, h: usize) -> Result<String, String> {
            let buf = CryptographicBuffer::CreateFromByteArray(img).map_err(|e| e.message())?;
            let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Gray8, w as i32, h as i32).map_err(|e| e.message())?;
            let res = self.0.RecognizeAsync(&bmp).and_then(|op| op.join()).map_err(|e| e.message())?;
            let mut lines = Vec::new();
            for l in res.Lines().map_err(|e| e.message())? {
                if let Ok(t) = l.Text() {
                    lines.push(t.to_string());
                }
            }
            Ok(lines.join(" "))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::OcrLang;
    pub fn langs() -> Result<Vec<OcrLang>, String> {
        Ok(Vec::new())
    }
    pub fn pick_lang(lang: &str) -> Result<String, String> {
        Err(format!("__OCR_NO_LANG__:{lang}"))
    }
    pub struct Engine;
    impl Engine {
        pub fn new(tag: &str) -> Result<Self, String> {
            Err(format!("__OCR_NO_LANG__:{tag}"))
        }
        pub fn recognize(&self, _: &[u8], _: usize, _: usize) -> Result<String, String> {
            Ok(String::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cues_merge_and_drop() {
        let s = |x: &str| x.to_string();
        let seq = vec![
            s(""),
            s("I did it, Father!"),
            s("I did it, Father!"),
            s("I did it, Fathcr!"), // OCR đọc lệch
            s(""),                  // trượt một khung
            s("I did it, Father!"),
            s(""),
            s(""),
            s("x9"), // vệt rác một khung → bỏ
            s(""),
            s("I'm a Heavy Knight!"),
            s("I'm a Heavy Knight!"),
        ];
        let c = build_cues(&seq, 0.25, false);
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!(c[0].text, "I did it, Father!");
        assert_eq!(c[0].start, 0.0);
        assert_eq!(c[0].end, 1.5);
        assert_eq!(c[1].text, "I'm a Heavy Knight!");
    }

    #[test]
    fn cues_partial_and_garbage() {
        let s = |x: &str| x.to_string();
        let mut seq = Vec::new();
        // Đọc thiếu nửa đầu + đọc lẫn rác, rồi đọc đủ → một câu, chữ sạch nhất.
        for _ in 0..3 { seq.push(s("son. Have faith in the God of the Sword.")); }
        for _ in 0..2 { seq.push(s("You're mypsonQO ' Rave faith in the God of the Sword.")); }
        for _ in 0..4 { seq.push(s("You're my son. Have faith in the God of the Sword.")); }
        seq.push(s(""));
        seq.push(s(""));
        seq.push(s(""));
        seq.push(s(""));
        seq.push(s(""));
        // Câu toàn rác → bỏ.
        for _ in 0..3 { seq.push(s("Mästér Swordsman, yes? 'Lags wh$t yöu said, yés?!")); }
        let c = build_cues(&seq, 0.25, false);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].text, "You're my son. Have faith in the God of the Sword.");
        assert!(same_line("If that's the case, class.", "If that's the case,"));
        assert!(!same_line("Father?", "I did it, Father! I'm a Heavy Knight!"));
    }

    #[test]
    fn mask_keeps_outlined_text_only() {
        // Ảnh 40×20: trái là "chữ" trắng có viền đen, phải là mảng trắng không viền (nền sáng).
        let (w, h) = (40, 20);
        let mut g = vec![128u8; w * h];
        for y in 5..15 {
            for x in 2..12 {
                g[y * w + x] = 0;
            }
            for x in 4..10 {
                g[y * w + x] = 250;
            }
            for x in 25..40 {
                g[y * w + x] = 250;
            }
        }
        let (m, cnt) = text_mask(&g, w, h);
        assert_eq!(cnt, 10 * 6);
        assert_eq!(m[10 * w + 6], 1);
        assert_eq!(m[10 * w + 35], 0);
    }

    #[test]
    fn clean_and_similar() {
        assert_eq!(clean_text("  a  ", false), "");
        assert_eq!(clean_text("お 父 さ ん", true), "お父さん");
        assert!(similar("I did it, Father!", "I did it, Fathcr!") > 0.9);
        assert!(similar("I did it", "Heavy Knight") < 0.5);
    }

    /// `DS_TEST_OCR=<video có phụ đề in sẵn> [DS_TEST_OCR_LANG=en]` — in các câu đọc được + thời gian.
    #[test]
    fn real_video() {
        let Ok(p) = std::env::var("DS_TEST_OCR") else { return };
        let lang = std::env::var("DS_TEST_OCR_LANG").unwrap_or_else(|_| "en".into());
        let t0 = std::time::Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let ch: Channel<OcrEvent> = Channel::new(|_| Ok(()));
        let c = run(&p, &lang, false, None, None, None, &cancel, &ch).unwrap();
        for x in &c {
            println!("{:7.2} → {:7.2}  {}", x.start, x.end, x.text);
        }
        println!("{} câu, {:.1}s", c.len(), t0.elapsed().as_secs_f64());
    }
}
