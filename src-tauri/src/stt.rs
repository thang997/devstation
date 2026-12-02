//! Tool "Speech → Text": nhận dạng giọng nói OFFLINE bằng **Vosk** (Apache-2.0) — tiếng Anh / tiếng Nhật.
//!
//! - Bộ chạy `libvosk.dll` (+ runtime GCC đi kèm) và mô hình KHÔNG đóng gói vào bộ cài: tải về lần đầu dùng từ nguồn
//!   chính thức (GitHub alphacep / alphacephei.com), **kiểm SHA-256 ghim sẵn** rồi mới giải nén vào
//!   `%LOCALAPPDATA%/DevStation/vosk/`. Tải tiếp được khi rớt mạng (Range).
//! - Nạp dll lúc chạy bằng `libloading` (C API của Vosk: model_new / recognizer_new / accept_waveform / result…).
//! - Âm thanh vào: PCM 16 kHz mono 16-bit — máy có ffmpeg thì ffmpeg giải mã thẳng ra stdout (không file tạm);
//!   không có thì UI giải mã bằng WebView thành WAV tạm rồi truyền đường dẫn.
//! - Trả danh sách từ kèm mốc thời gian; UI ghép thành câu / phụ đề và gọi dịch (`stt_translate` → code dịch của
//!   app Web Translate).

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::ipc::Channel;
use tauri::Manager;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct Pack {
    id: &'static str,
    url: &'static str,
    sha256: &'static str,
    size: u64,
    /// Thư mục đích (trong `vosk/`).
    dir: &'static str,
    /// RAM (MB) một tiến trình nhận dạng cần khi nạp mô hình này (đo bằng PrivateMemorySize) — quyết định số tiến trình chạy song song.
    ram_mb: u64,
    /// Gói là MỘT file (không phải zip) → lưu thành `<dir>/<file>` (mô hình ggml của Whisper).
    file: Option<&'static str>,
    /// Zip lớn mà chỉ cần vài file → chỉ giải nén các file này (tên file, không kể thư mục).
    keep: Option<&'static [&'static str]>,
}

#[cfg(all(windows, target_arch = "x86_64"))]
const RUNTIME: Option<Pack> = Some(Pack {
    id: "runtime",
    url: "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-win64-0.3.45.zip",
    sha256: "f1dcc9cca460630f81ea8f71794f69c80bed6556d2a4e6237b5785e1d2dff34b",
    size: 14_882_445,
    dir: "runtime-0.3.45",
    ram_mb: 0,
    file: None,
    keep: None,
});
#[cfg(not(all(windows, target_arch = "x86_64")))]
const RUNTIME: Option<Pack> = None;

/// Mô hình theo ngôn ngữ: `<lang>` = bản **Chính xác** (lớn), `<lang>-fast` = bản **Nhanh** (small). Đo trên máy 8 luồng
/// (âm thanh 1:43, một tiến trình): small ~25s, en lgraph ~120s, ja 0.22 ~180s. RAM mỗi tiến trình: xem `ram_mb`.
const MODELS: [Pack; 4] = [
    Pack {
        // lgraph (130 MB, giải nén 214 MB): chính xác hơn bản small khi có nhạc nền / nói nhanh (bản đầy đủ 1,8 GB quá nặng).
        id: "en",
        url: "https://alphacephei.com/vosk/models/vosk-model-en-us-0.22-lgraph.zip",
        sha256: "d9838b4aaa82a75c4a17f5aca300eaca129aaab2a7cbf951bafbb500eb9c4334",
        size: 130_557_655,
        dir: "vosk-model-en-us-0.22-lgraph",
        ram_mb: 1450,
        file: None,
        keep: None,
    },
    Pack {
        // Bản lớn (1 GB, giải nén 1,6 GB; CER csj 8.40 so với 9.52 của small) — nạp ~6s, ~2,7 GB RAM mỗi tiến trình.
        id: "ja",
        url: "https://alphacephei.com/vosk/models/vosk-model-ja-0.22.zip",
        sha256: "af620db815ef716f90355f911092ba0c7454d91d793ecdd8dee2df6342e0e9cc",
        size: 1_045_975_323,
        dir: "vosk-model-ja-0.22",
        ram_mb: 2800,
        file: None,
        keep: None,
    },
    Pack {
        id: "en-fast",
        url: "https://alphacephei.com/vosk/models/vosk-model-small-en-us-0.15.zip",
        sha256: "30f26242c4eb449f948e42cb302dd7a686cb29a3423a8367f99ff41780942498",
        size: 41_205_931,
        dir: "vosk-model-small-en-us-0.15",
        ram_mb: 700,
        file: None,
        keep: None,
    },
    Pack {
        id: "ja-fast",
        url: "https://alphacephei.com/vosk/models/vosk-model-small-ja-0.22.zip",
        sha256: "efa092d280153a77615e9e0c7d7283e93e600de3d19d3bec686c57ef19d52eac",
        size: 49_704_573,
        dir: "vosk-model-small-ja-0.22",
        ram_mb: 750,
        file: None,
        keep: None,
    },
];

/// **Whisper trên máy** (whisper.cpp, MIT): bộ chạy CPU x64 (`whisper-cli.exe`, tự chọn bản AVX2/AVX512… theo CPU) +
/// mô hình large-v3-turbo lượng tử q5_0 (574 MB). Đo (Ryzen 5 2400G, 8 luồng): bài hát tiếng Nhật 5 phút — chính xác
/// gần như lời gốc, nhưng ~1000s với beam search mặc định (chậm hơn thời gian thật ~3,4 lần).
#[cfg(all(windows, target_arch = "x86_64"))]
const WHISPER: [Pack; 2] = [
    Pack {
        id: "whisper",
        url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
        sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
        size: 9_168_428,
        dir: "whisper-b5907",
        ram_mb: 0,
        file: None,
        keep: None,
    },
    Pack {
        id: "whisper-turbo",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        size: 574_041_195,
        dir: "whisper-large-v3-turbo-q5_0",
        ram_mb: 0,
        file: Some("ggml-large-v3-turbo-q5_0.bin"),
        keep: None,
    },
];
#[cfg(not(all(windows, target_arch = "x86_64")))]
const WHISPER: [Pack; 0] = [];

