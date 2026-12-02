//! Tool "Video → Audio": tách âm thanh từ file video. Không AI, không dịch vụ ngoài.
//!
//! Hai đường:
//! 1. Máy có **ffmpeg** (tìm trong PATH, rồi chỗ winget hay cài) → gọi `ffmpeg` (KHÔNG đóng gói ffmpeg vào app → không
//!    vướng GPL của bản build ffmpeg). Ra mọi định dạng: giữ nguyên luồng gốc (copy), MP3, M4A, WAV, FLAC, Opus.
//! 2. Không có ffmpeg → tự tách luồng **AAC trong MP4/MOV/M4V** ra file **.m4a** (crate `mp4`, MIT): chép nguyên
//!    gói dữ liệu, không giải mã → chất lượng y nguyên, nhanh. WAV thì UI giải mã bằng WebView2 (`decodeAudioData`)
//!    rồi ghi từng khúc qua `media_write`.
//!
//! File kéo-thả (HTML5, không có đường dẫn) được UI chép vào thư mục tạm `%TEMP%/devstation-media` qua `media_write`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::ipc::{Channel, InvokeBody, Request, Response};
use tauri::Manager;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::Notify;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Lượt tách đang chạy: id → (cờ huỷ cho đường Rust thuần, Notify cho tiến trình ffmpeg).
fn jobs() -> &'static Mutex<HashMap<String, (Arc<AtomicBool>, Arc<Notify>)>> {
    static J: OnceLock<Mutex<HashMap<String, (Arc<AtomicBool>, Arc<Notify>)>>> = OnceLock::new();
    J.get_or_init(Default::default)
}

/// Thư mục tạm của tool (file kéo-thả được chép vào, file m4a trung gian khi xuất WAV không ffmpeg).
pub fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join("devstation-media");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Dọn file tạm > 1 ngày (lượt trước bị tắt ngang). Gọi lúc mở app, chạy nền.
pub fn init() {
    std::thread::spawn(|| {
        let Ok(rd) = std::fs::read_dir(temp_dir()) else { return };
        for e in rd.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d.as_secs() > 86_400);
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    });
}

fn in_temp(p: &Path) -> bool {
    let (Ok(a), Ok(b)) = (p.canonicalize(), temp_dir().canonicalize()) else { return false };
    a.starts_with(b)
}

// ───────────────────────── tìm ffmpeg ─────────────────────────

fn std_cmd(p: &Path) -> std::process::Command {
    let mut c = std::process::Command::new(p);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn version_of(p: &Path) -> Option<String> {
    let out = std_cmd(p).args(["-hide_banner", "-version"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let line = s.lines().next()?.trim();
    // "ffmpeg version N-127043-g5a54fcf75e-20260930 Copyright (c) …" → "N-127043-g5a54fcf75e-20260930"
    Some(line.strip_prefix("ffmpeg version ").unwrap_or(line).split(" Copyright").next().unwrap_or(line).trim().to_string())
}

/// Các chỗ có thể có ffmpeg: PATH, rồi (Windows) chỗ winget đặt — app mở từ Explorer trước khi cài ffmpeg có thể
/// mang PATH cũ.
fn ffmpeg_candidates() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("ffmpeg")];
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let wg = Path::new(&local).join("Microsoft").join("WinGet");
        v.push(wg.join("Links").join("ffmpeg.exe"));
        // Packages\<gói có chữ FFmpeg>\<thư mục bản build>\bin\ffmpeg.exe
        if let Ok(rd) = std::fs::read_dir(wg.join("Packages")) {
            for pkg in rd.flatten().filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().contains("ffmpeg")) {
                if let Ok(rd2) = std::fs::read_dir(pkg.path()) {
                    for d in rd2.flatten() {
                        v.push(d.path().join("bin").join("ffmpeg.exe"));
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    for base in ["C:\\ffmpeg\\bin\\ffmpeg.exe", "C:\\Program Files\\ffmpeg\\bin\\ffmpeg.exe"] {
        v.push(PathBuf::from(base));
    }
    // Cuối cùng: bản app tự tải (máy chưa có ffmpeg — gói `ffmpeg` của stt.rs).
    if let Some(p) = crate::stt::tool_exe("ffmpeg") {
        v.push(p);
    }
    #[cfg(target_os = "macos")]
    for base in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
        v.push(PathBuf::from(base));
    }
    v
}

fn ffmpeg_cache() -> &'static Mutex<Option<(PathBuf, String)>> {
    static C: OnceLock<Mutex<Option<(PathBuf, String)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Dò lại ffmpeg (nút "Kiểm tra lại" sau khi cài). `DS_NO_FFMPEG=1` giả lập máy không có (để thử đường Rust thuần).
fn detect_ffmpeg() -> Option<(PathBuf, String)> {
    // DS_NO_FFMPEG=1: giả lập máy KHÔNG cài ffmpeg — chỉ còn bản app tự tải (thử nút "Tải tự động").
    let cands = if std::env::var_os("DS_NO_FFMPEG").is_some() { crate::stt::tool_exe("ffmpeg").into_iter().collect() } else { ffmpeg_candidates() };
    let found = {
        cands.into_iter().find_map(|p| {
            if p.components().count() > 1 && !p.exists() {
                return None;
            }
            version_of(&p).map(|v| (p, v))
        })
    };
    *ffmpeg_cache().lock().unwrap() = found.clone();
    found
}

pub(crate) fn ffmpeg_path() -> Option<PathBuf> {
    if let Some((p, _)) = ffmpeg_cache().lock().unwrap().clone() {
        return Some(p);
    }
    detect_ffmpeg().map(|(p, _)| p)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegInfo {
    path: String,
    version: String,
}

#[tauri::command]
pub async fn media_ffmpeg() -> Option<FfmpegInfo> {
    tauri::async_runtime::spawn_blocking(|| detect_ffmpeg().map(|(p, v)| FfmpegInfo { path: p.to_string_lossy().into_owned(), version: v }))
        .await
        .ok()
        .flatten()
}

// ───────────────────────── đọc thông tin file ─────────────────────────

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioStream {
    /// Codec theo tên ffmpeg (aac, mp3, opus, vorbis, flac, ac3, eac3, pcm_s16le…).
    codec: String,
    /// Phần mô tả còn lại: "44100 Hz, stereo, fltp, 128 kb/s".
    desc: String,
    lang: String,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    duration: Option<f64>,
    streams: Vec<AudioStream>,
    has_video: bool,
    /// Kích thước khung hình (để tính cỡ chữ phụ đề in cứng).
    width: Option<u32>,
    height: Option<u32>,
    /// Có luồng AAC trong MP4 mà đường Rust thuần (không ffmpeg) tách được.
    mp4_aac: bool,
    sample_rate: Option<u32>,
    channels: Option<u32>,
    size: u64,
    /// Lỗi khi đọc (file hỏng / không phải media) — vẫn trả về để UI báo.
    error: Option<String>,
}

/// "00:01:02.34" → 62.34
fn parse_hms(s: &str) -> Option<f64> {
    let mut it = s.trim().split(':');
    let (h, m, sec) = (it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?);
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Đọc stderr của `ffmpeg -i <file>`: thời lượng + từng luồng Audio.
fn parse_ffmpeg_info(text: &str) -> Probe {
    let mut p = Probe::default();
    for line in text.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("Duration: ") {
            p.duration = rest.split(',').next().and_then(parse_hms);
        } else if l.starts_with("Stream #") {
            if let Some(i) = l.find(": Audio: ") {
                // "Stream #0:1[0x2](eng): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 128 kb/s (default)"
                let head = &l[..i];
                let lang = head.rfind('(').and_then(|a| head[a + 1..].strip_suffix(')')).unwrap_or("").to_string();
                let body = &l[i + 9..];
                let codec = body.split([' ', ',']).next().unwrap_or("").to_string();
                let desc = body.split_once(", ").map(|(_, d)| d.replace(" (default)", "")).unwrap_or_default();
                if p.sample_rate.is_none() {
                    p.sample_rate = desc.split(", ").find_map(|x| x.strip_suffix(" Hz")?.parse().ok());
                }
                p.streams.push(AudioStream { codec, desc, lang: if lang == "und" { String::new() } else { lang } });
            } else if l.contains(": Video: ") && !l.contains("(attached pic)") {
                if !p.has_video {
                    // "…, yuv420p(progressive), 1920x1080 [SAR 1:1 DAR 16:9], 30 fps" → 1920 × 1080
                    if let Some((w, h)) = l.split([',', ' ']).find_map(|tok| {
                        let (a, b) = tok.split_once('x')?;
                        Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
                    }) {
                        p.width = Some(w);
                        p.height = Some(h);
                    }
                }
                p.has_video = true;
            }
        }
    }
    p
}

/// Thông tin luồng AAC trong MP4 (đường không ffmpeg).
fn probe_mp4(path: &Path) -> Result<(f64, u32, u32, String), String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let r = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), size).map_err(|e| e.to_string())?;
    for t in r.tracks().values() {
        if matches!(t.media_type(), Ok(mp4::MediaType::AAC)) {
            let rate = t.sample_freq_index().map(|f| f.freq()).unwrap_or(0);
            let ch = t.channel_config().map(|c| c as u32).unwrap_or(0);
            let br = t.bitrate();
            let mut desc = format!("{rate} Hz, {ch} ch");
            if br > 0 {
                desc += &format!(", {} kb/s", br / 1000);
            }
            return Ok((t.duration().as_secs_f64(), rate, ch, desc));
        }
    }
    Err("__NO_AAC__".into())
}

#[tauri::command]
pub async fn media_probe(path: String) -> Result<Probe, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = Path::new(&path);
        if !p.is_file() {
            return Err(format!("Không thấy file: {path}"));
        }
        let mut out = Probe::default();
        let size = p.metadata().map(|m| m.len()).unwrap_or(0);
        if let Some(ff) = ffmpeg_path() {
            if let Ok(o) = std_cmd(&ff).args(["-hide_banner", "-nostdin", "-i"]).arg(p).output() {
                out = parse_ffmpeg_info(&String::from_utf8_lossy(&o.stderr));
                if out.streams.is_empty() && out.duration.is_none() {
                    let err = String::from_utf8_lossy(&o.stderr);
                    out.error = err.lines().rev().find(|l| !l.trim().is_empty() && !l.contains("At least one output")).map(|l| l.trim().to_string());
                }
            }
        }
        match probe_mp4(p) {
            Ok((dur, rate, ch, desc)) => {
                out.mp4_aac = true;
                out.duration = out.duration.or(Some(dur));
                out.sample_rate = out.sample_rate.or(Some(rate));
                out.channels = Some(ch);
                if out.streams.is_empty() {
                    out.streams.push(AudioStream { codec: "aac".into(), desc, lang: String::new() });
                    out.has_video = true; // không ffmpeg: không biết chắc, coi như video
                    out.error = None;
                }
            }
            Err(e) if out.streams.is_empty() && out.error.is_none() && ffmpeg_path().is_none() => {
                out.error = Some(if e == "__NO_AAC__" { e } else { "__NEED_FFMPEG__".into() });
            }
            Err(_) => {}
        }
        out.size = size;
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

// ───────────────────────── tách ─────────────────────────

/// Tham số ffmpeg cho định dạng ra.
fn codec_args(format: &str, kbps: u32) -> Result<Vec<String>, String> {
    let br = format!("{}k", kbps.clamp(32, 512));
    let v: Vec<&str> = match format {
        "copy" => vec!["-c:a", "copy"],
        "mp3" => vec!["-c:a", "libmp3lame", "-b:a", &br],
        "m4a" => vec!["-c:a", "aac", "-b:a", &br],
        "wav" => vec!["-c:a", "pcm_s16le"],
        "flac" => vec!["-c:a", "flac"],
        "opus" => vec!["-c:a", "libopus", "-b:a", &br],
        _ => return Err(format!("Định dạng không hỗ trợ: {format}")),
    };
    Ok(v.into_iter().map(String::from).collect())
}

/// Câu lỗi gọn từ stderr của ffmpeg (bỏ dòng tiến trình / banner).
fn ffmpeg_error(stderr: &str) -> String {
    if stderr.contains("matches no streams") || stderr.contains("does not contain any stream") {
        return "__NO_AUDIO__".into();
    }
    if stderr.contains("Unknown encoder") {
        if let Some(l) = stderr.lines().find(|l| l.contains("Unknown encoder")) {
            return format!("__NO_ENCODER__:{}", l.trim());
        }
    }
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("frame=") && !l.starts_with("size="))
        .collect();
    let tail = &lines[lines.len().saturating_sub(4)..];
    if tail.is_empty() { "ffmpeg lỗi".into() } else { tail.join("\n") }
}

