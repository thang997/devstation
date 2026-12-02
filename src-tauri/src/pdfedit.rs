//! Sửa PDF bằng **MuPDF** chạy như chương trình riêng (`mutool.exe`, gói `mupdf` tải lần đầu qua hệ thống gói của
//! `stt.rs`). Hiện có: **xoá thật nội dung** (redaction) — gỡ chữ khỏi nội dung trang theo từng ký tự (chữ còn lại giữ
//! nguyên vị trí), xoá hẳn ảnh / điểm ảnh trong vùng, xoá hình vẽ nằm gọn trong vùng; KHÔNG vẽ ô đen / khung trắng đè.
//! Lưu kiểu ghi lại toàn bộ file (bản cũ không còn bên trong) rồi mở lại để tự kiểm còn sót gì trong vùng (`pdf_redact.js`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Manager;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SCRIPT: &str = include_str!("pdf_redact.js");

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    /// Nền tảng có gói MuPDF tải sẵn (hiện Windows x64).
    supported: bool,
    installed: bool,
    /// Dung lượng tải (byte).
    size: u64,
}

#[tauri::command]
pub fn pdf_tool_status() -> ToolStatus {
    match crate::stt::mupdf_status() {
        Some((installed, size)) => ToolStatus { supported: true, installed, size },
        None => ToolStatus { supported: false, installed: false, size: 0 },
    }
}

#[derive(Deserialize, Serialize, Clone)]
pub struct Mark {
    /// Trang (0-based).
    page: u32,
    /// [x0, y0, x1, y1] toạ độ PDF user space (gốc dưới-trái, như pdf.js `convertToPdfPoint`).
    rect: [f64; 4],
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Count {
    chars: u32,
    text: String,
    images: u32,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct PageResult {
    page: u32,
    before: Count,
    after: Count,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct RedactResult {
    pages: Vec<PageResult>,
}

/// Ghi byte (PDF kéo-thả, không có đường dẫn) ra file tạm để mutool đọc được. Trả đường dẫn.
#[tauri::command]
pub async fn pdf_temp_bytes(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else { return Err("cần byte thô".into()) };
    let data = data.clone();
    let p = temp_dir()?.join(format!("{}.pdf", stamp()));
    std::fs::write(&p, data).map_err(|e| e.to_string())?;
    Ok(p.to_string_lossy().into_owned())
}

fn temp_dir() -> Result<PathBuf, String> {
    let d = std::env::temp_dir().join("devstation-pdf");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

fn stamp() -> String {
    format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0))
}

/// Xoá thật các vùng `marks` của `input` → ghi `output`. `image_method`: remove | pixels | none. `line_art`: xoá cả
/// hình vẽ (đường kẻ, chữ đã chuyển thành hình) nằm gọn trong vùng. Huỷ bằng `stt_cancel(id)`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn pdf_redact(
    window: tauri::Window,
    id: String,
    input: String,
    output: String,
    marks: Vec<Mark>,
    image_method: String,
    line_art: bool,
) -> Result<RedactResult, String> {
    if marks.is_empty() {
        return Err("Chưa chọn vùng nào".into());
    }
    if !matches!(image_method.as_str(), "remove" | "pixels" | "none") {
        return Err("image_method không hợp lệ".into());
    }
    let exe = crate::stt::mutool_path().ok_or("__NEED_MUPDF__")?;
    let cancel = crate::stt::job_start(&id);
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Stt, &id);
    let res = tauri::async_runtime::spawn_blocking(move || run(&exe, &input, &output, &marks, &image_method, line_art, &cancel))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    crate::stt::job_end(&id);
    res
}

fn run(exe: &Path, input: &str, output: &str, marks: &[Mark], image_method: &str, line_art: bool, cancel: &AtomicBool) -> Result<RedactResult, String> {
    let dir = temp_dir()?.join(format!("redact-{}", stamp()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let r = (|| {
        let out = PathBuf::from(output);
        // Ghi ra file tạm CẠNH đích rồi mới đổi tên: đích trùng file nguồn vẫn an toàn (MuPDF đọc nguồn trong lúc ghi),
        // lỗi giữa chừng không để lại file hỏng.
        let tmp_out = out.with_extension(format!("ds-{}.pdf", stamp()));
        let script = dir.join("pdf_redact.js");
        let job = dir.join("job.json");
        std::fs::write(&script, SCRIPT).map_err(|e| e.to_string())?;
        let body = serde_json::json!({
            "input": input, "output": tmp_out.to_string_lossy(), "imageMethod": image_method, "lineArt": line_art, "marks": marks,
        });
        std::fs::write(&job, body.to_string()).map_err(|e| e.to_string())?;
        #[allow(unused_mut)]
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("run").arg(&script).arg(&job).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| format!("Không chạy được mutool: {e}"))?;
        crate::procjob::adopt(Some(child.id()));
        let mut so = child.stdout.take();
        let mut se = child.stderr.take();
        let th = std::thread::spawn(move || {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            if let Some(s) = so.as_mut() {
                let _ = std::io::Read::read_to_end(s, &mut a);
            }
            if let Some(s) = se.as_mut() {
                let _ = std::io::Read::read_to_end(s, &mut b);
            }
            (String::from_utf8_lossy(&a).into_owned(), String::from_utf8_lossy(&b).into_owned())
        });
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&tmp_out);
                return Err("__CANCELLED__".to_string());
            }
            if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
                break st;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        };
        let (stdout, stderr) = th.join().unwrap_or_default();
        let result = stdout.lines().rev().find_map(|l| l.strip_prefix("RESULT:")).and_then(|j| serde_json::from_str::<RedactResult>(j).ok());
        match result {
            Some(r) if status.success() && tmp_out.is_file() => {
                if out.exists() {
                    let _ = std::fs::remove_file(&out);
                }
                std::fs::rename(&tmp_out, &out).map_err(|e| format!("Không ghi được {}: {e}", out.display()))?;
                Ok(r)
            }
            _ => {
                let _ = std::fs::remove_file(&tmp_out);
                let msg = stderr.lines().chain(stdout.lines()).map(str::trim).filter(|l| !l.is_empty()).take(3).collect::<Vec<_>>().join(" · ");
                Err(if msg.is_empty() { "mutool lỗi".into() } else { msg })
            }
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `DS_TEST_MUTOOL=<mutool.exe> DS_TEST_REDACT_PDF=<pdf>` — xoá một vùng trang 1 rồi kiểm kết quả.
    #[test]
    fn real_redact() {
        let (Ok(exe), Ok(pdf)) = (std::env::var("DS_TEST_MUTOOL"), std::env::var("DS_TEST_REDACT_PDF")) else { return };
        let out = std::env::temp_dir().join("ds-redact-test-out.pdf");
        let marks = vec![Mark { page: 0, rect: [140.0, 755.0, 240.0, 785.0] }, Mark { page: 0, rect: [60.0, 440.0, 290.0, 610.0] }];
        let r = run(Path::new(&exe), &pdf, &out.to_string_lossy(), &marks, "remove", true, &AtomicBool::new(false)).unwrap();
        println!("{r:?}");
        let p = &r.pages[0];
        assert!(p.before.chars > 0 && p.after.chars == 0, "còn chữ trong vùng: {:?}", p.after);
        assert!(p.before.images > 0 && p.after.images == 0);
        assert!(out.is_file());
    }
}