/// **MuPDF** (AGPL, Artifex) cho app PDF: xoá THẬT nội dung (redaction — gỡ chữ theo ký tự, xoá ảnh, không vẽ ô đè).
/// Chạy như CHƯƠNG TRÌNH RIÊNG (`mutool run pdf_redact.js`), không liên kết vào app. Zip chính thức 94 MB, chỉ giữ
/// `mutool.exe` (46 MB) + giấy phép. Đã thử: xoá chữ giữ nguyên vị trí phần còn lại, ảnh mất khỏi file.
#[cfg(all(windows, target_arch = "x86_64"))]
const MUPDF: Option<Pack> = Some(Pack {
    id: "mupdf",
    url: "https://mupdf.com/downloads/archive/mupdf-1.28.0-windows.zip",
    sha256: "a0ee869bf38ee66b19cd30c281d04e91215f812f0cb20177cd1f69c74c33eb22",
    size: 94_238_502,
    dir: "mupdf-1.28.0",
    ram_mb: 0,
    file: None,
    keep: Some(&["mutool.exe", "COPYING.txt"]),
});
#[cfg(not(all(windows, target_arch = "x86_64")))]
const MUPDF: Option<Pack> = None;

/// Công cụ cho Video Translate khi máy CHƯA có sẵn (máy có thì vẫn dùng bản của máy — media.rs dò trước):
/// - **ffmpeg** 9.1 bản "essentials" của gyan.dev (tải từ GitHub GyanD/codexffmpeg) (GPL — chương trình riêng, không liên kết vào app; ffmpeg.org giới thiệu),
///   zip 114 MB chỉ giữ `ffmpeg.exe`.
/// - **yt-dlp** (Unlicense) từ GitHub Releases chính thức; bản cũ thì `yt-dlp -U` tự cập nhật (`media_ytdlp_update`).
#[cfg(all(windows, target_arch = "x86_64"))]
const TOOLS: [Pack; 2] = [
    Pack {
        id: "ffmpeg",
        // Bản dựng của gyan.dev, lấy từ bản đăng lại trên GitHub của chính Gyan (GyanD/codexffmpeg) — CÙNG file, cùng
        // SHA-256, nhưng gyan.dev tải chỉ ~300 KB/s (114 MB mất > 6 phút), GitHub ~8 MB/s.
        url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
        sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd",
        size: 119_467_219,
        dir: "ffmpeg-9.1",
        ram_mb: 0,
        file: None,
        keep: Some(&["ffmpeg.exe"]),
    },
    Pack {
        id: "ytdlp",
        url: "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp.exe",
        sha256: "622ed48023cac1daa52a3bf3a6ac38f03514de214b5f0fa069389fd0f6d17e5c",
        size: 23_627_865,
        dir: "yt-dlp",
        ram_mb: 0,
        file: Some("yt-dlp.exe"),
        keep: None,
    },
];
#[cfg(not(all(windows, target_arch = "x86_64")))]
const TOOLS: [Pack; 0] = [];

/// File chạy của công cụ đã tải (`ffmpeg` → ffmpeg.exe, `ytdlp` → yt-dlp.exe); chưa tải → None.
pub(crate) fn tool_exe(id: &str) -> Option<PathBuf> {
    let p = TOOLS.iter().find(|p| p.id == id)?;
    let name = if id == "ytdlp" { "yt-dlp.exe" } else { "ffmpeg.exe" };
    let exe = base_dir().join(p.dir).join(name);
    (installed(p) && exe.is_file()).then_some(exe)
}

/// (đã tải, dung lượng tải) của công cụ; nền tảng không có gói → None.
pub(crate) fn tool_status(id: &str) -> Option<(bool, u64)> {
    TOOLS.iter().find(|p| p.id == id).map(|p| (installed(p), p.size))
}

/// Đường dẫn `mutool.exe` khi đã cài gói MuPDF.
pub(crate) fn mutool_path() -> Option<PathBuf> {
    let p = MUPDF.as_ref()?;
    let exe = base_dir().join(p.dir).join("mutool.exe");
    (installed(p) && exe.is_file()).then_some(exe)
}

/// Trạng thái gói MuPDF cho app PDF: (đã cài, dung lượng tải).
pub(crate) fn mupdf_status() -> Option<(bool, u64)> {
    MUPDF.as_ref().map(|p| (installed(p), p.size))
}

/// Đường dẫn `whisper-cli.exe` + mô hình khi đã cài đủ hai gói Whisper.
pub(crate) fn whisper_paths() -> Option<(PathBuf, PathBuf)> {
    let rt = WHISPER.iter().find(|p| p.id == "whisper")?;
    let m = WHISPER.iter().find(|p| p.id == "whisper-turbo")?;
    if !installed(rt) || !installed(m) {
        return None;
    }
    let exe = base_dir().join(rt.dir).join("whisper-cli.exe");
    let model = base_dir().join(m.dir).join(m.file?);
    (exe.is_file() && model.is_file()).then_some((exe, model))
}

fn base_dir() -> PathBuf {
    crate::pdf::data_dir().join("vosk")
}

fn pack(id: &str) -> Option<&'static Pack> {
    if id == "runtime" {
        return RUNTIME.as_ref();
    }
    if id == "mupdf" {
        return MUPDF.as_ref();
    }
    if let Some(t) = TOOLS.iter().find(|m| m.id == id) {
        return Some(t);
    }
    MODELS.iter().chain(WHISPER.iter()).find(|m| m.id == id)
}

/// Đã tải + giải nén xong (có mốc `.ds-ok`).
fn installed(p: &Pack) -> bool {
    base_dir().join(p.dir).join(".ds-ok").is_file()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackInfo {
    id: String,
    installed: bool,
    size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SttStatus {
    /// Nền tảng có bộ chạy Vosk tải sẵn được không (hiện chỉ Windows x64).
    supported: bool,
    packs: Vec<PackInfo>,
}

#[tauri::command]
pub fn stt_status() -> SttStatus {
    let mut packs: Vec<PackInfo> = Vec::new();
    if let Some(r) = RUNTIME.as_ref() {
        packs.push(PackInfo { id: r.id.into(), installed: installed(r), size: r.size });
    }
    for m in MODELS.iter().chain(WHISPER.iter()) {
        packs.push(PackInfo { id: m.id.into(), installed: installed(m), size: m.size });
    }
    SttStatus { supported: RUNTIME.is_some(), packs }
}

// ───────────────────────── huỷ ─────────────────────────

fn jobs() -> &'static Mutex<std::collections::HashMap<String, Arc<AtomicBool>>> {
    static J: OnceLock<Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    J.get_or_init(Default::default)
}

pub(crate) fn job_start(id: &str) -> Arc<AtomicBool> {
    let f = Arc::new(AtomicBool::new(false));
    jobs().lock().unwrap().insert(id.to_string(), f.clone());
    f
}

pub(crate) fn job_end(id: &str) {
    jobs().lock().unwrap().remove(id);
}

/// Bỏ mô hình khỏi RAM (chỉ tiến trình con / test dùng mô hình trong tiến trình).
#[cfg(test)]
fn free_model() {
    if let Some(m) = MODEL.lock().unwrap().take() {
        m.free();
    }
}

#[tauri::command]
pub fn stt_cancel(id: String) {
    if let Some(f) = jobs().lock().unwrap().get(&id) {
        f.store(true, Ordering::Relaxed);
    }
}

// ───────────────────────── tải + giải nén ─────────────────────────

fn http() -> &'static reqwest::Client {
    static H: OnceLock<reqwest::Client> = OnceLock::new();
    H.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(20))
            .read_timeout(std::time::Duration::from_secs(60))
            .user_agent("DevStation")
            .build()
            .unwrap_or_default()
    })
}

