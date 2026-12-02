//! Phân quyền lệnh theo cửa sổ (bảng ở `perms_table.rs`).
//!
//! Vì sao: một app chứa nhiều thứ không tin cậy (PDF, HTML, phản hồi HTTP, file mở trong Editor) mà cùng tiến trình có
//! quyền vào SSH / DB / keyring. Trước đây MỌI cửa sổ gọi được cả ~200 lệnh → một lỗi chèn script ở bất kỳ app nào là
//! chạm được server PROD. Giờ (`build.rs` khai báo app manifest → Tauri bắt buộc kiểm quyền từng lệnh):
//! - Mọi cửa sổ (nguồn local — trang web ngoài trong `webtr-*` / `sniff-*` KHÔNG được): chỉ lệnh nhóm `shell`.
//! - Cửa sổ `app-<id>`: thêm lệnh của app đó.
//! - Cửa sổ `main` (màn hình chính, chọn app thì CHÍNH nó thành app): xin quyền app bằng `app_claim` — MỘT lần mỗi lần
//!   chạy app. Đã có app rồi thì từ chối → UI mở app mới ở cửa sổ riêng. Script độc trong một app không tự xin thêm
//!   được quyền app khác (Tauri không thu hồi được quyền đã cấp, nên quy tắc "chỉ một lần" là chốt chặn).

use crate::perms_table::APP_COMMANDS;
use std::sync::Mutex;
use tauri::ipc::CapabilityBuilder;
use tauri::Manager;

fn perms_of(group: &str) -> Vec<String> {
    APP_COMMANDS
        .iter()
        .filter(|(g, _)| *g == group)
        .flat_map(|(_, cmds)| cmds.iter())
        .map(|c| format!("allow-{}", c.replace('_', "-")))
        .collect()
}

fn is_app(id: &str) -> bool {
    id != "shell" && APP_COMMANDS.iter().any(|(g, _)| *g == id)
}

fn grant(app: &tauri::AppHandle, cap_id: String, windows: Vec<String>, group: &str) -> tauri::Result<()> {
    let mut b = CapabilityBuilder::new(cap_id).local(true).windows(windows);
    for p in perms_of(group) {
        b = b.permission(p);
    }
    app.add_capability(b)
}

/// Lúc khởi động (setup): quyền chung cho mọi cửa sổ + quyền từng app cho cửa sổ `app-<id>` của nó.
pub fn init(app: &tauri::AppHandle) -> tauri::Result<()> {
    grant(app, "ds-shell".into(), vec!["*".into()], "shell")?;
    for (g, _) in APP_COMMANDS {
        if *g != "shell" {
            grant(app, format!("ds-app-{g}"), vec![format!("app-{g}")], g)?;
        }
    }
    app.manage(MainClaim(Mutex::new(None)));
    Ok(())
}

/// App mà cửa sổ `main` đã được cấp quyền (None = chưa).
pub struct MainClaim(Mutex<Option<String>>);

/// Cửa sổ xin chạy app `app`. `true` = được (cửa sổ `app-<app>` đã có sẵn quyền; `main` chưa có app nào → cấp ngay).
#[tauri::command]
pub fn app_claim(window: tauri::Window, app: String, state: tauri::State<'_, MainClaim>) -> Result<bool, String> {
    if !is_app(&app) {
        return Err(format!("app không hợp lệ: {app}"));
    }
    let label = window.label();
    if label == format!("app-{app}") {
        return Ok(true);
    }
    if label != "main" {
        return Ok(false);
    }
    let mut cur = state.0.lock().unwrap();
    match cur.as_deref() {
        Some(a) => Ok(a == app),
        None => {
            grant(window.app_handle(), format!("ds-main-{app}"), vec!["main".into()], &app).map_err(|e| e.to_string())?;
            *cur = Some(app);
            Ok(true)
        }
    }
}

// ───────────────────────── xuất / nhập cấu hình ─────────────────────────
// Trước đây UI chọn đường dẫn rồi gọi `write_text_file` / `http_read_file` (đọc/ghi file BẤT KỲ) — nằm trong quyền
// chung của mọi cửa sổ. Giờ Rust tự mở hộp thoại: script chỉ ghi được nội dung cấu hình vào file NGƯỜI DÙNG chọn.

/// Hỏi chỗ lưu rồi ghi `content` (JSON cấu hình). Trả đường dẫn, hoặc None nếu huỷ.
#[tauri::command]
pub async fn config_export(app: tauri::AppHandle, content: String, file_name: String, title: String) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let name: String = file_name.chars().filter(|c| c.is_alphanumeric() || "-_.".contains(*c)).collect();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_title(title).set_file_name(if name.is_empty() { "devstation-config.json".into() } else { name }).add_filter("JSON", &["json"]).blocking_save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(p) = picked.and_then(|p| p.into_path().ok()) else { return Ok(None) };
    std::fs::write(&p, content).map_err(|e| format!("Không ghi được {}: {e}", p.display()))?;
    Ok(Some(p.to_string_lossy().into_owned()))
}

/// Hỏi file rồi trả nội dung (≤ 50 MB). None nếu huỷ.
#[tauri::command]
pub async fn config_import(app: tauri::AppHandle, title: String) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_title(title).add_filter("JSON", &["json"]).blocking_pick_file())
        .await
        .map_err(|e| e.to_string())?;
    let Some(p) = picked.and_then(|p| p.into_path().ok()) else { return Ok(None) };
    if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) > 50 << 20 {
        return Err("File quá lớn".into());
    }
    std::fs::read_to_string(&p).map(Some).map_err(|e| format!("Không đọc được {}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mọi lệnh trong generate_handler! (main.rs) phải có trong bảng quyền và ngược lại — lệch là lệnh bị chặn
    /// (thiếu trong bảng) hoặc build.rs khai báo lệnh không tồn tại.
    #[test]
    fn table_matches_handler() {
        let main = include_str!("main.rs");
        let start = main.find("generate_handler![").unwrap();
        let body = &main[start + 18..start + main[start..].find("])").unwrap()];
        let mut handler: Vec<&str> = body
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.starts_with("//"))
            .map(|s| s.rsplit("::").next().unwrap().trim())
            .collect();
        handler.sort();
        handler.dedup();
        let mut table: Vec<&str> = APP_COMMANDS.iter().flat_map(|(_, c)| c.iter().copied()).collect();
        table.sort();
        table.dedup();
        let missing: Vec<_> = handler.iter().filter(|c| !table.contains(c)).collect();
        let extra: Vec<_> = table.iter().filter(|c| !handler.contains(c)).collect();
        assert!(missing.is_empty(), "lệnh chưa có trong perms_table.rs: {missing:?}");
        assert!(extra.is_empty(), "perms_table.rs có lệnh không đăng ký: {extra:?}");
    }

    #[test]
    fn perm_names() {
        assert!(perms_of("git").contains(&"allow-git-status".to_string()));
        assert!(perms_of("shell").contains(&"allow-app-claim".to_string()));
        assert!(!perms_of("shell").iter().any(|p| p.contains("write-text-file") || p.contains("read-file")));
        assert!(is_app("pdf") && !is_app("shell") && !is_app("x"));
    }
}
