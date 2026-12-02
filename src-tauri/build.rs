// Bảng quyền dùng chung với perms.rs (lệnh nào thuộc app nào).
include!("src/perms_table.rs");

fn main() {
    // App manifest: khai báo MỌI lệnh của app → Tauri sinh quyền `allow-<lệnh>` và CHẶN lệnh mà cửa sổ không được
    // cấp (perms.rs cấp theo cửa sổ lúc chạy). Không có manifest thì mọi cửa sổ local gọi được mọi lệnh.
    // Trang web ngoài (webtr-*, sniff-*) vẫn không gọi được lệnh app: quyền app chỉ cấp cho nguồn local.
    let mut cmds: Vec<&'static str> = APP_COMMANDS.iter().flat_map(|(_, c)| c.iter().copied()).collect();
    cmds.sort();
    cmds.dedup();
    let cmds: &'static [&'static str] = Box::leak(cmds.into_boxed_slice());
    println!("cargo:rerun-if-changed=src/perms_table.rs");
    // Plugin nội bộ `webtr` (Web Translate): sinh permission `webtr:allow-translate` để cấp RIÊNG lệnh này cho
    // trang web ngoài trong cửa sổ `webtr-*` (capabilities/webtr.json).
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(cmds))
            .plugin("webtr", tauri_build::InlinedPlugin::new().commands(&["translate"])),
    )
    .expect("tauri build");
}