/// Tải `p.url` về `<base>/<dir>.zip.part` (tải tiếp nếu đã có một phần), kiểm SHA-256. `progress`: [đã tải, tổng].
async fn download(p: &Pack, cancel: &AtomicBool, progress: &Channel<[u64; 2]>) -> Result<PathBuf, String> {
    let base = base_dir();
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let part = base.join(format!("{}.zip.part", p.dir));
    let mut tries = 0;
    loop {
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if have >= p.size {
            break;
        }
        let res = async {
            let mut req = http().get(p.url);
            if have > 0 {
                req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
            }
            let mut resp = req.send().await.map_err(|e| e.to_string())?;
            let status = resp.status();
            if !status.is_success() {
                return Err(format!("HTTP {status}"));
            }
            // Máy chủ bỏ qua Range (200 thay vì 206) → ghi lại từ đầu.
            let append = have > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&part)
                .map_err(|e| e.to_string())?;
            let mut done = if append { have } else { 0 };
            while let Some(c) = resp.chunk().await.map_err(|e| e.to_string())? {
                if cancel.load(Ordering::Relaxed) {
                    return Err("__CANCELLED__".into());
                }
                f.write_all(&c).map_err(|e| e.to_string())?;
                done += c.len() as u64;
                let _ = progress.send([done, p.size]);
            }
            Ok(())
        }
        .await;
        match res {
            Ok(()) => {}
            Err(e) if e == "__CANCELLED__" => return Err(e),
            Err(e) => {
                tries += 1;
                if tries >= 4 {
                    return Err(format!("Tải {} lỗi: {e}", p.url));
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
        if std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0) >= p.size {
            break;
        }
    }
    // Kiểm SHA-256 (file sai = xoá để lần sau tải lại từ đầu).
    let part2 = part.clone();
    let expect = p.sha256;
    let ok = tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        let mut f = std::fs::File::open(&part2).map_err(|e| e.to_string())?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok(got == expect)
    })
    .await
    .map_err(|e| e.to_string())??;
    if !ok {
        let _ = std::fs::remove_file(&part);
        return Err("__BAD_HASH__".into());
    }
    Ok(part)
}

/// Giải nén zip vào `<base>/<dir>` (bỏ thư mục gốc chung trong zip), ghi mốc `.ds-ok`.
fn extract(zip_path: &Path, dir: &str, keep: Option<&[&str]>) -> Result<(), String> {
    let base = base_dir();
    let tmp = base.join(format!("{dir}.ds-tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("File zip hỏng: {e}"))?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = e.enclosed_name() else { continue };
        // Bỏ thành phần đầu (vd. "vosk-model-small-en-us-0.15/…").
        let rel: PathBuf = rel.components().skip(1).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let rel = if let Some(k) = keep {
            // Chỉ giữ vài file (theo tên, ở mọi độ sâu — vd. ffmpeg nằm trong bin/) → đặt thẳng vào thư mục gói.
            let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if e.is_dir() || !k.contains(&name.as_str()) {
                continue;
            }
            PathBuf::from(name)
        } else {
            rel
        };
        let out = tmp.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
    }
    std::fs::write(tmp.join(".ds-ok"), b"ok").map_err(|e| e.to_string())?;
    let dst = base.join(dir);
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(zip_path);
    Ok(())
}

/// Tải + cài một gói (`runtime` | `en` | `ja`). `progress`: [đã tải, tổng] byte.
#[tauri::command]
pub async fn stt_download(window: tauri::Window, id: String, pack_id: String, on_progress: Channel<[u64; 2]>) -> Result<(), String> {
    let p = pack(&pack_id).ok_or_else(|| format!("Gói không hỗ trợ trên máy này: {pack_id}"))?;
    if installed(p) {
        return Ok(());
    }
    let cancel = job_start(&id);
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Stt, &id);
    let res = async {
        let zip = download(p, &cancel, &on_progress).await?;
        let dir = p.dir;
        if let Some(name) = p.file {
            // Gói một file: đặt vào thư mục riêng + mốc `.ds-ok`.
            let d = base_dir().join(dir);
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
            std::fs::rename(&zip, d.join(name)).map_err(|e| e.to_string())?;
            return std::fs::write(d.join(".ds-ok"), b"ok").map_err(|e| e.to_string());
        }
        let keep = p.keep;
        tauri::async_runtime::spawn_blocking(move || extract(&zip, dir, keep)).await.map_err(|e| e.to_string())?
    }
    .await;
    job_end(&id);
    res
}

/// Xoá một gói đã cài (giải phóng dung lượng).
#[tauri::command]
pub fn stt_remove(pack_id: String) -> Result<(), String> {
    let p = pack(&pack_id).ok_or("Gói không hợp lệ")?;
    if !jobs().lock().unwrap().is_empty() {
        return Err("Đang nhận dạng — chờ xong rồi xoá".into());
    }
    std::fs::remove_dir_all(base_dir().join(p.dir)).map_err(|e| e.to_string())
}

// ───────────────────────── Vosk (FFI) ─────────────────────────

type ModelNew = unsafe extern "C" fn(*const std::ffi::c_char) -> *mut std::ffi::c_void;
type ModelFree = unsafe extern "C" fn(*mut std::ffi::c_void);
type RecNew = unsafe extern "C" fn(*mut std::ffi::c_void, f32) -> *mut std::ffi::c_void;
type RecSetWords = unsafe extern "C" fn(*mut std::ffi::c_void, std::ffi::c_int);
type RecAccept = unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char, std::ffi::c_int) -> std::ffi::c_int;
type RecResult = unsafe extern "C" fn(*mut std::ffi::c_void) -> *const std::ffi::c_char;
type RecFree = unsafe extern "C" fn(*mut std::ffi::c_void);
type SetLogLevel = unsafe extern "C" fn(std::ffi::c_int);