async fn extract_ffmpeg(
    ff: PathBuf,
    input: String,
    output: String,
    format: String,
    kbps: u32,
    stream: u32,
    duration: Option<f64>,
    cancel: Arc<Notify>,
    progress: Channel<f64>,
) -> Result<(), String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-i"].iter().map(|s| s.to_string()).collect();
    args.push(input);
    args.extend(["-map".into(), format!("0:a:{stream}"), "-vn".into(), "-sn".into(), "-dn".into()]);
    args.extend(codec_args(&format, kbps)?);
    if format == "m4a" || (format == "copy" && output.to_ascii_lowercase().ends_with(".m4a")) {
        args.extend(["-movflags".into(), "+faststart".into()]);
    }
    args.extend(["-progress".into(), "pipe:1".into(), "-nostats".into(), output.clone()]);

    run_ffmpeg(&ff, &args, None, &output, duration, cancel, progress).await
}

/// Chạy ffmpeg (args đã có `-progress pipe:1`): % qua `progress` theo `duration`, huỷ = kill + xoá `output`,
/// lỗi = xoá `output` + câu lỗi gọn. `cwd`: thư mục làm việc (bộ lọc `ass=sub.ass` dùng tên tương đối — tránh phải
/// escape đường dẫn Windows `C\:` trong chuỗi bộ lọc).
pub(crate) async fn run_ffmpeg(
    ff: &Path,
    args: &[String],
    cwd: Option<&Path>,
    output: &str,
    duration: Option<f64>,
    cancel: Arc<Notify>,
    progress: Channel<f64>,
) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(ff);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    cmd.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("Không chạy được ffmpeg: {e}"))?;
    crate::procjob::adopt(child.id());

    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stderr = child.stderr.take().unwrap();
    let err_task = tokio::spawn(async move {
        // Đọc byte thô rồi giải mã mềm: thông báo có thể chứa ký tự theo bảng mã Windows (vd. dấu nháy cong trong
        // "you’re" của yt-dlp) → read_to_string lỗi UTF-8 và trả chuỗi RỖNG (đã gặp: UI chỉ hiện "yt-dlp lỗi").
        let mut b = Vec::new();
        let _ = stderr.read_to_end(&mut b).await;
        String::from_utf8_lossy(&b).into_owned()
    });
    let prog = async {
        while let Ok(Some(l)) = stdout.next_line().await {
            // out_time_us (bản mới) / out_time_ms (bản cũ, thực ra cũng là micro giây).
            if let Some(v) = l.strip_prefix("out_time_us=").or_else(|| l.strip_prefix("out_time_ms=")) {
                if let (Ok(us), Some(d)) = (v.trim().parse::<f64>(), duration) {
                    if d > 0.0 {
                        let _ = progress.send((us / 1e6 / d).clamp(0.0, 1.0));
                    }
                }
            }
        }
    };
    let status = tokio::select! {
        _ = prog => child.wait().await.map_err(|e| e.to_string())?,
        _ = cancel.notified() => {
            let _ = child.kill().await;
            let _ = std::fs::remove_file(output);
            return Err("__CANCELLED__".into());
        }
    };
    let err = err_task.await.unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_file(output);
        return Err(ffmpeg_error(&err));
    }
    let _ = progress.send(1.0);
    Ok(())
}

