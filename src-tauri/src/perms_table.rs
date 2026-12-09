// Bảng quyền: lệnh Tauri nào thuộc app nào. MỘT nguồn cho cả `build.rs` (`include!` — khai báo app manifest để Tauri
// bắt buộc kiểm quyền từng lệnh) và `perms.rs` (cấp quyền theo cửa sổ lúc chạy).
// Thêm lệnh mới: thêm vào generate_handler! (main.rs) VÀ vào đúng app ở đây — test `perms::tests::table_matches_handler`
// báo lỗi nếu lệch. Lệnh dùng ở nhiều app thì ghi ở từng app (trùng không sao).
// "shell" = cấp cho MỌI cửa sổ của app (mã ở src/shell, src/store, main.tsx) — giữ tối thiểu, KHÔNG để lệnh đọc/ghi
// file tuỳ ý hay lệnh mạng ở đây.

#[allow(dead_code)]
pub const APP_COMMANDS: &[(&str, &[&str])] = &[
    (
        "shell",
        &["app_info", "app_claim", "config_export", "config_import", "pdf_has_pending", "editor_has_pending", "update_status", "update_check", "update_install"],
    ),
    (
        "git",
        &[
            "git_status", "git_set_trace", "git_root", "git_find_repos", "git_diff", "git_file_diff", "git_log", "git_show", "git_undo_commit",
            "git_commit_message", "git_reword_head", "git_revert", "git_reset_to", "git_checkout_commit", "git_branch_at", "git_open_commit_remote",
            "git_repo_info", "git_remote_set_url", "git_remote_add", "git_remote_remove", "git_open_web", "git_head_pushed", "git_branches",
            "git_merge", "git_rename_branch", "git_delete_branch", "git_stage", "git_unstage", "git_discard", "git_discard_all",
            "git_resolve_side", "git_merge_abort", "git_commit", "git_switch", "git_switch_bring", "git_stash", "git_remote", "git_ignore",
            "git_clone", "git_identity", "git_set_identity", "git_enable_manager", "git_store_credential", "git_account", "git_sign_out",
            "git_reveal",
        ],
    ),
    ("http", &["http_send", "http_cancel", "http_read_file", "http_read_dir"]),
    (
        "ssh",
        &[
            "ssh_connect", "ssh_send", "ssh_resize", "ssh_disconnect", "ssh_forget_password", "ssh_has_password", "ssh_tunnel_open",
            "ssh_tunnel_close", "ssh_tunnel_running", "ssh_stat_start", "ssh_stat_stop", "ssh_docker_ps", "ssh_docker_rm",
            "ssh_shell_history", "ssh_sudo_fs", "ssh_fs_rmrf", "docker_fs_list", "docker_fs_home", "docker_fs_cd", "docker_fs_read", "docker_fs_get",
            "docker_fs_mkdir", "docker_fs_rm", "docker_fs_rmdir", "docker_fs_rename", "docker_fs_touch", "docker_fs_write", "sftp_open",
            "sftp_close", "sftp_home", "sftp_cd", "sftp_list", "sftp_read", "sftp_get", "sftp_put", "sftp_mkdir", "sftp_touch",
            "sftp_write", "sftp_rm", "sftp_rmdir", "sftp_rename",
        ],
    ),
    (
        "redis",
        &[
            "redis_connect", "redis_disconnect", "redis_scan", "redis_key", "redis_set_string", "redis_del", "redis_dbsize", "redis_select",
            "redis_databases", "redis_info", "redis_save_password", "redis_get_password", "redis_forget_password", "ssh_tunnel_open",
            "ssh_tunnel_close",
        ],
    ),
    (
        "db",
        &[
            "db_connect", "db_connect_cancel", "db_disconnect", "db_query", "db_cancel", "db_tables", "db_databases", "db_columns", "db_table_columns", "db_struct",
            "db_save_password", "db_get_password", "db_forget_password", "ssh_tunnel_open", "ssh_tunnel_close", "write_text_file",
        ],
    ),
    (
        "registry",
        &[
            "registry_login", "registry_projects", "registry_repos", "registry_artifacts", "registry_pull", "registry_cancel", "registry_zip",
            "registry_temp_dir", "registry_move", "registry_discard", "registry_save_password", "registry_get_password",
            "registry_forget_password",
        ],
    ),
    ("tools", &["write_text_file"]),
    (
        "translate",
        &["webtr_open", "webtr_test", "webtr_has_key", "webtr_save_key", "webtr_forget_key", "webtr_cache_size", "webtr_clear_cache"],
    ),
    (
        "vtrans",
        &[
            "stt_status", "stt_cancel", "stt_download", "stt_remove", "stt_transcribe", "stt_translate", "stt_whisper_local",
            "stt_whisper_cloud", "media_ffmpeg", "media_probe", "media_extract", "media_cancel", "media_temp_path", "media_write",
            "media_read", "media_read_text", "media_remove", "media_move", "media_subtitle", "media_ytdlp", "media_browsers",
            "media_url_info", "media_download", "media_download_stream", "media_reveal", "media_open", "sniff_open", "sniff_close",
            "lyrics_find", "ocr_subs", "ocr_langs", "media_tool_packs", "media_ytdlp_update", "ai_translate", "ai_key_has", "webtr_deepl_usage", "webtr_forget_key",
            "write_text_file",
        ],
    ),
    (
        "settings",
        &["ai_key_save", "ai_key_has", "ai_key_forget", "ai_key_test", "webtr_save_key", "webtr_forget_key", "webtr_deepl_usage", "pdf_open_url"],
    ),
    (
        "pdf",
        &[
            "pdf_read", "pdf_verify", "pdf_verify_path", "pdf_take_pending", "pdf_trust_list", "pdf_trust_add", "pdf_trust_remove",
            "pdf_default_status", "pdf_register_default", "pdf_unregister_default", "pdf_open_url", "pdf_open_settings", "git_reveal",
            "write_text_file", "pdf_tool_status", "pdf_redact", "pdf_temp_bytes", "stt_download", "stt_cancel",
        ],
    ),
    (
        "editor",
        &[
            "editor_read", "editor_write", "editor_draft_put", "editor_draft_get", "editor_draft_del", "editor_draft_gc",
            "editor_take_pending", "editor_default_status", "editor_register_default", "editor_unregister_default",
            "editor_open_in_browser", "pdf_open_settings",
        ],
    ),
];