struct Vosk {
    _lib: libloading::Library,
    model_new: ModelNew,
    model_free: ModelFree,
    rec_new: RecNew,
    rec_set_words: RecSetWords,
    rec_accept: RecAccept,
    rec_result: RecResult,
    rec_final: RecResult,
    rec_free: RecFree,
}

static VOSK: Mutex<Option<Arc<Vosk>>> = Mutex::new(None);

fn vosk() -> Result<Arc<Vosk>, String> {
    let mut g = VOSK.lock().unwrap();
    if let Some(v) = g.as_ref() {
        return Ok(v.clone());
    }
    let r = RUNTIME.as_ref().ok_or("__UNSUPPORTED__")?;
    if !installed(r) {
        return Err("__NEED_RUNTIME__".into());
    }
    let dir = base_dir().join(r.dir);
    #[cfg(windows)]
    let lib = unsafe {
        // LOAD_WITH_ALTERED_SEARCH_PATH: dll phụ thuộc (libstdc++, libgcc, winpthread) tìm ở cùng thư mục với libvosk.dll.
        libloading::os::windows::Library::load_with_flags(dir.join("libvosk.dll"), 0x0000_0008).map(libloading::Library::from)
    };
    #[cfg(not(windows))]
    let lib = unsafe { libloading::Library::new(dir.join("libvosk.so")) };
    let lib = lib.map_err(|e| format!("Không nạp được bộ nhận dạng Vosk: {e}"))?;
    let v = unsafe {
        let sym = |name: &[u8]| -> Result<*const (), String> {
            lib.get::<*const ()>(name).map(|s| *s).map_err(|e| format!("Vosk thiếu hàm {}: {e}", String::from_utf8_lossy(name)))
        };
        let set_log: SetLogLevel = std::mem::transmute(sym(b"vosk_set_log_level\0")?);
        set_log(-1); // tắt log Kaldi ra stderr
        Vosk {
            model_new: std::mem::transmute(sym(b"vosk_model_new\0")?),
            model_free: std::mem::transmute(sym(b"vosk_model_free\0")?),
            rec_new: std::mem::transmute(sym(b"vosk_recognizer_new\0")?),
            rec_set_words: std::mem::transmute(sym(b"vosk_recognizer_set_words\0")?),
            rec_accept: std::mem::transmute(sym(b"vosk_recognizer_accept_waveform\0")?),
            rec_result: std::mem::transmute(sym(b"vosk_recognizer_result\0")?),
            rec_final: std::mem::transmute(sym(b"vosk_recognizer_final_result\0")?),
            rec_free: std::mem::transmute(sym(b"vosk_recognizer_free\0")?),
            _lib: lib,
        }
    };
    let v = Arc::new(v);
    *g = Some(v.clone());
    Ok(v)
}

/// Mô hình đang nạp (nạp lại mất ~1-2s → giữ lại giữa các lần nhận dạng cùng ngôn ngữ).
struct Model {
    lang: String,
    ptr: usize,
    vosk: Arc<Vosk>,
}
impl Model {
    fn free(self) {
        unsafe { (self.vosk.model_free)(self.ptr as *mut _) };
    }
}
static MODEL: Mutex<Option<Model>> = Mutex::new(None);