/// Chép luồng AAC của MP4 sang file .m4a (không giải mã lại).
fn remux_aac(input: &Path, output: &Path, cancel: &AtomicBool, progress: &Channel<f64>) -> Result<(), String> {
    let f = std::fs::File::open(input).map_err(|e| e.to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let mut r = mp4::Mp4Reader::read_header(std::io::BufReader::new(f), size).map_err(|e| format!("Không đọc được MP4: {e}"))?;
    let (tid, cfg, timescale, count) = r
        .tracks()
        .values()
        .find(|t| matches!(t.media_type(), Ok(mp4::MediaType::AAC)))
        .map(|t| -> Result<_, String> {
            Ok((
                t.track_id(),
                mp4::AacConfig {
                    bitrate: t.bitrate(),
                    profile: t.audio_profile().map_err(|e| e.to_string())?,
                    freq_index: t.sample_freq_index().map_err(|e| e.to_string())?,
                    chan_conf: t.channel_config().map_err(|e| e.to_string())?,
                },
                t.timescale(),
                t.sample_count(),
            ))
        })
        .ok_or("__NO_AAC__")??;

    let part = output.with_extension("m4a.ds-part");
    let res = (|| -> Result<(), String> {
        let w = std::io::BufWriter::new(std::fs::File::create(&part).map_err(|e| format!("Không ghi được {}: {e}", output.display()))?);
        let conf = mp4::Mp4Config {
            major_brand: "M4A ".parse().unwrap(),
            minor_version: 512,
            compatible_brands: vec!["M4A ".parse().unwrap(), "isom".parse().unwrap(), "mp42".parse().unwrap()],
            timescale: 1000,
        };
        let mut w = mp4::Mp4Writer::write_start(w, &conf).map_err(|e| e.to_string())?;
        w.add_track(&mp4::TrackConfig {
            track_type: mp4::TrackType::Audio,
            timescale,
            language: "und".into(),
            media_conf: mp4::MediaConfig::AacConfig(cfg),
        })
        .map_err(|e| e.to_string())?;
        let mut last = 0.0f64;
        for i in 1..=count {
            if cancel.load(Ordering::Relaxed) {
                return Err("__CANCELLED__".into());
            }
            if let Some(s) = r.read_sample(tid, i).map_err(|e| e.to_string())? {
                w.write_sample(1, &s).map_err(|e| e.to_string())?;
            }
            let p = i as f64 / count.max(1) as f64;
            if p - last >= 0.01 {
                last = p;
                let _ = progress.send(p);
            }
        }
        w.write_end().map_err(|e| e.to_string())?;
        use std::io::Write;
        w.into_writer().flush().map_err(|e| e.to_string())
    })();
    match res {
        Ok(()) => {
            let _ = std::fs::remove_file(output);
            std::fs::rename(&part, output).map_err(|e| format!("Không ghi được {}: {e}", output.display()))?;
            let _ = progress.send(1.0);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

/// Tách âm thanh. `format`: copy | mp3 | m4a | wav | flac | opus. `stream`: thứ tự luồng audio (0 = đầu tiên).
/// Không có ffmpeg: chỉ copy/m4a từ MP4 có AAC (WAV do UI tự giải mã), còn lại báo `__NEED_FFMPEG__`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn media_extract(
    window: tauri::Window,
    id: String,
    input: String,
    output: String,
    format: String,
    kbps: u32,
    stream: u32,
    duration: Option<f64>,
    on_progress: Channel<f64>,
) -> Result<(), String> {
    if Path::new(&input) == Path::new(&output) {
        return Err("File ra trùng file vào".into());
    }
    let flag = Arc::new(AtomicBool::new(false));
    let notify = Arc::new(Notify::new());
    jobs().lock().unwrap().insert(id.clone(), (flag.clone(), notify.clone()));
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Media, &id);
    let res = match ffmpeg_path() {
        Some(ff) => extract_ffmpeg(ff, input, output, format, kbps, stream, duration, notify, on_progress).await,
        None if format == "copy" || format == "m4a" => tauri::async_runtime::spawn_blocking(move || {
            remux_aac(Path::new(&input), Path::new(&output), &flag, &on_progress)
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r),
        None => Err("__NEED_FFMPEG__".into()),
    };
    jobs().lock().unwrap().remove(&id);
    res
}

#[tauri::command]
pub fn media_cancel(id: String) {
    if let Some((flag, n)) = jobs().lock().unwrap().get(&id) {
        flag.store(true, Ordering::Relaxed);
        n.notify_one();
    }
}

// ───────────────────────── file tạm / byte thô ─────────────────────────

/// Đường dẫn mới trong thư mục tạm, giữ đuôi của `name` (chỉ lấy phần tên, bỏ ký tự lạ).
#[tauri::command]
pub fn media_temp_path(name: String) -> String {
    let base: String = Path::new(&name)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() || ".-_ ".contains(c) { c } else { '_' })
        .collect();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    temp_dir().join(format!("{stamp:x}-{}", if base.is_empty() { "file".into() } else { base })).to_string_lossy().into_owned()
}

/// Ghi byte thô (body) vào file ở header `x-path`; `x-append: 1` = nối tiếp. Dùng để chép file kéo-thả vào thư mục
/// tạm và ghi WAV theo từng khúc.
#[tauri::command]
pub async fn media_write(request: Request<'_>) -> Result<(), String> {
    let path = request
        .headers()
        .get("x-path")
        .and_then(|v| v.to_str().ok())
        .map(|s| percent_decode(s))
        .ok_or("thiếu x-path")?;
    let append = request.headers().get("x-append").is_some_and(|v| v == "1");
    let InvokeBody::Raw(data) = request.body() else { return Err("cần byte thô".into()) };
    let data = data.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&path)
            .map_err(|e| format!("Không ghi được {path}: {e}"))?;
        f.write_all(&data).map_err(|e| format!("Không ghi được {path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Đọc cả file (byte thô) — file m4a trung gian / file nguồn khi giải mã WAV trong WebView.
#[tauri::command]
pub async fn media_read(path: String, max: u64) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let len = std::fs::metadata(&path).map_err(|e| format!("{path}: {e}"))?.len();
        if len > max {
            return Err(format!("__TOO_LARGE__:{len}"));
        }
        std::fs::read(&path).map(Response::new).map_err(|e| format!("{path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Xoá file tạm của tool (chỉ trong thư mục tạm).
#[tauri::command]
pub fn media_remove(path: String) {
    let p = Path::new(&path);
    if in_temp(p) {
        if p.is_dir() {
            let _ = std::fs::remove_dir_all(p);
        } else {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Một luồng phụ đề (SRT) để nhét vào video.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubTrack {
    content: String,
    /// Mã ISO 639-2 (eng, jpn, vie…) — trình phát hiện tên ngôn ngữ.
    lang: String,
    title: String,
}

/// Ghép phụ đề vào video bằng ffmpeg.
/// - `soft`: nhét các luồng SRT vào video (không mã hoá lại hình/tiếng, vài giây). MP4/MOV → `mov_text`, còn lại → MKV + SRT.
/// - `hard`: vẽ chữ lên hình bằng libass từ file ASS (UI dựng sẵn kiểu chữ) → mã hoá lại H.264 + AAC, ra MP4.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn media_subtitle(
    window: tauri::Window,
    id: String,
    input: String,
    output: String,
    mode: String,
    tracks: Vec<SubTrack>,
    ass: Option<String>,
    duration: Option<f64>,
    on_progress: Channel<f64>,
) -> Result<(), String> {
    let ff = ffmpeg_path().ok_or("__NEED_FFMPEG__")?;
    if Path::new(&input) == Path::new(&output) {
        return Err("File ra trùng file vào".into());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = temp_dir().join(format!("sub-{stamp:x}"));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let s = |v: &str| v.to_string();
    let mut args: Vec<String> = vec![s("-hide_banner"), s("-nostdin"), s("-y"), s("-i"), input.clone()];
    let lower = output.to_ascii_lowercase();
    let mp4 = lower.ends_with(".mp4") || lower.ends_with(".m4v") || lower.ends_with(".mov");
    let mut cwd = None;
    match mode.as_str() {
        "soft" => {
            if tracks.is_empty() {
                return Err("Không có phụ đề".into());
            }
            for (i, t) in tracks.iter().enumerate() {
                let f = tmp.join(format!("s{i}.srt"));
                std::fs::write(&f, &t.content).map_err(|e| e.to_string())?;
                args.extend([s("-i"), f.to_string_lossy().into_owned()]);
            }
            args.extend([s("-map"), s("0:v?"), s("-map"), s("0:a?")]);
            for i in 0..tracks.len() {
                args.extend([s("-map"), format!("{}:0", i + 1)]);
            }
            args.extend([s("-c"), s("copy"), s("-c:s"), s(if mp4 { "mov_text" } else { "srt" })]);
            for (i, t) in tracks.iter().enumerate() {
                args.extend([format!("-metadata:s:s:{i}"), format!("language={}", t.lang)]);
                args.extend([format!("-metadata:s:s:{i}"), format!("title={}", t.title)]);
            }
            args.extend([s("-disposition:s:0"), s("default")]);
        }
        "hard" => {
            let a = ass.ok_or("Thiếu nội dung ASS")?;
            std::fs::write(tmp.join("sub.ass"), a).map_err(|e| e.to_string())?;
            // Tên tương đối + cwd = thư mục tạm: không phải escape đường dẫn trong chuỗi bộ lọc.
            // Font: libass trên Windows tìm qua DirectWrite (đã thử: chữ Nhật + tiếng Việt hiện đúng). KHÔNG đặt
            // fontsdir=C:/Windows/Fonts — nạp cả thư mục mất ~1,2s mỗi lần và in hàng loạt cảnh báo.
            let vf = s("ass=sub.ass");
            args.extend([s("-map"), s("0:v:0"), s("-map"), s("0:a?"), s("-vf"), vf]);
            args.extend([s("-c:v"), s("libx264"), s("-preset"), s("superfast"), s("-crf"), s("21"), s("-pix_fmt"), s("yuv420p")]);
            args.extend([s("-c:a"), s("aac"), s("-b:a"), s("192k")]);
            cwd = Some(tmp.clone());
        }
        _ => return Err(format!("Chế độ không hỗ trợ: {mode}")),
    }
    if mp4 {
        args.extend([s("-movflags"), s("+faststart")]);
    }
    args.extend([s("-progress"), s("pipe:1"), s("-nostats"), output.clone()]);

    let notify = Arc::new(Notify::new());
    jobs().lock().unwrap().insert(id.clone(), (Arc::new(AtomicBool::new(false)), notify.clone()));
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Media, &id);
    let res = run_ffmpeg(&ff, &args, cwd.as_deref(), &output, duration, notify, on_progress).await;
    jobs().lock().unwrap().remove(&id);
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// Chuyển file tạm (WAV vừa ghi xong) tới chỗ người dùng chọn: rename, khác ổ thì copy rồi xoá.
#[tauri::command]
pub async fn media_move(from: String, to: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let src = Path::new(&from);
        if !in_temp(src) {
            return Err("chỉ chuyển được file tạm của tool".into());
        }
        let _ = std::fs::remove_file(&to);
        if std::fs::rename(src, &to).is_err() {
            std::fs::copy(src, &to).map_err(|e| format!("Không ghi được {to}: {e}"))?;
            let _ = std::fs::remove_file(src);
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Mở file (video kết quả) bằng app mặc định của hệ điều hành. Chỉ nhận file đang tồn tại.
#[tauri::command]
pub fn media_open(path: String) -> Result<(), String> {
    let p = Path::new(&path);
    if !p.is_file() {
        return Err(format!("Không thấy file: {path}"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // explorer.exe <file> = mở bằng app mặc định của đuôi file (KHÔNG dùng cmd /C start — cmd hiểu & ^ trong tên).
        std::process::Command::new("explorer.exe").raw_arg(format!("\"{}\"", path)).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg(p).spawn().map_err(|e| e.to_string())?;
    #[cfg(all(unix, not(target_os = "macos")))]
    std::process::Command::new("xdg-open").arg(p).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Mở thư mục chứa file trong Explorer / Finder / trình quản lý file.
#[tauri::command]
pub fn media_reveal(path: String) -> Result<(), String> {
    let p = Path::new(&path);
    if !p.exists() {
        return Err(format!("Không thấy file: {path}"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg("-R").arg(p).spawn().map_err(|e| e.to_string())?;
    #[cfg(all(unix, not(target_os = "macos")))]
    std::process::Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_info() {
        let s = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n  Duration: 00:01:02.34, start: 0.000000, bitrate: 1000 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High), yuv420p, 1920x1080, 30 fps\n  Stream #0:1[0x2](eng): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 128 kb/s (default)\n  Stream #0:2[0x3](vie): Audio: opus, 48000 Hz, stereo, fltp\n";
        let p = parse_ffmpeg_info(s);
        assert_eq!(p.duration, Some(62.34));
        assert!(p.has_video);
        assert_eq!(p.sample_rate, Some(44100));
        assert_eq!(p.streams.len(), 2);
        assert_eq!(p.streams[0].codec, "aac");
        assert_eq!(p.streams[0].lang, "eng");
        assert_eq!(p.streams[0].desc, "44100 Hz, stereo, fltp, 128 kb/s");
        assert_eq!(p.streams[1].codec, "opus");
    }

    #[test]
    fn decode_pct() {
        assert_eq!(percent_decode("C%3A%5Ca%20b%C3%A1.mp4"), "C:\\a bá.mp4");
        assert_eq!(percent_decode("abc%"), "abc%");
    }

    #[test]
    fn fragments() {
        assert!(is_fragment("video.f133.mp4"));
        assert!(is_fragment("video.f140-drc.m4a"));
        assert!(!is_fragment("video.mp4"));
        assert!(!is_fragment("video.en.json3"));
        assert!(!is_fragment("video.flv"));
    }

    #[test]
    fn errors() {
        assert_eq!(ffmpeg_error("Stream map '0:a:0' matches no streams."), "__NO_AUDIO__");
    }
}

// ───────────────────────── tải video từ link (yt-dlp) ─────────────────────────
//
// Gọi **yt-dlp** có sẵn trên máy (Unlicense; KHÔNG đóng gói) — YouTube, TikTok, Facebook, X… và link trực tiếp.
// Không có yt-dlp mà link là file media trực tiếp (.mp4/.m3u8…) → ffmpeg tải (`-c copy`).

fn ytdlp_cache() -> &'static Mutex<Option<(PathBuf, String)>> {
    static C: OnceLock<Mutex<Option<(PathBuf, String)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn ytdlp_candidates() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("yt-dlp")];
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let wg = Path::new(&local).join("Microsoft").join("WinGet");
        v.push(wg.join("Links").join("yt-dlp.exe"));
        if let Ok(rd) = std::fs::read_dir(wg.join("Packages")) {
            for pkg in rd.flatten().filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with("yt-dlp.yt-dlp")) {
                v.push(pkg.path().join("yt-dlp.exe"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    for base in ["/opt/homebrew/bin/yt-dlp", "/usr/local/bin/yt-dlp"] {
        v.push(PathBuf::from(base));
    }
    // Cuối cùng: bản app tự tải (máy chưa có yt-dlp).
    if let Some(p) = crate::stt::tool_exe("ytdlp") {
        v.push(p);
    }
    v
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolPack {
    /// Nền tảng có gói tải sẵn (hiện Windows x64).
    supported: bool,
    installed: bool,
    size: u64,
}

/// Trạng thái gói tự tải của ffmpeg / yt-dlp (để UI mời tải khi máy thiếu).
#[tauri::command]
pub fn media_tool_packs() -> std::collections::HashMap<String, ToolPack> {
    ["ffmpeg", "ytdlp"]
        .into_iter()
        .map(|id| {
            let t = match crate::stt::tool_status(id) {
                Some((installed, size)) => ToolPack { supported: true, installed, size },
                None => ToolPack { supported: false, installed: false, size: 0 },
            };
            (id.to_string(), t)
        })
        .collect()
}

/// Cập nhật yt-dlp của APP (`yt-dlp -U` — tự tải bản mới + kiểm chữ ký của nó, ghi đè tại chỗ). Bản của máy (winget…)
/// thì không đụng — trả `__NOT_OURS__`. Trả dòng cuối yt-dlp in ra.
#[tauri::command]
pub async fn media_ytdlp_update() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let ours = crate::stt::tool_exe("ytdlp").ok_or("__NOT_OURS__")?;
        if ytdlp_path().is_some_and(|p| p != ours) {
            return Err("__NOT_OURS__".into());
        }
        let out = std_cmd(&ours).arg("-U").output().map_err(|e| e.to_string())?;
        *ytdlp_cache().lock().unwrap() = None;
        let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        let last = text.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string();
        if out.status.success() { Ok(last) } else { Err(last) }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn detect_ytdlp() -> Option<(PathBuf, String)> {
    // DS_NO_YTDLP=1: giả lập máy KHÔNG cài yt-dlp — chỉ còn bản app tự tải.
    let cands = if std::env::var_os("DS_NO_YTDLP").is_some() { crate::stt::tool_exe("ytdlp").into_iter().collect() } else { ytdlp_candidates() };
    let found = {
        cands.into_iter().find_map(|p| {
            if p.components().count() > 1 && !p.exists() {
                return None;
            }
            let out = std_cmd(&p).arg("--version").output().ok()?;
            if !out.status.success() {
                return None;
            }
            let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Some((p, v))
        })
    };
    *ytdlp_cache().lock().unwrap() = found.clone();
    found
}

fn ytdlp_path() -> Option<PathBuf> {
    if let Some((p, _)) = ytdlp_cache().lock().unwrap().clone() {
        return Some(p);
    }
    detect_ytdlp().map(|(p, _)| p)
}

#[tauri::command]
pub async fn media_ytdlp() -> Option<FfmpegInfo> {
    tauri::async_runtime::spawn_blocking(|| detect_ytdlp().map(|(p, v)| FfmpegInfo { path: p.to_string_lossy().into_owned(), version: v }))
        .await
        .ok()
        .flatten()
}

/// `--cookies-from-browser <b>`: YouTube hay bắt "xác nhận không phải bot" khi gọi nhiều → dùng phiên đăng nhập của
/// trình duyệt. Chỉ nhận tên trình duyệt yt-dlp hỗ trợ (không cho chuỗi tuỳ ý thành tham số dòng lệnh).
fn cookie_args(cookies: &Option<String>) -> Result<Vec<String>, String> {
    match cookies.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        None => Ok(Vec::new()),
        Some(b @ ("firefox" | "chrome" | "edge" | "brave" | "opera" | "vivaldi" | "chromium")) => Ok(vec!["--cookies-from-browser".into(), b.into()]),
        Some(b) => Err(format!("Trình duyệt không hỗ trợ: {b}")),
    }
}

/// Trình duyệt có dữ liệu cookie trên máy (để chọn trong ô "Cookie đăng nhập"), theo thứ tự nên dùng: Firefox trước —
/// yt-dlp đọc cookie Firefox ổn định; Chrome/Edge/Brave từ bản 127 mã hoá cookie kiểu app-bound, yt-dlp hay không giải được.
#[tauri::command]
pub fn media_browsers() -> Vec<String> {
    #[cfg(windows)]
    {
        let env = |k: &str| std::env::var(k).map(PathBuf::from).ok();
        let (roaming, local) = (env("APPDATA"), env("LOCALAPPDATA"));
        let mut v = Vec::new();
        let has = |base: &Option<PathBuf>, rel: &[&str]| base.as_ref().is_some_and(|b| rel.iter().fold(b.clone(), |p, x| p.join(x)).is_dir());
        if has(&roaming, &["Mozilla", "Firefox", "Profiles"]) {
            v.push("firefox".into());
        }
        if has(&local, &["Google", "Chrome", "User Data"]) {
            v.push("chrome".into());
        }
        if has(&local, &["Microsoft", "Edge", "User Data"]) {
            v.push("edge".into());
        }
        if has(&local, &["BraveSoftware", "Brave-Browser", "User Data"]) {
            v.push("brave".into());
        }
        v
    }
    #[cfg(not(windows))]
    {
        vec!["firefox".into(), "chrome".into(), "brave".into()]
    }
}

fn check_url(url: &str) -> Result<(), String> {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) || u.chars().any(char::is_whitespace) {
        return Err("__BAD_URL__".into());
    }
    Ok(())
}

/// Link trực tiếp tới file media (tải được bằng ffmpeg khi không có yt-dlp).
fn is_direct_media(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    [".mp4", ".m4v", ".mov", ".mkv", ".webm", ".m3u8", ".mp3", ".m4a", ".wav"].iter().any(|e| path.ends_with(e))
}

/// Dòng lỗi gốc của yt-dlp (dòng `ERROR:` cuối, không có thì dòng cuối có chữ).
fn ytdlp_raw(stderr: &str) -> &str {
    stderr
        .lines()
        .rev()
        .find(|l| l.contains("ERROR"))
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("")
        .trim()
}

/// Lỗi yt-dlp → `"<MÃ>\n<dòng lỗi gốc>"`: UI dịch MÃ thành câu nói rõ lý do + cách xử lý, dòng gốc hiện nhỏ bên dưới
/// (để chẩn đoán). Không nhận ra → chỉ dòng gốc.
fn ytdlp_error(stderr: &str) -> String {
    let low = stderr.to_ascii_lowercase();
    let raw = ytdlp_raw(stderr);
    let has = |k: &[&str]| k.iter().any(|x| low.contains(x));
    let code = if has(&["could not copy chrome cookie", "failed to decrypt", "cookies database"]) || low.contains("could not copy") && low.contains("cookie") {
        return format!("__COOKIE_FAIL__:{raw}");
    } else if has(&["not a bot"]) || low.contains("http error 429") && low.contains("[youtube") {
        "__BOT_CHECK__"
    } else if has(&["http error 429", "too many requests"]) {
        "__RATE_LIMIT__"
    } else if has(&["drm"]) {
        "__DRM__"
    } else if has(&["http error 403", "403: forbidden", "cloudflare", "anti-bot challenge"]) {
        // Trang chặn trình tải tự động (Cloudflare / chống bot / chỉ cho xem trong trình phát của trang).
        "__FORBIDDEN__"
    } else if has(&["available in your country", "not available in your country", "geo restrict", "geo-restrict", "not available from your location", "blocked in your country"]) {
        "__GEO__"
    } else if has(&["private video", "sign in", "login required", "log in", "registered users", "members-only", "join this channel", "age-restricted", "confirm your age", "--cookies"]) {
        "__NEED_LOGIN__"
    } else if has(&["live event will begin", "premieres in", "this live event", "is live", "is_live"]) {
        "__LIVE__"
    } else if has(&["unsupported url"]) {
        // [generic] không tìm thấy video trong trang (trang không thuộc danh sách hỗ trợ / link không trỏ tới một video).
        "__UNSUPPORTED_URL__"
    } else if has(&["requested format is not available", "no video formats found"]) {
        "__NO_FORMAT__"
    } else if has(&["http error 404", "http error 410", "video unavailable", "has been removed", "no longer available", "does not exist", "not available"]) {
        "__UNAVAILABLE__"
    } else if has(&["getaddrinfo failed", "name or service not known", "nodename nor servname", "timed out", "connection refused", "connection reset", "network is unreachable", "ssl:", "certificate verify failed", "unable to download webpage", "unable to connect"]) && !low.contains("http error 5") {
        "__NETWORK__"
    } else if low.contains("http error 5") {
        "__SERVER_ERROR__"
    } else {
        return if raw.is_empty() { "yt-dlp lỗi".into() } else { raw.to_string() };
    };
    format!("{code}\n{raw}")
}

/// Trang chặn trình tải (403) → thử lại MỘT lần, giả làm trình duyệt Chrome (`--impersonate`, cần curl_cffi — bản
/// yt-dlp.exe chính thức có sẵn). Nhiều trang dùng Cloudflare / kiểm "dấu vân tay" TLS chỉ chặn trình tải tự động.
fn is_forbidden(e: &str) -> bool {
    e.starts_with("__FORBIDDEN__")
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UrlInfo {
    title: String,
    duration: Option<f64>,
    site: String,
    width: Option<u32>,
    height: Option<u32>,
    /// Ngôn ngữ có phụ đề do người đăng làm.
    subs: Vec<String>,
    /// Ngôn ngữ có phụ đề tự động (YouTube) — chỉ giữ bản gốc, bỏ bản tự dịch ("en-vi"…), dài vô ích.
    auto_subs: Vec<String>,
    /// Không có yt-dlp, link file trực tiếp → tải bằng ffmpeg.
    direct: bool,
    /// Trang chặn trình tải (403), đọc được khi giả làm Chrome → bước tải cũng giả làm Chrome.
    impersonate: bool,
    /// Tên bài / nghệ sĩ (video nhạc, kênh Topic) — tìm lời bài hát.
    track: Option<String>,
    artist: Option<String>,
}

/// Đọc thông tin link (`yt-dlp -J`): tiêu đề, thời lượng, phụ đề có sẵn.
#[tauri::command]
pub async fn media_url_info(url: String, cookies: Option<String>) -> Result<UrlInfo, String> {
    check_url(&url)?;
    let cookie = cookie_args(&cookies)?;
    let Some(yt) = ytdlp_path() else {
        if is_direct_media(&url) && ffmpeg_path().is_some() {
            let title = url.split(['?', '#']).next().unwrap_or(&url).rsplit('/').next().unwrap_or("video").to_string();
            return Ok(UrlInfo { title, direct: true, site: "direct".into(), ..Default::default() });
        }
        return Err("__NEED_YTDLP__".into());
    };
    let run = |imp: bool| {
        let mut cmd = tokio::process::Command::new(&yt);
        cmd.args(["-J", "--no-playlist", "--no-warnings"]).args(&cookie);
        if imp {
            cmd.args(["--impersonate", "chrome"]);
        }
        cmd.args(["--", url.trim()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        async move {
            let child = cmd.spawn().map_err(|e| format!("Không chạy được yt-dlp: {e}"))?;
            crate::procjob::adopt(child.id());
            let out = tokio::time::timeout(std::time::Duration::from_secs(90), child.wait_with_output())
                .await
                .map_err(|_| "__TIMEOUT__".to_string())?
                .map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(ytdlp_error(&String::from_utf8_lossy(&out.stderr)));
            }
            Ok(out.stdout)
        }
    };
    let mut impersonate = false;
    let stdout = match run(false).await {
        // 403: thử lại giả làm Chrome; vẫn lỗi thì báo lỗi lần đầu (lần sau có thể chỉ là "không có curl_cffi").
        Err(e) if is_forbidden(&e) => match run(true).await {
            Ok(o) => {
                impersonate = true;
                o
            }
            Err(_) => return Err(e),
        },
        r => r?,
    };
    let v: serde_json::Value = serde_json::from_slice(&stdout).map_err(|e| format!("yt-dlp trả dữ liệu lạ: {e}"))?;
    let keys = |k: &str| -> Vec<String> {
        let mut ks: Vec<String> = v.get(k).and_then(|o| o.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default();
        ks.retain(|x| x != "live_chat");
        ks.sort();
        ks
    };
    let mut auto = keys("automatic_captions");
    // YouTube: "en-orig" = phụ đề tự động gốc; "en" có thể là bản dịch máy của nó sang en. Bỏ các bản tự dịch kiểu "xx-yy".
    auto.retain(|x| !x.contains('-') || x.ends_with("-orig"));
    let num = |k: &str| v.get(k).and_then(|x| x.as_f64());
    Ok(UrlInfo {
        title: v.get("title").and_then(|x| x.as_str()).unwrap_or("video").to_string(),
        duration: num("duration"),
        site: v.get("extractor_key").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        width: num("width").map(|x| x as u32),
        height: num("height").map(|x| x as u32),
        subs: keys("subtitles"),
        auto_subs: auto,
        direct: false,
        impersonate,
        track: v.get("track").and_then(|x| x.as_str()).map(String::from),
        artist: v.get("artist").or_else(|| v.get("creator")).or_else(|| v.get("artists").and_then(|a| a.get(0))).and_then(|x| x.as_str()).map(String::from),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Downloaded {
    /// Thư mục tạm chứa mọi thứ (UI xoá khi xong).
    dir: String,
    video: String,
    /// File phụ đề tải kèm (json3 / vtt / srt) nếu xin và có.
    subs: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DlEvent {
    /// `part`: yt-dlp tải hình và tiếng riêng (part 1, 2…) rồi ghép.
    Progress { done: u64, total: u64, part: u32 },
    Merge,
}

/// Tải video (≤1080p, ưu tiên MP4 H.264 cho nhẹ + in phụ đề nhanh) vào thư mục tạm. `sub_lang`: tải kèm phụ đề
/// ngôn ngữ đó (`sub_auto` = phụ đề tự động).
#[tauri::command]
pub async fn media_download(
    window: tauri::Window,
    id: String,
    url: String,
    sub_lang: Option<String>,
    sub_auto: bool,
    cookies: Option<String>,
    impersonate: Option<bool>,
    on_progress: Channel<DlEvent>,
) -> Result<Downloaded, String> {
    check_url(&url)?;
    let cookie = cookie_args(&cookies)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = temp_dir().join(format!("dl-{stamp:x}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let notify = Arc::new(Notify::new());
    jobs().lock().unwrap().insert(id.clone(), (Arc::new(AtomicBool::new(false)), notify.clone()));
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Media, &id);
    let imp = impersonate.unwrap_or(false);
    let mut res = download_into(&dir, &url, sub_lang.clone(), sub_auto, cookie.clone(), imp, notify.clone(), on_progress.clone()).await;
    // 403 mà chưa giả làm Chrome → thử lại một lần (lỗi lần sau không rõ hơn → giữ lỗi lần đầu).
    if !imp && res.as_ref().is_err_and(|e| is_forbidden(e)) {
        if let Ok(d) = download_into(&dir, &url, sub_lang, sub_auto, cookie, true, notify, on_progress).await {
            res = Ok(d);
        }
    }
    jobs().lock().unwrap().remove(&id);
    if res.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    res
}

/// ffmpeg có tuỳ chọn nới đuôi đoạn HLS (ffmpeg ≥ 7.1: mặc định từ chối đoạn có đuôi lạ — trang xem phim hay ngụy
/// trang đoạn .ts thành .jpg/.png/.html).
fn ffmpeg_hls_lenient(ff: &Path) -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        let mut cmd = std::process::Command::new(ff);
        cmd.args(["-hide_banner", "-h", "demuxer=hls"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).contains("extension_picky")).unwrap_or(false)
    })
}

/// Channel tiến trình con: giá trị r (0..1) → `from + r * span` trên Channel gốc (chia thanh tiến trình theo bước).
fn scaled(ch: &Channel<f64>, from: f64, span: f64) -> Channel<f64> {
    let ch = ch.clone();
    Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(j) = body {
            if let Ok(r) = j.parse::<f64>() {
                let _ = ch.send(from + r * span);
            }
        }
        Ok(())
    })
}

/// Một luồng bắt được trong cửa sổ "Bắt video" (sniff.rs).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamReq {
    url: String,
    kind: String,
    referer: Option<String>,
    origin: Option<String>,
    ua: Option<String>,
}

/// Tải luồng bắt được (HLS / DASH / file) bằng ffmpeg, gửi kèm User-Agent / Referer / Origin của trình duyệt và
/// cookie của cửa sổ trang `label` → trang thấy y như trình duyệt đang phát. `progress`: 0..1 theo `duration`.
#[tauri::command]
pub async fn media_download_stream(
    window: tauri::Window,
    id: String,
    label: String,
    stream: StreamReq,
    duration: Option<f64>,
    on_progress: Channel<f64>,
) -> Result<Downloaded, String> {
    check_url(&stream.url)?;
    let ff = ffmpeg_path().ok_or("__NEED_FFMPEG__")?;
    let clean = |s: &Option<String>| s.as_deref().map(str::trim).filter(|v| !v.is_empty() && !v.contains(['\r', '\n'])).map(String::from);
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into()];
    if let Some(ua) = clean(&stream.ua) {
        args.extend(["-user_agent".into(), ua]);
    }
    let mut hdr = String::new();
    if let Some(r) = clean(&stream.referer) {
        hdr.push_str(&format!("Referer: {r}\r\n"));
    }
    if let Some(o) = clean(&stream.origin) {
        hdr.push_str(&format!("Origin: {o}\r\n"));
    }
    if !hdr.is_empty() {
        args.extend(["-headers".into(), hdr]);
    }
    if let Some(c) = crate::sniff::ffmpeg_cookies(window.app_handle(), &label, &stream.url) {
        args.extend(["-cookies".into(), c]);
    }
    if stream.kind == "hls" && ffmpeg_hls_lenient(&ff) {
        args.extend(["-allowed_extensions".into(), "ALL".into(), "-allowed_segment_extensions".into(), "ALL".into(), "-extension_picky".into(), "0".into()]);
    }
    args.extend(["-i".into(), stream.url.trim().to_string()]);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = temp_dir().join(format!("dl-{stamp:x}"));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let notify = Arc::new(Notify::new());
    jobs().lock().unwrap().insert(id.clone(), (Arc::new(AtomicBool::new(false)), notify.clone()));
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Media, &id);
    // HLS: bộ tải riêng (song song, cắt byte rác đầu đoạn ngụy trang .html/.jpg, AES-128) rồi ffmpeg chỉ ghép lại.
    if stream.kind == "hls" {
        let app = window.app_handle().clone();
        let lbl = label.clone();
        let cookie_fn: crate::hlsdl::CookieFn = Arc::new(move |u: &str| crate::sniff::cookie_header(&app, &lbl, u));
        let res = async {
            let ctx = crate::hlsdl::Ctx::new(clean(&stream.ua), clean(&stream.referer), clean(&stream.origin), cookie_fn)?;
            // Tải chiếm 95% thanh tiến trình, ghép 5%.
            let (v, a) = crate::hlsdl::download(&ctx, stream.url.trim(), &dir, notify.clone(), scaled(&on_progress, 0.0, 0.95)).await?;
            let mut last = Err(String::new());
            for ext in ["mp4", "mkv"] {
                let out = dir.join(format!("video.{ext}")).to_string_lossy().into_owned();
                let mut a2: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into(), "-i".into(), v.to_string_lossy().into_owned()];
                if let Some(au) = &a {
                    a2.extend(["-i".into(), au.to_string_lossy().into_owned(), "-map".into(), "0:v:0".into(), "-map".into(), "1:a:0".into()]);
                }
                a2.extend(["-sn".into(), "-dn".into(), "-c".into(), "copy".into(), "-progress".into(), "pipe:1".into(), "-nostats".into(), out.clone()]);
                last = run_ffmpeg(&ff, &a2, None, &out, duration, notify.clone(), scaled(&on_progress, 0.95, 0.05)).await.map(|_| out);
                if last.is_ok() || last.as_ref().is_err_and(|e| e == "__CANCELLED__") {
                    break;
                }
            }
            let _ = std::fs::remove_file(&v);
            if let Some(au) = &a {
                let _ = std::fs::remove_file(au);
            }
            last
        }
        .await;
        jobs().lock().unwrap().remove(&id);
        return match res {
            Ok(video) => Ok(Downloaded { dir: dir.to_string_lossy().into_owned(), video, subs: None }),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        };
    }
    // MP4 trước (in chữ nhanh, trình phát nào cũng mở); codec không vừa MP4 thì MKV.
    let mut res = Err(String::new());
    for ext in ["mp4", "mkv"] {
        let out = dir.join(format!("video.{ext}")).to_string_lossy().into_owned();
        let mut a = args.clone();
        // KHÔNG -map: cách chọn mặc định của ffmpeg lấy bản hình ĐỘ PHÂN GIẢI CAO NHẤT + tiếng tốt nhất của playlist
        // master (`-map 0:v:0` = bản đầu tiên, thường thấp — đã gặp 720p thay vì 1080p). Bỏ phụ đề / data (copy vào MP4 lỗi).
        a.extend(["-sn".into(), "-dn".into(), "-c".into(), "copy".into(), "-progress".into(), "pipe:1".into(), "-nostats".into(), out.clone()]);
        res = run_ffmpeg(&ff, &a, None, &out, duration, notify.clone(), on_progress.clone()).await.map(|_| out);
        if res.is_ok() || res.as_ref().is_err_and(|e| e == "__CANCELLED__") {
            break;
        }
    }
    jobs().lock().unwrap().remove(&id);
    match res {
        Ok(video) => Ok(Downloaded { dir: dir.to_string_lossy().into_owned(), video, subs: None }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            let low = e.to_ascii_lowercase();
            Err(if low.contains("403") || low.contains("forbidden") {
                format!("__FORBIDDEN__\n{e}")
            } else if low.contains("404") || low.contains("410") {
                format!("__STREAM_EXPIRED__\n{e}")
            } else {
                e
            })
        }
    }
}

async fn download_into(
    dir: &Path,
    url: &str,
    sub_lang: Option<String>,
    sub_auto: bool,
    cookie: Vec<String>,
    impersonate: bool,
    cancel: Arc<Notify>,
    progress: Channel<DlEvent>,
) -> Result<Downloaded, String> {
    let s = |v: &str| v.to_string();
    let Some(yt) = ytdlp_path() else {
        // Không có yt-dlp: link file trực tiếp → ffmpeg chép nguyên luồng.
        let ff = ffmpeg_path().filter(|_| is_direct_media(url)).ok_or("__NEED_YTDLP__")?;
        let out = dir.join("video.mp4").to_string_lossy().into_owned();
        let args = vec![s("-hide_banner"), s("-nostdin"), s("-y"), s("-i"), s(url.trim()), s("-c"), s("copy"), s("-progress"), s("pipe:1"), s("-nostats"), out.clone()];
        let ch: Channel<f64> = Channel::new(|_| Ok(()));
        run_ffmpeg(&ff, &args, None, &out, None, cancel, ch).await?;
        return Ok(Downloaded { dir: dir.to_string_lossy().into_owned(), video: out, subs: None });
    };
    let mut args: Vec<String> = vec![
        s("--no-playlist"),
        s("--newline"),
        s("--no-mtime"),
        s("-f"),
        s("bv*[height<=1080][vcodec^=avc1]+ba[ext=m4a]/bv*[height<=1080]+ba/b[height<=1080]/b"),
        s("--merge-output-format"),
        s("mp4"),
        s("-o"),
        dir.join("video.%(ext)s").to_string_lossy().into_owned(),
        s("--progress-template"),
        s("download:__DS__ %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s"),
    ];
    // Chỉ truyền đường dẫn ĐẦY ĐỦ: `--ffmpeg-location ffmpeg` (tên trơn) bị yt-dlp coi là không có ffmpeg → không ghép
    // hình + tiếng (để lại video.f133.mp4 + video.f140.m4a, --no-warnings giấu luôn cảnh báo). Tên trơn = có trong PATH,
    // yt-dlp tự tìm được.
    if let Some(ff) = ffmpeg_path().filter(|f| f.is_absolute()) {
        args.extend([s("--ffmpeg-location"), ff.to_string_lossy().into_owned()]);
    }
    if let Some(l) = sub_lang.as_deref().filter(|l| !l.is_empty()) {
        args.push(s(if sub_auto { "--write-auto-subs" } else { "--write-subs" }));
        args.extend([s("--sub-langs"), s(l), s("--sub-format"), s("json3/vtt/srt/best")]);
    }
    args.extend(cookie);
    if impersonate {
        args.extend([s("--impersonate"), s("chrome")]);
    }
    args.extend([s("--"), s(url.trim())]);

    let mut cmd = tokio::process::Command::new(&yt);
    cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| format!("Không chạy được yt-dlp: {e}"))?;
    crate::procjob::adopt(child.id());
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stderr = child.stderr.take().unwrap();
    let err_task = tokio::spawn(async move {
        let mut b = Vec::new();
        let _ = stderr.read_to_end(&mut b).await; // byte thô — xem chú thích ở run_ffmpeg
        String::from_utf8_lossy(&b).into_owned()
    });
    let prog = async {
        let mut part = 0u32;
        let mut last_done = u64::MAX;
        while let Ok(Some(l)) = stdout.next_line().await {
            if let Some(rest) = l.strip_prefix("__DS__ ") {
                let n: Vec<u64> = rest.split(' ').map(|x| x.parse::<f64>().map(|f| f as u64).unwrap_or(0)).collect();
                let done = n.first().copied().unwrap_or(0);
                let total = n.get(1).copied().filter(|t| *t > 0).or(n.get(2).copied()).unwrap_or(0);
                if done < last_done && (last_done == u64::MAX || done < last_done / 2) {
                    part += 1; // bắt đầu file mới (hình → tiếng)
                }
                last_done = done;
                let _ = progress.send(DlEvent::Progress { done, total, part });
            } else if l.starts_with("[Merger]") || l.starts_with("[VideoConvertor]") {
                let _ = progress.send(DlEvent::Merge);
            }
        }
    };
    let status = tokio::select! {
        _ = prog => child.wait().await.map_err(|e| e.to_string())?,
        _ = cancel.notified() => {
            let _ = child.kill().await;
            return Err("__CANCELLED__".into());
        }
    };
    let err = err_task.await.unwrap_or_default();
    if !status.success() {
        return Err(ytdlp_error(&err));
    }
    // video.mp4 (hoặc .mkv/.webm nếu không ghép được mp4) + video.<lang>.json3|vtt|srt
    let mut video = None;
    let mut subs = None;
    for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        let path = e.path().to_string_lossy().into_owned();
        if name.ends_with(".json3") || name.ends_with(".vtt") || name.ends_with(".srt") {
            subs = Some(path);
        } else if name.starts_with("video.") && !name.ends_with(".part") && !name.ends_with(".ytdl") {
            // video.f133.mp4 / video.f140.m4a = phần chưa ghép → bỏ; nhận video.mp4 / .mkv / .webm (đã ghép hoặc một file sẵn).
            if !is_fragment(&name) {
                video = Some(path);
            }
        }
    }
    let video = video.ok_or_else(|| {
        if err.trim().is_empty() {
            "yt-dlp tải xong nhưng không ghép được hình + tiếng (thiếu ffmpeg?)".to_string()
        } else {
            format!("yt-dlp không tạo ra file video. {}", ytdlp_raw(&err))
        }
    })?;
    Ok(Downloaded { dir: dir.to_string_lossy().into_owned(), video, subs })
}

/// `video.f133.mp4` / `video.f140-drc.m4a`: phần hình / tiếng yt-dlp tải riêng (chưa ghép / không ghép được).
fn is_fragment(name: &str) -> bool {
    let Some(mid) = name.strip_prefix("video.f") else { return false };
    let Some((id, ext)) = mid.split_once('.') else { return false };
    id.starts_with(|c: char| c.is_ascii_digit()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !ext.is_empty() && !ext.contains('.')
}

/// Đọc file chữ (phụ đề tải về) — chỉ trong thư mục tạm của tool.
#[tauri::command]
pub fn media_read_text(path: String) -> Result<String, String> {
    if !in_temp(Path::new(&path)) {
        return Err("chỉ đọc được file tạm của tool".into());
    }
    std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| format!("{path}: {e}"))
}

#[cfg(test)]
mod ytdlp_err_tests {
    use super::*;

    #[test]
    fn codes() {
        let c = |e: &str| ytdlp_error(e).split('\n').next().unwrap().to_string();
        assert_eq!(c("ERROR: [generic] tap-05-116541: Unable to download webpage: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>)"), "__FORBIDDEN__");
        assert_eq!(ytdlp_error("WARNING: x\nERROR: [generic] a: HTTP Error 403: Forbidden").split_once('\n').unwrap().1, "ERROR: [generic] a: HTTP Error 403: Forbidden");
        assert_eq!(c("ERROR: Unsupported URL: https://example.com/"), "__UNSUPPORTED_URL__");
        assert_eq!(c("ERROR: [youtube] x: Sign in to confirm you're not a bot. Use --cookies-from-browser"), "__BOT_CHECK__");
        assert_eq!(c("ERROR: [tiktok] x: HTTP Error 429: Too Many Requests"), "__RATE_LIMIT__");
        assert_eq!(c("ERROR: [youtube] x: Private video. Sign in if you've been granted access"), "__NEED_LOGIN__");
        assert_eq!(c("ERROR: [youtube] x: The uploader has not made this video available in your country"), "__GEO__");
        assert_eq!(c("ERROR: [generic] x: Unable to download webpage: HTTP Error 404: Not Found"), "__UNAVAILABLE__");
        assert_eq!(c("ERROR: [youtube] x: Requested format is not available"), "__NO_FORMAT__");
        assert_eq!(c("ERROR: [generic] x: Unable to download webpage: <urlopen error [Errno 11001] getaddrinfo failed>"), "__NETWORK__");
        assert_eq!(c("ERROR: [youtube] x: This live event will begin in 3 hours."), "__LIVE__");
        assert_eq!(c("ERROR: [generic] x: Unable to download webpage: HTTP Error 502: Bad Gateway"), "__SERVER_ERROR__");
        assert!(ytdlp_error("ERROR: something new").starts_with("ERROR: something new"));
        assert!(ytdlp_error("ERROR: could not copy Chrome cookie database").starts_with("__COOKIE_FAIL__:"));
    }
}