/// Đường dẫn cho API `char*` của Vosk/Kaldi (Windows: bảng mã ANSI). Có ký tự ngoài ASCII (tên user tiếng Việt…)
/// → đổi sang tên ngắn 8.3.
fn c_path(p: &Path) -> Result<std::ffi::CString, String> {
    let s = p.to_string_lossy().into_owned();
    if s.is_ascii() {
        return std::ffi::CString::new(s).map_err(|e| e.to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut buf = vec![0u16; 1024];
        let n = unsafe { windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if n > 0 && (n as usize) < buf.len() {
            let short = String::from_utf16_lossy(&buf[..n as usize]);
            if short.is_ascii() {
                return std::ffi::CString::new(short).map_err(|e| e.to_string());
            }
        }
    }
    Err(format!("Đường dẫn mô hình có ký tự đặc biệt, Vosk không mở được: {s}"))
}

/// Con trỏ mô hình cho `lang` (nạp nếu chưa có).
fn model_for(v: &Arc<Vosk>, lang: &str) -> Result<usize, String> {
    let mut g = MODEL.lock().unwrap();
    if let Some(m) = g.as_ref() {
        if m.lang == lang {
            return Ok(m.ptr);
        }
    }
    let p = pack(lang).filter(|p| p.id != "runtime").ok_or("Ngôn ngữ không hỗ trợ")?;
    if !installed(p) {
        return Err(format!("__NEED_MODEL__:{lang}"));
    }
    let path = c_path(&base_dir().join(p.dir))?;
    let ptr = unsafe { (v.model_new)(path.as_ptr()) };
    if ptr.is_null() {
        return Err("Không nạp được mô hình Vosk (file hỏng?) — xoá rồi tải lại".into());
    }
    if let Some(old) = g.take() {
        old.free();
    }
    *g = Some(Model { lang: lang.to_string(), ptr: ptr as usize, vosk: v.clone() });
    Ok(ptr as usize)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Word {
    w: String,
    s: f64,
    e: f64,
}

/// JSON kết quả của Vosk (`set_words(1)`): {"result":[{"word","start","end","conf"}…],"text":"…"}.
fn parse_words(json: &str) -> Vec<Word> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    v.get("result")
        .and_then(|r| r.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| {
                    Some(Word {
                        w: x.get("word")?.as_str()?.to_string(),
                        s: x.get("start")?.as_f64()?,
                        e: x.get("end")?.as_f64()?,
                    })
                })
                .filter(|w| !w.w.is_empty() && w.w != "[unk]")
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SttEvent {
    Progress { ratio: f64 },
    Words { words: Vec<Word> },
}

/// Nguồn PCM 16 kHz mono s16le: ffmpeg (stdout) hoặc file WAV.
enum Source {
    Ffmpeg(std::process::Child),
    Wav(std::fs::File, u64),
}

fn open_source(input: &str, wav: Option<&str>) -> Result<(Source, Option<u64>), String> {
    if let Some(w) = wav {
        let mut f = std::fs::File::open(w).map_err(|e| format!("{w}: {e}"))?;
        // Tìm chunk "data" (UI ghi WAV 16 kHz mono 16-bit, header 44 byte — vẫn dò cho chắc).
        let mut head = [0u8; 12];
        f.read_exact(&mut head).map_err(|e| e.to_string())?;
        if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
            return Err("File WAV không hợp lệ".into());
        }
        loop {
            let mut ch = [0u8; 8];
            f.read_exact(&mut ch).map_err(|_| "WAV thiếu dữ liệu".to_string())?;
            let len = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
            if &ch[0..4] == b"data" {
                return Ok((Source::Wav(f, len), Some(len)));
            }
            std::io::copy(&mut (&mut f).take(len + (len & 1)), &mut std::io::sink()).map_err(|e| e.to_string())?;
        }
    }
    let ff = crate::media::ffmpeg_path().ok_or("__NEED_FFMPEG__")?;
    let mut cmd = std::process::Command::new(ff);
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i", input, "-map", "0:a:0", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().map_err(|e| format!("Không chạy được ffmpeg: {e}"))?;
    crate::procjob::adopt(Some(child.id()));
    Ok((Source::Ffmpeg(child), None))
}

/// Nhận dạng. `lang`: en | ja. `wav`: WAV 16 kHz mono (khi không có ffmpeg). `duration` (giây) để tính %.
/// Từ nhận được gửi dần qua `on_event` (UI hiện chữ ngay), trả về toàn bộ khi xong.
///
/// **Vosk chạy trong TIẾN TRÌNH CON** (chính devstation.exe với `--stt-worker <lang>`, xem `worker_main`): đo được
/// mô hình small ~640 MB, `vosk_model_free` chỉ trả ~120 MB — phần còn lại bộ cấp phát trong libvosk.dll giữ tới khi
/// tiến trình thoát (app dev: tiến trình chính kẹt ~1 GB sau lần nhận dạng đầu). Tiến trình con thoát sau mỗi lượt →
/// Windows thu hồi hết; dll lỗi / crash cũng không kéo app sập theo. Đổi lại mỗi lượt nạp lại mô hình (~1–2s).
#[tauri::command]
pub async fn stt_transcribe(
    window: tauri::Window,
    id: String,
    input: String,
    lang: String,
    model: Option<String>,
    wav: Option<String>,
    duration: Option<f64>,
    on_event: Channel<SttEvent>,
) -> Result<Vec<Word>, String> {
    // Mã gói mô hình: "fast" → bản Nhanh (`<lang>-fast`), còn lại bản Chính xác (`<lang>`). Tiến trình con nạp đúng gói đó.
    let lang = if model.as_deref() == Some("fast") { format!("{lang}-fast") } else { lang };
    let cancel = job_start(&id);
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Stt, &id);
    let res = tauri::async_runtime::spawn_blocking(move || transcribe_in_worker(&input, &lang, wav.as_deref(), duration, &cancel, &on_event))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    job_end(&id);
    res
}

/// Một khúc âm thanh gửi cho tiến trình con: thứ tự, mốc đầu (giây), PCM.
struct Chunk {
    idx: usize,
    offset: f64,
    pcm: Vec<u8>,
}

enum Msg {
    /// Khúc `idx` xong (từ đã cộng mốc đầu), độ dài khúc (giây).
    Done(usize, Vec<Word>, f64),
    Fail(String),
    /// Luồng nạp đã chia xong: tổng số khúc, lỗi đọc nguồn (nếu có).
    FeedEnd(usize, Option<String>),
}

/// 1 giây PCM 16 kHz mono 16-bit.
const BPS: usize = 32_000;

/// RAM trống (MB) theo hệ điều hành; không đọc được → None.
fn avail_ram_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut st: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 {
            return Some(st.ullAvailPhys / (1024 * 1024));
        }
    }
    None
}

/// Số tiến trình nhận dạng chạy song song: mỗi tiến trình Vosk chỉ dùng MỘT lõi, và nạp riêng một bản mô hình
/// (`ram_mb`) → giới hạn theo số lõi (chừa 1 cho ffmpeg / giao diện), RAM đang trống (chừa 1,5 GB) và độ dài âm thanh
/// (không mở thừa tiến trình cho clip ngắn). `DS_STT_WORKERS` ép số tiến trình (đo đạc).
fn worker_count(ram_mb: u64, total_secs: Option<f64>) -> usize {
    if let Some(n) = std::env::var("DS_STT_WORKERS").ok().and_then(|v| v.parse::<usize>().ok()) {
        return n.clamp(1, 16);
    }
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    let by_cpu = cores.saturating_sub(1).clamp(1, 6);
    let by_ram = match avail_ram_mb() {
        Some(free) => (free.saturating_sub(1536) / ram_mb.max(1)) as usize,
        None => 2,
    };
    let by_len = match total_secs {
        Some(t) if t > 0.0 => (t / 20.0).ceil() as usize,
        _ => usize::MAX,
    };
    by_cpu.min(by_ram).min(by_len).max(1)
}

/// Chỗ cắt khúc trong `pcm` (byte, chẵn): khung 100 ms có năng lượng thấp nhất trong `window` giây cuối
/// (= khoảng lặng giữa hai câu) → không cắt giữa từ.
fn quiet_cut(pcm: &[u8], window: usize) -> usize {
    const FRAME: usize = BPS / 10;
    let len = pcm.len() & !1;
    let from = len.saturating_sub(window * BPS);
    let mut best = len;
    let mut best_e = u64::MAX;
    let mut p = from;
    while p + FRAME <= len {
        let e: u64 = pcm[p..p + FRAME].chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() as u64).sum();
        // `<=`: bằng nhau thì lấy chỗ muộn hơn (khúc dài đủ, phần dư ngắn).
        if e <= best_e {
            best_e = e;
            best = p + FRAME / 2;
        }
        p += FRAME;
    }
    best & !1
}

fn spawn_worker(lang: &str) -> Result<std::process::Child, String> {
    // Test: tiến trình test không phải devstation.exe → chỉ ra exe thật bằng DS_STT_EXE.
    let exe = match std::env::var_os("DS_STT_EXE").filter(|_| cfg!(test)) {
        Some(p) => PathBuf::from(p),
        None => std::env::current_exe().map_err(|e| e.to_string())?,
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["--stt-worker", lang])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let w = cmd.spawn().map_err(|e| format!("Không chạy được bộ nhận dạng: {e}"))?;
    crate::procjob::adopt(Some(w.id()));
    Ok(w)
}

/// Nhận dạng **chia khúc, chạy song song kiểu dây chuyền**: luồng nạp đọc PCM (ffmpeg giải mã nhanh hơn thời gian
/// thực nhiều lần) và cắt thành khúc 15–45 giây tại khoảng lặng; N tiến trình con (mỗi cái giữ mô hình đã nạp, xử lý
/// lần lượt nhiều khúc) nhận khúc qua hàng đợi có giới hạn (không dồn cả file 2 tiếng vào RAM); kết quả về lệch thứ tự
/// được xếp lại và gửi lên UI ĐÚNG thứ tự ngay khi khúc liền trước xong (chữ hiện dần). Video 2 tiếng: nhanh ~N lần.
fn transcribe_in_worker(
    input: &str,
    lang: &str,
    wav: Option<&str>,
    duration: Option<f64>,
    cancel: &Arc<AtomicBool>,
    on_event: &Channel<SttEvent>,
) -> Result<Vec<Word>, String> {
    use std::io::BufRead;
    use std::sync::mpsc;
    // Kiểm gói trước (mã lỗi cho UI), tiến trình con chỉ việc nạp.
    let r = RUNTIME.as_ref().ok_or("__UNSUPPORTED__")?;
    if !installed(r) {
        return Err("__NEED_RUNTIME__".into());
    }
    let m = pack(lang).filter(|p| p.id != "runtime").ok_or("Ngôn ngữ không hỗ trợ")?;
    if !installed(m) {
        return Err(format!("__NEED_MODEL__:{lang}"));
    }

    let (mut src, total_bytes) = open_source(input, wav)?;
    let total_secs = total_bytes.map(|b| b as f64 / BPS as f64).or(duration).filter(|d| *d > 0.0);
    let n = worker_count(m.ram_mb, total_secs);
    // Khúc đủ nhỏ để mọi tiến trình có việc sớm (≥3 khúc/tiến trình), không quá ngắn (mất ngữ cảnh ở chỗ cắt).
    let target = total_secs.map(|t| (t / (n as f64 * 3.0)).clamp(15.0, 45.0)).unwrap_or(30.0) as usize;

    // Tiến trình con: giữ trong danh sách chung để huỷ / lỗi thì kill được ngay cả khi đang xử lý khúc dài.
    let children: Arc<Mutex<Vec<std::process::Child>>> = Arc::new(Mutex::new(Vec::new()));
    let kill_all = |children: &Arc<Mutex<Vec<std::process::Child>>>| {
        for c in children.lock().unwrap().iter_mut() {
            let _ = c.kill();
        }
    };
    let (work_tx, work_rx) = mpsc::sync_channel::<Chunk>(n);
    let work_rx = Arc::new(Mutex::new(work_rx));
    let (res_tx, res_rx) = mpsc::channel::<Msg>();
    let mut threads = Vec::new();
    for _ in 0..n {
        let mut child = match spawn_worker(lang) {
            Ok(c) => c,
            Err(e) => {
                kill_all(&children);
                return Err(e);
            }
        };
        let mut w_in = child.stdin.take().unwrap();
        let mut w_out = std::io::BufReader::new(child.stdout.take().unwrap());
        children.lock().unwrap().push(child);
        let rx = work_rx.clone();
        let tx = res_tx.clone();
        threads.push(std::thread::spawn(move || {
            loop {
                let next = rx.lock().unwrap().recv();
                let Ok(c) = next else { break }; // hết khúc → đóng stdin, tiến trình con tự thoát
                let secs = c.pcm.len() as f64 / BPS as f64;
                if w_in.write_all(&(c.pcm.len() as u32).to_le_bytes()).and_then(|_| w_in.write_all(&c.pcm)).and_then(|_| w_in.flush()).is_err() {
                    let _ = tx.send(Msg::Fail("Bộ nhận dạng dừng giữa chừng (tiến trình con thoát bất thường)".into()));
                    break;
                }
                let mut words = Vec::new();
                let mut line = String::new();
                let res = loop {
                    line.clear();
                    match w_out.read_line(&mut line) {
                        Ok(0) | Err(_) => break Err("Bộ nhận dạng dừng giữa chừng (tiến trình con thoát bất thường)".to_string()),
                        Ok(_) => {}
                    }
                    let l = line.trim_end();
                    if let Some(j) = l.strip_prefix("W ") {
                        words.extend(parse_words(j).into_iter().map(|w| Word { s: w.s + c.offset, e: w.e + c.offset, w: w.w }));
                    } else if let Some(e) = l.strip_prefix("E ") {
                        break Err(e.to_string());
                    } else if l == "C" {
                        break Ok(());
                    }
                };
                match res {
                    Ok(()) => {
                        let _ = tx.send(Msg::Done(c.idx, words, secs));
                    }
                    Err(e) => {
                        let _ = tx.send(Msg::Fail(e));
                        break;
                    }
                }
            }
        }));
    }

    // Luồng nạp: đọc nguồn, cắt khúc tại khoảng lặng, đẩy vào hàng đợi (đầy thì chờ → ffmpeg cũng chờ).
    let cancel2 = cancel.clone();
    let tx = res_tx.clone();
    drop(res_tx);
    let feeder = std::thread::spawn(move || -> Source {
        let mut buf = vec![0u8; BPS];
        let mut cur: Vec<u8> = Vec::with_capacity((target + 1) * BPS);
        let mut idx = 0usize;
        let mut consumed: u64 = 0; // byte đã gửi đi (= mốc đầu khúc kế)
        let send = |pcm: Vec<u8>, idx: &mut usize, consumed: &mut u64| -> bool {
            let len = pcm.len() as u64;
            let ok = work_tx.send(Chunk { idx: *idx, offset: *consumed as f64 / BPS as f64, pcm }).is_ok();
            *idx += 1;
            *consumed += len;
            ok
        };
        let err = loop {
            if cancel2.load(Ordering::Relaxed) {
                break Some("__CANCELLED__".to_string());
            }
            let n = match &mut src {
                Source::Ffmpeg(c) => c.stdout.as_mut().unwrap().read(&mut buf),
                Source::Wav(f, left) => {
                    let want = (*left).min(buf.len() as u64) as usize;
                    let r = f.read(&mut buf[..want]);
                    if let Ok(k) = r {
                        *left -= k as u64;
                    }
                    r
                }
            };
            match n {
                Ok(0) => break None,
                Ok(n) => cur.extend_from_slice(&buf[..n]),
                Err(e) => break Some(e.to_string()),
            }
            if cur.len() >= target * BPS {
                let cut = quiet_cut(&cur, (target / 3).clamp(3, 10));
                let rest = cur.split_off(cut);
                let chunk = std::mem::replace(&mut cur, rest);
                if !send(chunk, &mut idx, &mut consumed) {
                    break None; // mọi tiến trình con đã dừng — lý do ở Msg::Fail
                }
            }
        };
        let len = cur.len() & !1;
        cur.truncate(len);
        if err.is_none() && !cur.is_empty() {
            send(cur, &mut idx, &mut consumed);
        }
        drop(work_tx);
        let _ = tx.send(Msg::FeedEnd(idx, err));
        src
    });

    // Gom kết quả: xếp lại theo thứ tự khúc, gửi lên UI theo thứ tự.
    let mut all: Vec<Word> = Vec::new();
    let mut pending: std::collections::BTreeMap<usize, Vec<Word>> = std::collections::BTreeMap::new();
    let mut next = 0usize;
    let mut total_chunks: Option<usize> = None;
    let mut feed_err: Option<String> = None;
    let mut fail: Option<String> = None;
    let mut done_secs = 0.0f64;
    let mut last = -1.0f64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if total_chunks.is_some_and(|t| next >= t) {
            break;
        }
        match res_rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(Msg::Done(i, words, secs)) => {
                done_secs += secs;
                pending.insert(i, words);
                while let Some(words) = pending.remove(&next) {
                    if !words.is_empty() {
                        let _ = on_event.send(SttEvent::Words { words: words.clone() });
                        all.extend(words);
                    }
                    next += 1;
                }
                if let Some(t) = total_secs {
                    let r = (done_secs / t).min(0.99);
                    if r - last >= 0.005 {
                        last = r;
                        let _ = on_event.send(SttEvent::Progress { ratio: r });
                    }
                }
            }
            Ok(Msg::Fail(e)) => {
                fail = Some(e);
                break;
            }
            Ok(Msg::FeedEnd(t, e)) => {
                total_chunks = Some(t);
                if e.is_some() {
                    feed_err = e;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                fail.get_or_insert_with(|| "Bộ nhận dạng dừng giữa chừng".into());
                break;
            }
        }
    }
    let cancelled = cancel.load(Ordering::Relaxed);
    let aborted = cancelled || fail.is_some() || feed_err.is_some();
    if aborted {
        cancel.store(true, Ordering::Relaxed); // luồng nạp dừng đọc
        kill_all(&children);
    }
    // Rút hàng đợi để luồng nạp không kẹt ở send (tiến trình con đã chết nên không ai nhận nữa).
    drop(work_rx);
    let src = feeder.join().map_err(|_| "Luồng nạp âm thanh lỗi".to_string())?;
    for t in threads {
        let _ = t.join();
    }
    for c in children.lock().unwrap().iter_mut() {
        let _ = c.wait();
    }
    if let Source::Ffmpeg(mut c) = src {
        if aborted {
            let _ = c.kill();
        }
        let status = c.wait().map_err(|e| e.to_string())?;
        if !aborted && !status.success() {
            let mut raw = Vec::new();
            if let Some(mut e) = c.stderr.take() {
                let _ = e.read_to_end(&mut raw);
            }
            let err = String::from_utf8_lossy(&raw);
            if err.contains("matches no streams") || err.contains("does not contain any stream") {
                return Err("__NO_AUDIO__".into());
            }
            return Err(err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("ffmpeg lỗi").to_string());
        }
    }
    if cancelled {
        return Err("__CANCELLED__".into());
    }
    if let Some(e) = fail.or(feed_err) {
        return Err(e);
    }
    let _ = on_event.send(SttEvent::Progress { ratio: 1.0 });
    Ok(all)
}

/// Chế độ tiến trình con `devstation.exe --stt-worker <lang>` (gọi đầu `main`, trước khi dựng Tauri): nạp Vosk +
/// mô hình MỘT lần, rồi lặp: đọc khung `[u32 LE độ dài][PCM 16 kHz mono s16le]` từ stdin, nhận dạng khúc đó (bộ nhận
/// dạng mới mỗi khúc, mốc thời gian tính từ đầu khúc), in "W <json>" từng đoạn + "C" khi xong khúc. Hết stdin / độ dài
/// 0 → thoát. Lỗi → "E <lỗi>". Trả mã thoát.
pub fn worker_main(lang: &str) -> i32 {
    let mut out = std::io::stdout().lock();
    let res = (|| -> Result<(), String> {
        let v = vosk()?;
        let model = model_for(&v, lang)?;
        let emit = |out: &mut std::io::StdoutLock, json: *const std::ffi::c_char| -> Result<(), String> {
            if json.is_null() {
                return Ok(());
            }
            let s = unsafe { std::ffi::CStr::from_ptr(json) }.to_string_lossy().replace(['\r', '\n'], " ");
            writeln!(out, "W {s}").and_then(|_| out.flush()).map_err(|e| e.to_string())
        };
        let mut stdin = std::io::stdin().lock();
        let mut pcm: Vec<u8> = Vec::new();
        loop {
            let mut len = [0u8; 4];
            if stdin.read_exact(&mut len).is_err() {
                break;
            }
            let len = u32::from_le_bytes(len) as usize & !1;
            if len == 0 {
                break;
            }
            pcm.resize(len, 0);
            stdin.read_exact(&mut pcm).map_err(|e| e.to_string())?;
            let rec = unsafe { (v.rec_new)(model as *mut _, 16_000.0) };
            if rec.is_null() {
                return Err("Không tạo được bộ nhận dạng".into());
            }
            unsafe { (v.rec_set_words)(rec, 1) };
            for part in pcm.chunks(BPS) {
                if unsafe { (v.rec_accept)(rec, part.as_ptr() as *const _, part.len() as i32) } == 1 {
                    emit(&mut out, unsafe { (v.rec_result)(rec) })?;
                }
            }
            emit(&mut out, unsafe { (v.rec_final)(rec) })?;
            unsafe { (v.rec_free)(rec) };
            writeln!(out, "C").and_then(|_| out.flush()).map_err(|e| e.to_string())?;
        }
        // Không gọi model_free: tiến trình thoát ngay sau đây, Windows thu hồi hết (nhanh hơn).
        Ok(())
    })();
    match res {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(out, "E {}", e.replace(['\r', '\n'], " "));
            let _ = out.flush();
            1
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrOut {
    texts: Vec<String>,
    /// `deepl` | `google`
    used: String,
    /// Có key DeepL mà phải chuyển sang Google: `quota` (hết hạn mức miễn phí) hoặc câu lỗi.
    fallback: Option<String>,
}

/// Dịch phụ đề: DeepL nếu có key (keyring "DevStation Translate", dùng chung Web Translate), hết hạn mức / lỗi thì tự
/// sang Google miễn phí. `html`: mỗi phần tử là một ĐOẠN nhiều câu bọc `<a i=k>` — dịch cả đoạn (đủ ngữ
/// cảnh) mà vẫn giữ thẻ để UI tách lại từng câu.
#[tauri::command]
pub async fn stt_translate(texts: Vec<String>, from: String, to: String, html: Option<bool>) -> Result<TrOut, String> {
    if texts.is_empty() {
        return Ok(TrOut { texts: Vec::new(), used: "google".into(), fallback: None });
    }
    let r = crate::webtr::translate_auto(texts, &from, &to, html.unwrap_or(false), None).await?;
    Ok(TrOut { texts: r.texts, used: r.used.into(), fallback: r.fallback })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_from_json() {
        let j = r#"{"result":[{"conf":1.0,"end":1.02,"start":0.51,"word":"hello"},{"conf":0.9,"end":1.5,"start":1.1,"word":"[unk]"},{"conf":0.8,"end":2.0,"start":1.6,"word":"world"}],"text":"hello world"}"#;
        let w = parse_words(j);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0], Word { w: "hello".into(), s: 0.51, e: 1.02 });
        assert_eq!(w[1].w, "world");
        assert!(parse_words(r#"{"text":""}"#).is_empty());
        assert!(parse_words("not json").is_empty());
    }

    #[test]
    fn packs() {
        assert!(pack("en").is_some() && pack("ja").is_some() && pack("ja-fast").is_some() && pack("en-fast").is_some() && pack("xx").is_none());
        assert!(c_path(Path::new("C:\\a\\b")).is_ok());
    }
}

#[cfg(test)]
mod par_probe {
    use super::*;

    /// `DS_TEST_STT=<video/âm thanh> DS_STT_EXE=<target/debug/devstation.exe> [DS_TEST_STT_LANG=ja] [DS_STT_WORKERS=n]
    /// cargo test stt::par_probe -- --nocapture` — thời gian nhận dạng chia khúc song song + chữ ra.
    #[test]
    fn parallel() {
        let Ok(input) = std::env::var("DS_TEST_STT") else { return };
        let lang = std::env::var("DS_TEST_STT_LANG").unwrap_or_else(|_| "en".into());
        let t0 = std::time::Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let ch: Channel<SttEvent> = Channel::new(|_| Ok(()));
        let words = transcribe_in_worker(&input, &lang, None, None, &cancel, &ch).unwrap();
        let text: Vec<&str> = words.iter().map(|w| w.w.as_str()).collect();
        let sorted = words.windows(2).all(|p| p[0].s <= p[1].s + 0.01);
        println!("{:.1}s, {} từ, đúng thứ tự: {sorted}", t0.elapsed().as_secs_f64(), words.len());
        println!("{}", text.join(" "));
    }
}

#[cfg(test)]
mod mem_probe {
    use super::*;

    fn private_mb() -> u64 {
        let pid = std::process::id();
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("[int]((Get-Process -Id {pid}).PrivateMemorySize64/1MB)")])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0)
    }

    /// `DS_TEST_VOSK=<wav 16k mono> cargo test stt::mem_probe -- --nocapture` — RAM của Vosk qua từng bước.
    #[test]
    fn vosk_memory() {
        let Ok(wav) = std::env::var("DS_TEST_VOSK") else { return };
        let lang = std::env::var("DS_TEST_VOSK_LANG").unwrap_or_else(|_| "en".into());
        println!("đầu: {} MB", private_mb());
        let v = vosk().unwrap();
        println!("nạp dll: {} MB", private_mb());
        for round in 1..=3 {
            let model = model_for(&v, &lang).unwrap();
            println!("[{round}] nạp mô hình: {} MB", private_mb());
            let rec = unsafe { (v.rec_new)(model as *mut _, 16_000.0) };
            unsafe { (v.rec_set_words)(rec, 1) };
            let data = std::fs::read(&wav).unwrap();
            for c in data[44..].chunks(32_000) {
                unsafe { (v.rec_accept)(rec, c.as_ptr() as *const _, (c.len() & !1) as i32) };
            }
            let s = unsafe { std::ffi::CStr::from_ptr((v.rec_final)(rec)) }.to_string_lossy().into_owned();
            println!("[{round}] nhận dạng xong: {} MB  ({} ký tự)", private_mb(), s.len());
            unsafe { (v.rec_free)(rec) };
            println!("[{round}] free recognizer: {} MB", private_mb());
            free_model();
            println!("[{round}] free model: {} MB", private_mb());
        }
    }
}

#[cfg(test)]
mod model_ram_probe {
    use super::*;
    /// `DS_TEST_MODEL_DIR=<thư mục mô hình>` — RAM + thời gian nạp một mô hình bất kỳ.
    #[test]
    fn load() {
        let Ok(dir) = std::env::var("DS_TEST_MODEL_DIR") else { return };
        let v = vosk().unwrap();
        let pid = std::process::id();
        let mb = || {
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("[int]((Get-Process -Id {pid}).PrivateMemorySize64/1MB)")]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        println!("trước: {} MB", mb());
        let t0 = std::time::Instant::now();
        let p = c_path(Path::new(&dir)).unwrap();
        let m = unsafe { (v.model_new)(p.as_ptr()) };
        assert!(!m.is_null());
        println!("nạp {:.1}s: {} MB", t0.elapsed().as_secs_f64(), mb());
        let rec = unsafe { (v.rec_new)(m, 16_000.0) };
        println!("recognizer: {} MB", mb());
        if let Ok(wav) = std::env::var("DS_TEST_MODEL_WAV") {
            let t1 = std::time::Instant::now();
            unsafe { (v.rec_set_words)(rec, 1) };
            let data = std::fs::read(&wav).unwrap();
            for c in data[44..].chunks(32_000) { unsafe { (v.rec_accept)(rec, c.as_ptr() as *const _, (c.len() & !1) as i32) }; }
            let s = unsafe { std::ffi::CStr::from_ptr((v.rec_final)(rec)) }.to_string_lossy().into_owned();
            println!("nhận dạng {:.1}s: {} MB, {} ký tự", t1.elapsed().as_secs_f64(), mb(), s.len());
        }
    }
}
