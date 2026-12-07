//! App SSH: chạy `ssh.exe` của hệ thống trong một ConPTY (terminal thật) và tạo tunnel bằng
//! `ssh -N -L/-R/-D`. Giống triết lý app Git (gọi thẳng git.exe): dùng lại key, known_hosts,
//! ssh-agent và file config của máy — không tự cài đặt một SSH stack riêng.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, State};

#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static SEQ: AtomicU64 = AtomicU64::new(1);
fn next_id() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Id phiên dùng chung (terminal + sftp) để không trùng nhau.
pub(crate) fn next_session_id(prefix: &str) -> String {
    format!("{prefix}{}", next_id())
}

pub(crate) type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

/// Một phiên terminal: master PTY (đổi kích thước), writer (gõ phím), child (ssh.exe),
/// và máy trạng thái mật khẩu (tự điền mật khẩu đã lưu / học mật khẩu khi đăng nhập đúng — kiểu MobaXterm).
struct Term {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: SharedWriter,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    pw: Arc<Mutex<PwState>>,
    /// Theo dõi dòng lệnh đang gõ để phát hiện `cd` (panel SFTP đi theo) và ghi lịch sử lệnh.
    cmdline: Arc<Mutex<CmdLine>>,
    /// Lịch sử lệnh lấy từ chính shell (shellhook.rs) + lệnh đoán đang chờ xác nhận.
    hist: Arc<Mutex<HistState>>,
    /// Dòng đang hiện trên màn hình (output đã lọc ANSI, từ đầu dòng) — lúc Enter là "dấu nhắc + lệnh" đã echo,
    /// dùng khi dòng gõ không đáng tin (Tab completion / mũi tên gọi lại lịch sử).
    screen: Arc<Mutex<String>>,
}

/// Dò dòng lệnh người dùng gõ để bắt `cd <path>`. `bad` = dòng không đáng tin
/// (có escape/arrow/history/tab-completion) → bỏ qua để không nhảy nhầm thư mục.
#[derive(Default)]
struct CmdLine {
    buf: Vec<u8>,
    bad: bool,
}

/// Trạng thái lịch sử lệnh của một phiên (xem shellhook.rs).
/// - `Wait`: chưa gắn hook (chờ dấu nhắc đầu tiên sau đăng nhập). `Injected`: đã gửi dòng khởi tạo, chờ `DSREADY`.
/// - `Active`: shell gửi mục history thật → lệnh đoán theo phím chỉ là dự phòng cho shell con không có hook
///   (`sudo -i`, `su -`, REPL mysql…): giữ ở `pending`, có dấu nhắc của shell có hook mà không có mục mới
///   (= shell cố ý không ghi) thì bỏ; tới lần Enter kế tiếp mà chưa có thì ghi (đang ở shell con).
/// - `Off`: không gắn được (zsh, sh, container, hết giờ chờ) → đoán theo phím như trước.
#[derive(Default)]
struct HistState {
    phase: HookPhase,
    injected_at: Option<std::time::Instant>,
    /// Lệnh đoán lúc Enter, chưa được shell xác nhận: (lệnh, ms epoch).
    pending: Option<(String, i64)>,
    /// Lệnh đã ghi bằng đoán kể từ mục history cuối — để mục thật đến sau (vd. `sudo -i` khi thoát shell con) không ghi trùng.
    guessed: Vec<String>,
}

#[derive(Default, PartialEq, Clone, Copy)]
enum HookPhase {
    #[default]
    Wait,
    Injected,
    Active,
    Off,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Phát một mục lịch sử lệnh lên UI. `exact` = do shell báo (đúng như `history`), không phải đoán theo phím.
fn emit_cmd(app: &AppHandle, id: &str, cmd: &str, ts: i64, code: Option<i32>, exact: bool) {
    if cmd.is_empty() || cmd.len() > 4000 {
        return;
    }
    let _ = app.emit("ssh-cmd", serde_json::json!({ "id": id, "cmd": cmd, "ts": ts, "code": code, "exact": exact }));
}

const KEYRING_SERVICE: &str = "DevStation SSH";

/// Máy trạng thái tự điền/học mật khẩu SSH cho một phiên.
/// Cửa sổ "auth" mở từ lúc kết nối tới khi đăng nhập xong (`authed`); ngoài cửa sổ này thì kệ (vd. sudo).
#[derive(Default)]
pub(crate) struct PwState {
    /// Khoá keyring: user@host:port.
    key: String,
    /// Mật khẩu đã lưu (nếu có) để tự điền.
    saved: Option<String>,
    /// Đã tự điền mật khẩu cho lần hỏi hiện tại chưa (tránh điền lặp).
    injected: bool,
    /// Lần điền gần nhất là mật khẩu ĐÃ LƯU (để xoá khỏi keyring nếu sai).
    injected_saved: bool,
    /// Đang ghi lại mật khẩu người dùng tự gõ.
    capturing: bool,
    /// Vừa gửi mật khẩu, đang chờ xem server chấp nhận hay không.
    awaiting_result: bool,
    /// Đã qua bước xác thực → ngừng mọi xử lý mật khẩu.
    authed: bool,
    /// Bộ đệm mật khẩu đang gõ (bytes, giải mã UTF-8 lúc chốt).
    buffer: Vec<u8>,
    /// Mật khẩu vừa nhập/điền, chờ xác nhận đúng rồi mới lưu.
    candidate: Option<String>,
    /// Các bộ thông tin đăng nhập theo thứ tự xác thực: [jump host…, máy đích]. `key`/`saved` ở trên là
    /// của bộ đang xử lý (`active`). Có jump host thì OpenSSH hỏi mật khẩu jump trước rồi mới tới đích.
    creds: Vec<Cred>,
    active: usize,
    /// Đã qua một bước (vd. jump host) nhưng chưa tới bước cuối: đếm số đoạn output không phải dấu nhắc —
    /// đủ nhiều nghĩa là bước sau đăng nhập bằng key (không hỏi mật khẩu) → coi như xong.
    quiet_after_stage: u8,
}

/// Một bộ thông tin đăng nhập (khoá keyring `user@host:port` + mật khẩu đã lưu).
#[derive(Default, Clone)]
struct Cred {
    user: String,
    host: String,
    key: String,
    saved: Option<String>,
}

impl Cred {
    fn from_key(key: String, saved: Option<String>) -> Self {
        let (user, rest) = key.split_once('@').unwrap_or(("", key.as_str()));
        let host = rest.rsplit_once(':').map(|(h, _)| h).unwrap_or(rest);
        Cred { user: user.to_lowercase(), host: host.to_lowercase(), key: key.clone(), saved }
    }
}

/// "ubuntu@10.0.0.1's password:" → ("ubuntu", "10.0.0.1"). Dấu nhắc không có user@host → None.
fn prompt_user_host(low: &str) -> Option<(String, String)> {
    let i = low.find("'s password")?;
    let who = low[..i].split_whitespace().last()?;
    let (u, h) = who.rsplit_once('@')?;
    Some((u.to_string(), h.trim_matches(|c| c == '[' || c == ']').to_string()))
}

impl PwState {
    /// Tạo state cho một phiên với mật khẩu đã lưu (nếu có) để tự điền.
    pub(crate) fn new(key: String, saved: Option<String>) -> Self {
        PwState { creds: vec![Cred::from_key(key.clone(), saved.clone())], saved, key, ..Default::default() }
    }
    /// Thêm jump host (xác thực TRƯỚC máy đích): mật khẩu jump được tự điền/học riêng theo khoá của nó.
    pub(crate) fn with_jump(mut self, key: String, saved: Option<String>) -> Self {
        self.creds.insert(0, Cred::from_key(key, saved));
        self.active = 0;
        self.key = self.creds[0].key.clone();
        self.saved = self.creds[0].saved.clone();
        self
    }
    /// Đang ở dấu nhắc mật khẩu nhưng KHÔNG có mật khẩu lưu để tự điền
    /// (panel SFTP không có nơi gõ → coi là bế tắc, báo lỗi rõ).
    pub(crate) fn stuck_without_password(&self) -> bool {
        self.capturing && self.saved.is_none()
    }
    fn set_saved(&mut self, v: Option<String>) {
        self.saved = v.clone();
        if let Some(c) = self.creds.get_mut(self.active) {
            c.saved = v;
        }
    }
    fn switch_to(&mut self, i: usize) {
        if i == self.active || i >= self.creds.len() {
            return;
        }
        self.active = i;
        self.key = self.creds[i].key.clone();
        self.saved = self.creds[i].saved.clone();
    }
    /// Dấu nhắc mật khẩu thuộc bộ thông tin nào (theo user@host); None = không nhận ra (giữ bộ hiện tại).
    fn cred_for_prompt(&self, low: &str) -> Option<usize> {
        let (u, h) = prompt_user_host(low)?;
        self.creds.iter().position(|c| c.user == u && c.host == h)
    }
}

fn keyring_entry(key: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, key).ok()
}
pub(crate) fn keyring_get(key: &str) -> Option<String> {
    keyring_entry(key).and_then(|e| e.get_password().ok())
}
fn keyring_set(key: &str, pw: &str) {
    if let Some(e) = keyring_entry(key) {
        let _ = e.set_password(pw);
    }
}
fn keyring_delete(key: &str) {
    if let Some(e) = keyring_entry(key) {
        let _ = e.delete_credential();
    }
}

/// Đường dẫn private key dùng được với `ssh -i`. Lỗi → thông báo rõ để hiện lên terminal.
///
/// Xử lý hai thứ OpenSSH trên Windows hay vướng mà MobaXterm thì không:
/// 1. Quyền NTFS "quá mở" (user/nhóm khác đọc được) → "bad permissions ... key will be ignored".
/// 2. Key định dạng PuTTY (.ppk) → "invalid format" (ssh.exe chỉ đọc key OpenSSH).
/// Ta chép/convert key sang thư mục riêng của app rồi siết quyền chỉ cho user hiện tại
/// (không đụng file gốc, nhất là khi gốc nằm trên OneDrive), và dùng bản sao đó.
pub(crate) fn prepared_key(key_path: &str) -> Result<String, String> {
    // Cache theo (đường dẫn, mtime, kích thước) của file gốc: mở một phiên SSH gọi hàm này 3 lần
    // (terminal + stats + sftp), mỗi lần trước đây chép key + chạy icacls 2 lần (~100-300ms).
    // File gốc không đổi và bản sao còn đó → dùng lại ngay.
    type Stamp = (std::time::SystemTime, u64);
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, (Stamp, String)>>> = std::sync::OnceLock::new();
    let stamp: Option<Stamp> = std::fs::metadata(key_path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    let cache = CACHE.get_or_init(Default::default);
    if let Some(st) = stamp {
        if let Some((cached_st, dest)) = cache.lock().unwrap().get(key_path) {
            if *cached_st == st && std::path::Path::new(dest).is_file() {
                return Ok(dest.clone());
            }
        }
    }
    #[cfg(windows)]
    let out = sanitize_key_windows(key_path)?;
    #[cfg(not(windows))]
    let out = prepare_key_unix(key_path)?;
    if let Some(st) = stamp {
        cache.lock().unwrap().insert(key_path.to_string(), (st, out.clone()));
    }
    Ok(out)
}

/// Linux/macOS: OpenSSH đọc trực tiếp key OpenSSH có quyền 600. Chỉ cần đổi định dạng khi key là
/// PuTTY `.ppk` → convert sang OpenSSH và ghi bản sao quyền 0600 (không đụng file gốc).
#[cfg(not(windows))]
fn prepare_key_unix(src: &str) -> Result<String, String> {
    use std::io::Read;
    let p = std::path::Path::new(src);
    if !p.is_file() {
        return Ok(src.to_string()); // để ssh tự báo lỗi
    }
    let mut head = String::new();
    if std::fs::File::open(p)
        .and_then(|mut f| f.take(64).read_to_string(&mut head))
        .is_err()
        || !head.starts_with("PuTTY-User-Key-File")
    {
        return Ok(src.to_string());
    }
    let text = std::fs::read_to_string(p).map_err(|e| format!("Không đọc được {src}: {e}"))?;
    let openssh = convert_ppk_to_openssh(&text)?;
    let dir = std::env::temp_dir().join("devstation-keys");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(format!("{}.key", blake_like_hash(src)));
    std::fs::write(&dest, openssh).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
    }
    Ok(dest.to_string_lossy().to_string())
}

/// Băm ổn định theo đường dẫn nguồn (để mỗi key một tên file cố định).
#[cfg(not(windows))]
fn blake_like_hash(s: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish())
}

#[cfg(windows)]
fn sanitize_key_windows(src: &str) -> Result<String, String> {
    use std::hash::{Hash, Hasher};
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;

    let src_path = std::path::Path::new(src);
    if !src_path.is_file() {
        return Ok(src.to_string()); // đường dẫn sai → để ssh tự báo
    }
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("DevStation")
        .join("keys");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // Tên bản sao ổn định theo đường dẫn gốc (ghi đè mỗi lần để luôn khớp nội dung mới nhất).
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    let dest = dir.join(format!("{:016x}.key", h.finish()));
    let dest_str = dest.to_string_lossy().into_owned();

    // Nhận diện key PuTTY (.ppk): dòng đầu "PuTTY-User-Key-File-...".
    let is_ppk = std::fs::read_to_string(src_path)
        .ok()
        .map(|t| t.trim_start().starts_with("PuTTY-User-Key-File"))
        .unwrap_or(false);

    if is_ppk {
        let text = std::fs::read_to_string(src_path).map_err(|e| e.to_string())?;
        // Ưu tiên tự convert bằng Rust (chạy trên MỌI máy Windows, không cần cài PuTTY).
        match convert_ppk_to_openssh(&text) {
            Ok(pem) => std::fs::write(&dest, pem).map_err(|e| e.to_string())?,
            Err(conv_err) => {
                // Ca khó (key có passphrase, kiểu lạ): thử puttygen nếu máy có cài.
                if let Some(pg) = find_puttygen() {
                    let out = std::process::Command::new(pg)
                        .args([src, "-O", "private-openssh", "-o", dest_str.as_str()])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output()
                        .map_err(|e| format!("Không chạy được puttygen: {e}"))?;
                    if !out.status.success() {
                        return Err(format!(
                            "Không chuyển được key PuTTY (.ppk): {conv_err}\n{}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ));
                    }
                } else {
                    return Err(format!(
                        "Key PuTTY (.ppk) {conv_err} Nếu key có passphrase, hãy mở PuTTYgen nhập passphrase \
                         rồi Export OpenSSH key, và trỏ host tới file đó."
                    ));
                }
            }
        }
    } else {
        std::fs::copy(src_path, &dest).map_err(|e| e.to_string())?;
    }

    // Bỏ mọi quyền thừa kế rồi chỉ cấp cho user hiện tại (OpenSSH yêu cầu không ai khác đọc được).
    let _ = std::process::Command::new("icacls")
        .args([dest_str.as_str(), "/inheritance:r"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(user) = std::env::var("USERNAME") {
        if !user.is_empty() {
            let _ = std::process::Command::new("icacls")
                .args([dest_str.as_str(), "/grant:r", &format!("{user}:F")])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }
    Ok(dest_str)
}

/// Tìm puttygen.exe: thư mục cài PuTTY phổ biến trước, rồi PATH (qua `where`, không mở GUI).
#[cfg(windows)]
fn find_puttygen() -> Option<String> {
    use std::os::windows::process::CommandExt;
    for c in [
        r"C:\Program Files\PuTTY\puttygen.exe",
        r"C:\Program Files (x86)\PuTTY\puttygen.exe",
    ] {
        if std::path::Path::new(c).is_file() {
            return Some(c.to_string());
        }
    }
    let out = std::process::Command::new("where")
        .arg("puttygen")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if out.status.success() {
        let p = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_string();
        if !p.is_empty() {
            return Some(p);
        }
    }
    None
}

/* ── Convert key PuTTY (.ppk) → OpenSSH, thuần Rust (không cần PuTTY) ──
   Chỉ xử lý key KHÔNG đặt passphrase (Encryption: none) — đủ cho đa số trường hợp; key mã hoá thì rơi về puttygen.
   Cách làm: đọc public/private blob (định dạng wire SSH, mpint = string) rồi ghép lại thành
   file "openssh-key-v1" chuẩn. Vì mpint của PuTTY và OpenSSH cùng quy cách nên chỉ cần sao chép nguyên các "string". */

fn ssh_read<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
    if b.len() < 4 {
        return None;
    }
    let n = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    if b.len() < 4 + n {
        return None;
    }
    let s = &b[4..4 + n];
    *b = &b[4 + n..];
    Some(s)
}
fn ssh_write(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}

fn convert_ppk_to_openssh(text: &str) -> Result<String, String> {
    use base64::engine::general_purpose::STANDARD;
    let lines: Vec<&str> = text.lines().collect();
    let mut algo = String::new();
    let mut enc = String::new();
    let mut comment = String::new();
    let (mut pub_b64, mut priv_b64) = (String::new(), String::new());

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(v) = line.strip_prefix("PuTTY-User-Key-File-") {
            // "2: ssh-ed25519" → lấy phần sau ": "
            algo = v.splitn(2, ": ").nth(1).unwrap_or("").trim().to_string();
        } else if let Some(v) = line.strip_prefix("Encryption: ") {
            enc = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Comment: ") {
            comment = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Public-Lines: ") {
            let n: usize = v.trim().parse().map_err(|_| "Public-Lines sai".to_string())?;
            for l in lines.iter().skip(i + 1).take(n) {
                pub_b64.push_str(l.trim());
            }
            i += n;
        } else if let Some(v) = line.strip_prefix("Private-Lines: ") {
            let n: usize = v.trim().parse().map_err(|_| "Private-Lines sai".to_string())?;
            for l in lines.iter().skip(i + 1).take(n) {
                priv_b64.push_str(l.trim());
            }
            i += n;
        }
        i += 1;
    }

    if enc != "none" {
        return Err("có đặt passphrase (không tự giải mã được).".to_string());
    }
    let pub_blob = STANDARD.decode(pub_b64.trim()).map_err(|_| "public blob hỏng".to_string())?;
    let priv_blob = STANDARD.decode(priv_b64.trim()).map_err(|_| "private blob hỏng".to_string())?;

    // Dựng phần "private key" theo đúng thứ tự field của OpenSSH cho từng loại key.
    let mut priv_fields = Vec::new();
    let mut pr = pub_blob.as_slice();
    let mut sr = priv_blob.as_slice();
    let bad = || "cấu trúc key không đọc được".to_string();

    if algo == "ssh-ed25519" {
        let _kt = ssh_read(&mut pr).ok_or_else(bad)?; // "ssh-ed25519"
        let a = ssh_read(&mut pr).ok_or_else(bad)?; // public A (32)
        let seed = ssh_read(&mut sr).ok_or_else(bad)?; // private seed (32)
        let mut secret = Vec::with_capacity(seed.len() + a.len());
        secret.extend_from_slice(seed);
        secret.extend_from_slice(a);
        ssh_write(&mut priv_fields, b"ssh-ed25519");
        ssh_write(&mut priv_fields, a);
        ssh_write(&mut priv_fields, &secret);
    } else if algo.starts_with("ecdsa-sha2-") {
        let _kt = ssh_read(&mut pr).ok_or_else(bad)?;
        let curve = ssh_read(&mut pr).ok_or_else(bad)?;
        let q = ssh_read(&mut pr).ok_or_else(bad)?;
        let d = ssh_read(&mut sr).ok_or_else(bad)?;
        ssh_write(&mut priv_fields, algo.as_bytes());
        ssh_write(&mut priv_fields, curve);
        ssh_write(&mut priv_fields, q);
        ssh_write(&mut priv_fields, d);
    } else if algo == "ssh-rsa" {
        let _kt = ssh_read(&mut pr).ok_or_else(bad)?;
        let e = ssh_read(&mut pr).ok_or_else(bad)?;
        let n = ssh_read(&mut pr).ok_or_else(bad)?;
        // PuTTY private blob: d, p, q, iqmp
        let d = ssh_read(&mut sr).ok_or_else(bad)?;
        let p = ssh_read(&mut sr).ok_or_else(bad)?;
        let q = ssh_read(&mut sr).ok_or_else(bad)?;
        let iqmp = ssh_read(&mut sr).ok_or_else(bad)?;
        ssh_write(&mut priv_fields, b"ssh-rsa");
        ssh_write(&mut priv_fields, n);
        ssh_write(&mut priv_fields, e);
        ssh_write(&mut priv_fields, d);
        ssh_write(&mut priv_fields, iqmp);
        ssh_write(&mut priv_fields, p);
        ssh_write(&mut priv_fields, q);
    } else {
        return Err(format!("kiểu key '{algo}' chưa hỗ trợ."));
    }

    // Phần private (chưa mã hoá): checkint×2 + private fields + comment + padding 1,2,3…
    let mut sect = Vec::new();
    sect.extend_from_slice(&0xA5A5_A5A5u32.to_be_bytes());
    sect.extend_from_slice(&0xA5A5_A5A5u32.to_be_bytes());
    sect.extend_from_slice(&priv_fields);
    ssh_write(&mut sect, comment.as_bytes());
    let mut pad = 1u8;
    while sect.len() % 8 != 0 {
        sect.push(pad);
        pad = pad.wrapping_add(1);
    }

    // Khung openssh-key-v1.
    let mut blob = Vec::new();
    blob.extend_from_slice(b"openssh-key-v1\0");
    ssh_write(&mut blob, b"none"); // cipher
    ssh_write(&mut blob, b"none"); // kdf
    ssh_write(&mut blob, b""); // kdfoptions
    blob.extend_from_slice(&1u32.to_be_bytes()); // số key
    ssh_write(&mut blob, &pub_blob); // public key
    ssh_write(&mut blob, &sect); // private (unencrypted)

    // Bọc PEM "OPENSSH PRIVATE KEY", xuống dòng mỗi 70 ký tự (giống ssh-keygen).
    let b64 = STANDARD.encode(&blob);
    let mut pem = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(70) {
        pem.push_str(std::str::from_utf8(chunk).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END OPENSSH PRIVATE KEY-----\n");
    Ok(pem)
}

/// Đoạn output có đang là dấu nhắc nhập mật khẩu không ("...password:" / "Password:").
/// Rút thư mục hiện tại từ một dòng dấu nhắc shell kiểu `user@host:PATH# …` / `…$ …`.
/// Lấy PATH giữa dấu `:` (sau `@`) và ký tự `#`/`$`. Trả None nếu không khớp (prompt tuỳ biến).
fn cwd_from_prompt(line: &str) -> Option<String> {
    let at = line.find('@')?;
    let rest = &line[at + 1..];
    let colon = rest.find(':')?;
    let after = &rest[colon + 1..];
    let end = after.find(['#', '$'])?;
    let path = &after[..end];
    if path.is_empty() || path.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    if path.starts_with('/') || path.starts_with('~') {
        Some(path.to_string())
    } else {
        None
    }
}

pub(crate) fn is_password_prompt(low: &str) -> bool {
    let t = low.trim_end();
    // Dấu nhắc mật khẩu luôn kết thúc bằng "password:" (OpenSSH: "user@host's password:").
    t.ends_with("password:") || t.ends_with("password: ") || low.contains("password: ")
}

/// Xử lý output để tự điền mật khẩu đã lưu / nhận biết đăng nhập thành-bại. Chạy trong thread đọc PTY.
pub(crate) fn handle_output(pw: &Arc<Mutex<PwState>>, writer: &SharedWriter, chunk: &[u8]) {
    let low = String::from_utf8_lossy(chunk).to_lowercase();
    let mut s = pw.lock().unwrap();
    if s.authed {
        return;
    }
    let prompt = is_password_prompt(&low);
    // Đã qua bước jump host, chờ bước sau: nhiều đoạn output mà không có dấu nhắc → bước sau dùng key → xong.
    if s.quiet_after_stage > 0 && !s.awaiting_result && !prompt && !low.trim().is_empty() {
        s.quiet_after_stage += 1;
        if s.quiet_after_stage > 4 {
            s.authed = true;
        }
        return;
    }
    if s.awaiting_result {
        // Dấu nhắc mật khẩu của BỘ KHÁC (vd. jump host xong → tới máy đích) = bước trước đã đúng.
        let other = prompt && s.cred_for_prompt(&low).is_some_and(|i| i != s.active);
        if other {
            if let Some(c) = s.candidate.take() {
                keyring_set(&s.key, &c);
                s.set_saved(Some(c));
            }
            s.awaiting_result = false;
            s.injected = false;
            s.injected_saved = false;
            // rơi xuống dưới để xử lý dấu nhắc của bước mới.
        } else if low.contains("permission denied") || prompt {
            // Sai mật khẩu: nếu là mật khẩu đã lưu thì xoá đi để lần sau hỏi lại.
            if s.injected_saved {
                keyring_delete(&s.key);
                s.set_saved(None);
            }
            s.candidate = None;
            s.awaiting_result = false;
            s.injected = false;
            s.injected_saved = false;
            // rơi xuống dưới để xử lý dấu nhắc mới (nếu có) trong cùng chunk.
        } else if low.trim().is_empty() {
            // Chỉ là dòng trống / echo xuống dòng sau khi gõ mật khẩu — CHƯA biết đúng/sai, chờ chunk sau.
            // (Nếu vội coi là thành công ở đây sẽ lưu nhầm mật khẩu sai → lần sau tự điền gây "permission denied".)
            return;
        } else {
            // Có nội dung thật, không hỏi lại, không "permission denied" → bước này đăng nhập thành công.
            if let Some(c) = s.candidate.take() {
                keyring_set(&s.key, &c);
                s.set_saved(Some(c));
            }
            s.awaiting_result = false;
            s.injected = false;
            s.injected_saved = false;
            if s.active + 1 >= s.creds.len() {
                s.authed = true;
            } else {
                // Còn bước sau (máy đích sau jump host): chuyển sang bộ kế, chờ dấu nhắc của nó.
                let next = s.active + 1;
                s.switch_to(next);
                s.quiet_after_stage = 1;
            }
            return;
        }
    }
    if prompt {
        // Chọn đúng bộ thông tin theo user@host trong dấu nhắc (jump host hay máy đích).
        if let Some(i) = s.cred_for_prompt(&low) {
            s.switch_to(i);
        }
        s.quiet_after_stage = 0;
        if let Some(p) = s.saved.clone() {
            if !s.injected {
                if let Ok(mut w) = writer.lock() {
                    let _ = w.write_all(p.as_bytes());
                    let _ = w.write_all(b"\r");
                    let _ = w.flush();
                }
                s.injected = true;
                s.injected_saved = true;
                s.awaiting_result = true;
            }
        } else {
            // Chưa có mật khẩu lưu → ghi lại những gì người dùng gõ tiếp theo.
            s.capturing = true;
            s.buffer.clear();
        }
    }
}

#[derive(Default)]
pub struct SshState {
    terms: Mutex<HashMap<String, Arc<Term>>>,
    tunnels: Mutex<HashMap<String, std::process::Child>>,
    stats: Mutex<HashMap<String, Arc<StatSession>>>,
}

/// Phiên ssh ẩn chạy vòng lặp đọc /proc + df để lấy CPU/RAM/net/disk (không hiện terminal).
struct StatSession {
    child: Mutex<Box<dyn Child + Send + Sync>>,
    _master: Mutex<Box<dyn MasterPty + Send>>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ConnectCfg {
    host: String,
    port: u16,
    user: String,
    /// Đường dẫn private key (tuỳ chọn; không có thì dùng key mặc định / ssh-agent).
    key_path: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
    /// Lệnh chạy ngay khi vào (tuỳ chọn) — không có thì mở shell tương tác.
    command: Option<String>,
    /// Ép cấp TTY từ xa (`ssh -tt`) — cần cho `docker exec -it` tương tác.
    tty: Option<bool>,
    /// Jump host (bastion) — đi qua máy trung gian (OpenSSH ProxyJump).
    jump: Option<JumpCfg>,
}

/// Jump host (bastion): máy trung gian để tới máy đích (OpenSSH `-J` / ProxyJump).
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct JumpCfg {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    pub(crate) key_path: Option<String>,
}

/// Thư mục dữ liệu riêng của app (Windows: %LOCALAPPDATA%\DevStation; khác: thư mục tạm).
fn app_data_dir() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .map(|p| p.join("DevStation"))
        .unwrap_or_else(|| std::env::temp_dir().join("devstation"))
}

/// Tham số ssh/sftp để đi qua jump host.
/// - Jump KHÔNG có key riêng: `-J user@host:port` (dùng ssh-agent / key mặc định / mật khẩu — tự điền qua PwState).
/// - Jump CÓ key riêng: ghi file ssh_config tạm (Host alias + IdentityFile đã chuẩn hoá quyền/PPK) rồi `-F file -J alias`.
///   OpenSSH truyền nguyên `-F` cho tiến trình ssh của jump; file `Include` lại ~/.ssh/config của người dùng
///   (vì `-F` thay thế file cấu hình mặc định). Giới hạn: đường dẫn thư mục người dùng có dấu cách có thể làm
///   ProxyJump của OpenSSH tách sai tham số `-F`.
pub(crate) fn jump_args(j: &JumpCfg) -> Result<Vec<String>, String> {
    let key = j.key_path.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let Some(k) = key else {
        return Ok(vec!["-J".into(), format!("{}@{}:{}", j.user, j.host, j.port)]);
    };
    let ident = prepared_key(k)?.replace('\\', "/");
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&j.user, &j.host, j.port, &ident).hash(&mut h);
    let alias = format!("ds-jump-{:016x}", h.finish());
    let dir = app_data_dir().join("ssh");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{alias}.conf"));
    let mut conf = format!(
        "Host {alias}\n  HostName {}\n  Port {}\n  User {}\n  IdentityFile \"{ident}\"\n  IdentitiesOnly yes\n  StrictHostKeyChecking accept-new\n  ServerAliveInterval 30\n",
        j.host, j.port, j.user
    );
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from);
    if let Some(user_conf) = home.map(|h| h.join(".ssh").join("config")).filter(|p| p.is_file()) {
        conf.push_str(&format!("\nMatch all\nInclude \"{}\"\n", user_conf.to_string_lossy().replace('\\', "/")));
    }
    std::fs::write(&path, conf).map_err(|e| format!("Không ghi được cấu hình jump host: {e}"))?;
    Ok(vec!["-F".into(), path.to_string_lossy().into_owned(), "-J".into(), alias])
}

/// Máy trạng thái mật khẩu cho một kết nối (+ jump host nếu có: mật khẩu jump lưu/tự điền riêng theo khoá của nó).
pub(crate) fn pw_state_for(user: &str, host: &str, port: u16, jump: Option<&JumpCfg>) -> PwState {
    let key = format!("{user}@{host}:{port}");
    let st = PwState::new(key.clone(), keyring_get(&key));
    match jump.filter(|j| !j.host.trim().is_empty()) {
        Some(j) => {
            let jk = format!("{}@{}:{}", j.user, j.host, j.port);
            let saved = keyring_get(&jk);
            st.with_jump(jk, saved)
        }
        None => st,
    }
}

/// Thêm tham số jump host (nếu có) vào lệnh ssh/sftp.
pub(crate) fn add_jump(cmd: &mut CommandBuilder, jump: Option<&JumpCfg>) -> Result<(), String> {
    if let Some(j) = jump.filter(|j| !j.host.trim().is_empty()) {
        for a in jump_args(j)? {
            cmd.arg(a);
        }
    }
    Ok(())
}

/// Kết nối SSH: mở ConPTY, chạy ssh.exe, stream output qua event `ssh-data`. Trả về id phiên.
#[tauri::command]
pub async fn ssh_connect(
    app: AppHandle,
    window: tauri::Window,
    state: State<'_, SshState>,
    cfg: ConnectCfg,
    on_data: tauri::ipc::Channel,
) -> Result<String, String> {
    let pair = native_pty_system()
        .openpty(PtySize { rows: cfg.rows.unwrap_or(24), cols: cfg.cols.unwrap_or(80), pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;

    let mut cmd = CommandBuilder::new("ssh");
    cmd.arg("-p");
    cmd.arg(cfg.port.to_string());
    cmd.arg("-o");
    cmd.arg("StrictHostKeyChecking=accept-new");
    cmd.arg("-o");
    cmd.arg("ServerAliveInterval=30");
    if cfg.tty.unwrap_or(false) {
        // -tt: ép cấp PTY từ xa dù stdin không phải tty (ConPTY) → docker exec -it chạy được.
        cmd.arg("-tt");
    }
    if let Some(k) = cfg.key_path.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.arg("-i");
        cmd.arg(prepared_key(k)?);
    }
    add_jump(&mut cmd, cfg.jump.as_ref())?;
    cmd.arg(format!("{}@{}", cfg.user, cfg.host));
    if let Some(c) = cfg.command.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.arg(c);
    }
    cmd.env("TERM", "xterm-256color");

    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| if cfg!(windows) { format!("Không chạy được ssh.exe ({e}). Cài 'OpenSSH Client' trong Windows Features.") } else { format!("Không chạy được ssh ({e}). Cài openssh-client (apt install openssh-client / brew install openssh).") })?;
    crate::procjob::adopt(child.process_id());
    drop(pair.slave);

    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer: SharedWriter = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));

    // Trạng thái mật khẩu: nạp sẵn mật khẩu đã lưu cho host này (nếu có) để tự điền.
    let pw = Arc::new(Mutex::new(pw_state_for(&cfg.user, &cfg.host, cfg.port, cfg.jump.as_ref())));

    let id = format!("s{}", next_id());
    let screen = Arc::new(Mutex::new(String::new()));
    let cmdline: Arc<Mutex<CmdLine>> = Arc::default();
    // Chỉ gắn hook cho phiên shell thường (tab exec vào container chạy lệnh riêng → đoán theo phím).
    let hist = Arc::new(Mutex::new(HistState {
        phase: if cfg.command.as_deref().is_some_and(|c| !c.trim().is_empty()) { HookPhase::Off } else { HookPhase::Wait },
        ..Default::default()
    }));
    {
        let app = app.clone();
        let id = id.clone();
        let pw = pw.clone();
        let writer = writer.clone();
        let screen_w = screen.clone();
        let hist = hist.clone();
        let cmdline = cmdline.clone();
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut osc = crate::shellhook::OscSplit::default();
            let mut buf = [0u8; 16384];
            // Theo dõi dòng hiện tại (đã lọc ANSI) để đọc thư mục từ dấu nhắc shell → panel SFTP đi theo.
            let mut cur_line = String::new();
            let mut last_cwd = String::new();
            let screen = screen_w;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        handle_output(&pw, &writer, &buf[..n]);
                        // Chuỗi OSC của hook lịch sử lệnh: lấy ra, KHÔNG gửi xterm.
                        let (data, evs) = osc.feed(&buf[..n]);
                        if !evs.is_empty() {
                            let mut h = hist.lock().unwrap();
                            for ev in evs {
                                match ev {
                                    crate::shellhook::HookEv::Ready => h.phase = HookPhase::Active,
                                    crate::shellhook::HookEv::Prompt => {
                                        // Dấu nhắc của shell có hook, không có mục mới → lệnh đoán đang chờ là lệnh shell
                                        // cố ý không ghi (dấu cách đầu, trùng, Ctrl+C) → bỏ, giống `history`.
                                        h.pending = None;
                                        h.guessed.clear();
                                    }
                                    crate::shellhook::HookEv::Cmd { cmd, ts, code } => {
                                        h.phase = HookPhase::Active;
                                        h.pending = None;
                                        if !h.guessed.contains(&cmd) {
                                            emit_cmd(&app, &id, &cmd, ts.map(|t| t * 1000).unwrap_or_else(now_ms), code, true);
                                        }
                                        h.guessed.clear();
                                    }
                                }
                            }
                        }
                        if data.is_empty() {
                            continue;
                        }
                        // Byte thô qua Channel riêng của phiên (ArrayBuffer phía JS): không base64/JSON,
                        // không phát tới MỌI cửa sổ như event toàn cục.
                        let _ = on_data.send(tauri::ipc::InvokeResponseBody::Raw(data.clone()));
                        // Cập nhật dòng hiện tại; gặp CR/LF thì sang dòng mới.
                        for ch in screen_text(&String::from_utf8_lossy(&data)).chars() {
                            if ch == '\n' || ch == '\r' {
                                cur_line.clear();
                            } else {
                                cur_line.push(ch);
                                if cur_line.len() > 4096 {
                                    cur_line.clear();
                                }
                            }
                        }
                        if let Ok(mut s) = screen.lock() {
                            s.clear();
                            s.push_str(&cur_line);
                        }
                        {
                            let mut h = hist.lock().unwrap();
                            if h.phase == HookPhase::Wait
                                // Không đang nhập / chờ kết quả mật khẩu (host dùng key thì không có bước này).
                                && pw.lock().map(|p| !p.capturing && !p.awaiting_result).unwrap_or(false)
                                // Dấu nhắc shell bash-kiểu (`$ ` / `# `) ở cuối dòng, chưa gõ gì sau nó. Bỏ `% ` (zsh) và `> ` (REPL).
                                && (cur_line.ends_with("$ ") || cur_line.ends_with("# "))
                                && cmdline.lock().map(|c| c.buf.is_empty()).unwrap_or(false)
                            {
                                let line = crate::shellhook::init_line(cur_line.chars().count());
                                if let Ok(mut w) = writer.lock() {
                                    let _ = w.write_all(line.as_bytes());
                                    let _ = w.flush();
                                }
                                h.phase = HookPhase::Injected;
                                h.injected_at = Some(std::time::Instant::now());
                            }
                        }
                        if let Some(cwd) = cwd_from_prompt(&cur_line) {
                            if cwd != last_cwd {
                                last_cwd = cwd.clone();
                                let _ = app.emit("ssh-cd", serde_json::json!({ "id": id, "arg": cwd }));
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = app.emit("ssh-closed", serde_json::json!({ "id": id }));
        });
    }

    let term = Arc::new(Term { master: Mutex::new(pair.master), writer, child: Mutex::new(child), pw, cmdline, hist, screen });
    state.terms.lock().unwrap().insert(id.clone(), term.clone());
    crate::owners::track(&app, window.label(), crate::owners::Kind::Term, &id);
    // Theo dõi ssh.exe thoát: ConPTY trên Windows thường KHÔNG trả EOF cho reader khi tiến trình con kết thúc
    // (vd. jump host "Connection timed out" → ssh thoát mã 255) → reader treo, UI không biết phiên đã đóng.
    // Thăm dò try_wait mỗi 300ms; thoát thì chờ chút cho reader đẩy nốt output rồi phát `ssh-closed`
    // (phát trùng với reader cũng không sao — UI bỏ qua id không còn là phiên hiện tại).
    {
        let app = app.clone();
        let id = id.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let done = match term.child.lock() {
                Ok(mut c) => !matches!(c.try_wait(), Ok(None)),
                Err(_) => true,
            };
            if done {
                std::thread::sleep(std::time::Duration::from_millis(250));
                let _ = app.emit("ssh-closed", serde_json::json!({ "id": id }));
                break;
            }
        });
    }
    Ok(id)
}

fn term_of(state: &SshState, id: &str) -> Result<Arc<Term>, String> {
    state.terms.lock().unwrap().get(id).cloned().ok_or_else(|| "Phiên SSH không tồn tại".into())
}

/// Gửi phím/dữ liệu người dùng gõ vào terminal.
#[tauri::command]
pub async fn ssh_send(app: AppHandle, state: State<'_, SshState>, id: String, data: String) -> Result<(), String> {
    let term = term_of(&state, &id)?;
    // Nếu đang ở dấu nhắc mật khẩu và chưa có mật khẩu lưu: ghi lại những gì gõ để học (kiểu MobaXterm).
    let capturing = {
        let mut s = term.pw.lock().unwrap();
        let was = s.capturing;
        if s.capturing {
            for &b in data.as_bytes() {
                match b {
                    b'\r' | b'\n' => {
                        let cand = String::from_utf8_lossy(&s.buffer).into_owned();
                        s.buffer.clear();
                        s.capturing = false;
                        if !cand.is_empty() {
                            s.candidate = Some(cand);
                            s.awaiting_result = true;
                        }
                        break; // phần sau Enter (hiếm) bỏ qua
                    }
                    0x7f | 0x08 => { s.buffer.pop(); } // Backspace
                    0x03 | 0x15 => { s.buffer.clear(); s.capturing = false; } // Ctrl-C / Ctrl-U: huỷ
                    _ => s.buffer.push(b),
                }
            }
        }
        was
    };
    // Theo dõi dòng lệnh để bắt `cd` → phát event cho panel SFTP đi theo (chỉ khi KHÔNG nhập mật khẩu).
    if !capturing {
        let mut cl = term.cmdline.lock().unwrap();
        for &b in data.as_bytes() {
            match b {
                b'\r' | b'\n' => {
                    if !cl.bad {
                        if let Some(arg) = parse_cd(&String::from_utf8_lossy(&cl.buf)) {
                            let _ = app.emit("ssh-cd", serde_json::json!({ "id": id, "arg": arg }));
                        }
                    }
                    // Lịch sử lệnh: chỉ khi dòng trên màn hình là DẤU NHẮC shell/REPL (không ghi phím Enter trong vim/less…).
                    // Lệnh = dòng đã gõ nếu đáng tin, không thì phần sau dấu nhắc trên màn hình (đã có Tab/↑ hoàn thiện).
                    let shown = term.screen.lock().map(|s| s.clone()).unwrap_or_default();
                    if let Some(after) = after_prompt(&shown) {
                        let typed = String::from_utf8_lossy(&cl.buf).trim().to_string();
                        let cmd = if !cl.bad && !typed.is_empty() { typed } else { after.trim().to_string() };
                        let mut h = term.hist.lock().unwrap();
                        if h.phase == HookPhase::Injected && h.injected_at.is_some_and(|t| t.elapsed().as_secs() >= 5) {
                            h.phase = HookPhase::Off; // không thấy DSREADY → shell không phải bash / thiếu base64
                        }
                        if h.phase == HookPhase::Active {
                            // Chưa được shell xác nhận từ lần Enter trước → đang ở shell con không có hook: ghi lệnh đoán.
                            if let Some((c, t)) = h.pending.take() {
                                emit_cmd(&app, &id, &c, t, None, false);
                                h.guessed.push(c);
                            }
                            if !cmd.is_empty() {
                                h.pending = Some((cmd, now_ms()));
                            }
                        } else {
                            emit_cmd(&app, &id, &cmd, now_ms(), None, false);
                        }
                    }
                    cl.buf.clear();
                    cl.bad = false;
                }
                0x1b | 0x09 => cl.bad = true, // ESC (mũi tên/history) hoặc Tab (completion) → không tin dòng này
                0x03 | 0x15 => { cl.buf.clear(); cl.bad = false; } // Ctrl-C / Ctrl-U: huỷ dòng
                0x7f | 0x08 => { cl.buf.pop(); } // Backspace
                _ => { if b >= 0x20 { cl.buf.push(b); } }
            }
        }
    }
    let mut w = term.writer.lock().unwrap();
    w.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())
}

/// Chữ trên màn hình từ output ConPTY: `ESC[nC` (dời con trỏ sang phải n ô — ConPTY hay dùng thay cho dấu cách)
/// → n dấu cách, rồi bỏ các mã ANSI còn lại. Không đổi thì dấu nhắc `$ ` thành `$` → không nhận ra dấu nhắc
/// (đã gặp: lệnh trong shell con không vào lịch sử, panel SFTP không đi theo `cd`).
fn screen_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("\x1b[") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let digits = tail.chars().take_while(|c| c.is_ascii_digit()).count();
        if tail[digits..].starts_with('C') {
            let n = tail[..digits].parse::<usize>().unwrap_or(1).clamp(1, 200);
            out.extend(std::iter::repeat(' ').take(n));
            rest = &tail[digits + 1..];
        } else {
            out.push_str("\x1b[");
            rest = tail;
        }
    }
    out.push_str(rest);
    crate::sftp::strip_ansi(&out)
}

/// Phần sau dấu nhắc shell trên dòng màn hình (`user@host:~$ ls` → `ls`). Dấu nhắc = `$ `, `# `, `% ` (zsh)
/// hoặc `> ` (mysql>, psql=>, python >>>…). Không thấy dấu nhắc (đang trong vim, less, nhập mật khẩu…) → None.
fn after_prompt(line: &str) -> Option<&str> {
    let mut best: Option<usize> = None;
    for m in ["$ ", "# ", "% ", "> "] {
        if let Some(i) = line.find(m) {
            // Dấu nhắc nằm đầu dòng (tối đa ~200 ký tự) — lấy dấu nhắc XUẤT HIỆN SỚM NHẤT để `echo a > b` không bị cắt.
            if i < 200 && best.map_or(true, |b| i < b) {
                best = Some(i);
            }
        }
    }
    best.map(|i| &line[i + 2..])
}

/// Nếu `line` là một lệnh `cd` đơn thuần, trả về tham số (chuỗi rỗng = `cd` về home).
/// Bỏ qua khi có toán tử shell (`&`, `;`, `|`) để không nhảy nhầm.
fn parse_cd(line: &str) -> Option<String> {
    let t = line.trim();
    let arg = if t == "cd" {
        ""
    } else if let Some(rest) = t.strip_prefix("cd ") {
        rest.trim()
    } else {
        return None;
    };
    if arg.contains('&') || arg.contains(';') || arg.contains('|') || arg.contains('`') || arg.contains('$') {
        return None;
    }
    // Bỏ nháy bao quanh nếu có.
    let a = arg.trim_matches('"').trim_matches('\'');
    Some(a.to_string())
}

/// Xoá mật khẩu đã lưu của một host khỏi Windows Credential Manager.
#[tauri::command]
pub fn ssh_forget_password(user: String, host: String, port: u16) -> Result<(), String> {
    keyring_delete(&format!("{user}@{host}:{port}"));
    Ok(())
}

/// Host này đã có mật khẩu lưu chưa (để UI hiện trạng thái / nút quên).
#[tauri::command]
pub fn ssh_has_password(user: String, host: String, port: u16) -> Result<bool, String> {
    Ok(keyring_get(&format!("{user}@{host}:{port}")).is_some())
}

/// Đổi kích thước terminal (số cột/hàng) theo khung hiển thị.
#[tauri::command]
pub async fn ssh_resize(state: State<'_, SshState>, id: String, cols: u16, rows: u16) -> Result<(), String> {
    let term = term_of(&state, &id)?;
    let res = term
        .master
        .lock()
        .unwrap()
        .resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    res.map_err(|e| e.to_string())
}

/// Đóng phiên: kill ssh.exe và bỏ khỏi bảng.
#[tauri::command]
pub fn ssh_disconnect(state: State<SshState>, id: String) -> Result<(), String> {
    if let Some(term) = state.terms.lock().unwrap().remove(&id) {
        let _ = term.child.lock().unwrap().kill();
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelCfg {
    /// Id do UI tự sinh (dùng để đóng lại).
    id: String,
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    /// "L" (local) | "R" (remote) | "D" (dynamic/SOCKS).
    kind: String,
    local_port: u16,
    remote_host: Option<String>,
    remote_port: Option<u16>,
}

/// Cổng local còn trống không (thử bind 127.0.0.1 và ::1 — ssh nghe cả hai). Máy không có IPv6 thì bỏ qua ::1.
fn local_port_free(port: u16) -> Result<(), String> {
    use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
    let busy = |r: std::io::Result<TcpListener>| matches!(r, Err(e) if e.kind() == std::io::ErrorKind::AddrInUse);
    if busy(TcpListener::bind((Ipv4Addr::LOCALHOST, port))) || busy(TcpListener::bind((Ipv6Addr::LOCALHOST, port))) {
        return Err(format!(
            "Cổng local {port} đang được chương trình khác dùng (tunnel khác, hoặc dịch vụ cài trên máy như MySQL) — đổi Local port hoặc dừng tunnel đang chiếm cổng"
        ));
    }
    Ok(())
}

/// Mở tunnel bằng `ssh -N`. BatchMode=yes để không treo chờ mật khẩu (tunnel cần key/agent).
/// Trả **pid** của tiến trình ssh: sự kiện `ssh-tunnel` kèm `pid` để UI bỏ qua sự kiện muộn của tiến trình cũ (vd. vừa
/// giết để mở lại — luồng đọc stderr của nó vẫn phát "closed" sau khi tiến trình mới đã chạy).
#[tauri::command]
pub async fn ssh_tunnel_open(app: AppHandle, window: tauri::Window, state: State<'_, SshState>, cfg: TunnelCfg) -> Result<u32, String> {
    // Tunnel cùng id đang chạy (vd. cửa sổ chính autostart rồi, cửa sổ SSH bấm mở lần nữa) → giữ cái cũ.
    // Trước đây ghi đè vào map làm mất handle tiến trình cũ → mồ côi; và trên Windows ssh bật SO_REUSEADDR
    // nên hai tiến trình cùng nghe một cổng được (ExitOnForwardFailure không bắt được) → tunnel chạy trùng.
    {
        let mut map = state.tunnels.lock().unwrap();
        if let Some(old) = map.get_mut(&cfg.id) {
            if matches!(old.try_wait(), Ok(None)) {
                return Ok(old.id());
            }
            map.remove(&cfg.id);
        }
    }
    let (flag, spec) = match cfg.kind.as_str() {
        "D" => ("-D", cfg.local_port.to_string()),
        "L" | "R" => {
            let rh = cfg.remote_host.as_deref().unwrap_or("localhost");
            let rp = cfg.remote_port.ok_or("Thiếu cổng đích cho tunnel")?;
            (if cfg.kind == "L" { "-L" } else { "-R" }, format!("{}:{}:{}", cfg.local_port, rh, rp))
        }
        _ => return Err("Loại tunnel không hợp lệ".into()),
    };
    // -L/-D nghe cổng trên máy này. ssh.exe trên Windows bật SO_REUSEADDR → cổng đã có tiến trình khác nghe
    // (tunnel khác, MySQL cài trên máy…) thì ssh VẪN bind được, ExitOnForwardFailure không bắt → tunnel "chạy"
    // nhưng kết nối rơi vào tiến trình kia. Tự thử bind trước (không SO_REUSEADDR) để báo lỗi rõ.
    if cfg.kind != "R" {
        local_port_free(cfg.local_port)?;
    }

    let mut c = std::process::Command::new("ssh");
    // ConnectTimeout: server chết / sai IP → báo lỗi sau 10s thay vì chờ TCP timeout của hệ điều hành.
    // ServerAlive 15s × 3: mất kết nối giữa chừng (server khởi động lại, rớt mạng) → ssh tự thoát sau ~45s → UI tự nối lại.
    c.args([
        "-N", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new", "-o", "ExitOnForwardFailure=yes",
        "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3",
    ]);
    c.arg(flag);
    c.arg(&spec);
    c.arg("-p");
    c.arg(cfg.port.to_string());
    if let Some(k) = cfg.key_path.as_deref().filter(|s| !s.trim().is_empty()) {
        c.arg("-i");
        c.arg(prepared_key(k)?);
    }
    c.arg(format!("{}@{}", cfg.user, cfg.host));
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = c.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            if cfg!(windows) { "Không tìm thấy ssh.exe — cài 'OpenSSH Client'".to_string() } else { "Không tìm thấy ssh — cài openssh-client".to_string() }
        } else {
            e.to_string()
        }
    })?;
    crate::procjob::adopt(Some(child.id()));
    // Hai lệnh mở cùng lúc (await ở giữa) → cái đến sau thấy đã có tunnel sống thì tự tắt bản của mình
    // (trước khi gắn luồng đọc stderr, để không phát nhầm sự kiện "closed" cho tunnel đang chạy).
    {
        let mut map = state.tunnels.lock().unwrap();
        if let Some(old) = map.get_mut(&cfg.id) {
            if matches!(old.try_wait(), Ok(None)) {
                let _ = child.kill();
                return Ok(old.id());
            }
        }
    }

    let pid = child.id();
    if let Some(stderr) = child.stderr.take() {
        let app = app.clone();
        let id = cfg.id.clone();
        std::thread::spawn(move || {
            let r = std::io::BufReader::new(stderr);
            for line in r.lines().map_while(Result::ok) {
                let _ = app.emit("ssh-tunnel", serde_json::json!({ "id": id, "pid": pid, "line": line }));
            }
            // stderr đóng = tiến trình ssh thoát (lỗi auth / forward / mất kết nối).
            let _ = app.emit("ssh-tunnel", serde_json::json!({ "id": id, "pid": pid, "closed": true }));
        });
    }

    // MỌI tunnel đi theo cửa sổ mở nó: tunnel người dùng tạo trong app SSH tắt khi đóng cửa sổ SSH (không chạy nền),
    // tunnel phụ của kết nối DB/Redis tắt khi đóng cửa sổ DB/Redis. Tắt hẳn app → Job Object kill nốt (procjob.rs).
    crate::owners::track(&app, window.label(), crate::owners::Kind::Tunnel, &cfg.id);
    state.tunnels.lock().unwrap().insert(cfg.id.clone(), child);
    Ok(pid)
}

/// Đóng tunnel: kill tiến trình ssh và CHỜ nó thoát — mở lại ngay sau đó (nút ▶ trên tunnel lỗi, tự nối lại) cần cổng
/// local đã được nhả, nếu không `local_port_free` báo nhầm "cổng đang bận".
#[tauri::command]
pub fn ssh_tunnel_close(state: State<SshState>, id: String) -> Result<(), String> {
    let child = state.tunnels.lock().unwrap().remove(&id);
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

/// Id các tunnel đang chạy (tiến trình ssh còn sống). Mỗi cửa sổ app có state JS riêng →
/// cửa sổ SSH mở sau dùng lệnh này để biết tunnel nào cửa sổ khác (vd. autostart) đã mở.
#[tauri::command]
pub fn ssh_tunnel_running(state: State<SshState>) -> Vec<String> {
    let mut map = state.tunnels.lock().unwrap();
    map.retain(|_, child| matches!(child.try_wait(), Ok(None)));
    map.keys().cloned().collect()
}

/* ── Thống kê server (CPU/RAM/net/disk), kiểu MobaXterm ──────────────────────────
   Chạy một phiên ssh ẩn với vòng lặp đọc /proc + df mỗi ~2s; Rust parse rồi phát `ssh-stat`.
   Chỉ dùng cho server Linux (có /proc). */

/// Lệnh remote in một khối thống kê mỗi 2s. Dùng sh thuần cho tương thích rộng.
const STAT_CMD: &str = "while :; do echo __DSSTAT__ || exit; grep '^cpu ' /proc/stat 2>/dev/null; echo __MEM__; grep -E '^(MemTotal|MemAvailable):' /proc/meminfo 2>/dev/null; echo __NET__; cat /proc/net/dev 2>/dev/null; echo __DISK__; df -P -k / 2>/dev/null | tail -1; echo __LOAD__; cat /proc/loadavg 2>/dev/null; echo __UP__; cat /proc/uptime 2>/dev/null; echo __END__ || exit; sleep 2; done";

fn parse_cpu(line: &str) -> Option<(u64, u64)> {
    let mut it = line.split_whitespace();
    it.next()?; // "cpu"
    let v: Vec<u64> = it.filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0); // idle + iowait
    Some((v.iter().sum(), idle))
}

fn parse_net(lines: &[&str]) -> (u64, u64) {
    let (mut rx, mut tx) = (0u64, 0u64);
    for l in lines {
        if let Some((iface, rest)) = l.split_once(':') {
            let name = iface.trim();
            if name == "lo" || name.is_empty() {
                continue;
            }
            let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if f.len() >= 9 {
                rx += f[0];
                tx += f[8];
            }
        }
    }
    (rx, tx)
}

/// Mở phiên thống kê; phát event `ssh-stat` { id, cpu, memUsed, memTotal, netRx, netTx, diskUsed, diskTotal, load }.
#[tauri::command]
pub async fn ssh_stat_start(app: AppHandle, window: tauri::Window, state: State<'_, SshState>, cfg: ConnectCfg) -> Result<String, String> {
    let pair = native_pty_system()
        .openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;

    let mut cmd = CommandBuilder::new("ssh");
    cmd.arg("-p");
    cmd.arg(cfg.port.to_string());
    cmd.arg("-o");
    cmd.arg("StrictHostKeyChecking=accept-new");
    cmd.arg("-o");
    cmd.arg("ServerAliveInterval=30");
    if let Some(k) = cfg.key_path.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.arg("-i");
        cmd.arg(prepared_key(k)?);
    }
    add_jump(&mut cmd, cfg.jump.as_ref())?;
    cmd.arg(format!("{}@{}", cfg.user, cfg.host));
    cmd.arg(STAT_CMD);

    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    crate::procjob::adopt(child.process_id());
    drop(pair.slave);

    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer: SharedWriter = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
    let pw = Arc::new(Mutex::new(pw_state_for(&cfg.user, &cfg.host, cfg.port, cfg.jump.as_ref())));

    let id = next_session_id("m");
    {
        let app = app.clone();
        let id = id.clone();
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut rbuf = [0u8; 8192];
            let mut acc = String::new();
            // Mốc trước (tính delta CPU% và tốc độ mạng).
            let mut prev: Option<(u64, u64, u64, u64, std::time::Instant)> = None; // cpu_total, cpu_idle, rx, tx, t
            loop {
                match reader.read(&mut rbuf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        handle_output(&pw, &writer, &rbuf[..n]); // tự điền mật khẩu lúc auth
                        acc.push_str(&String::from_utf8_lossy(&rbuf[..n]));
                        if acc.len() > 200_000 {
                            acc.clear();
                        }
                        // Xử lý mọi khối hoàn chỉnh __DSSTAT__ … __END__.
                        while let (Some(s), Some(e)) = (acc.find("__DSSTAT__"), acc.find("__END__")) {
                            if e < s {
                                acc.replace_range(..e + 7, "");
                                continue;
                            }
                            let block = acc[s + 10..e].to_string();
                            acc.replace_range(..e + 7, "");
                            if let Some(js) = parse_block(&block, &mut prev) {
                                let mut map = js;
                                map.insert("id".into(), serde_json::Value::String(id.clone()));
                                let _ = app.emit("ssh-stat", serde_json::Value::Object(map));
                            }
                        }
                    }
                }
            }
        });
    }

    state.stats.lock().unwrap().insert(
        id.clone(),
        Arc::new(StatSession { child: Mutex::new(child), _master: Mutex::new(pair.master) }),
    );
    crate::owners::track(&app, window.label(), crate::owners::Kind::Stat, &id);
    Ok(id)
}

/// Parse một khối thống kê → map JSON (chưa có id). Trả None nếu thiếu dữ liệu cốt lõi.
fn parse_block(
    block: &str,
    prev: &mut Option<(u64, u64, u64, u64, std::time::Instant)>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let mut section = "";
    let mut cpu: Option<(u64, u64)> = None;
    let (mut mem_total, mut mem_avail) = (0u64, 0u64);
    let mut net_lines: Vec<&str> = Vec::new();
    let mut disk_line = "";
    let mut load = 0.0f64;
    let mut uptime = 0.0f64;
    for line in block.lines() {
        let t = line.trim();
        match t {
            "__MEM__" => section = "mem",
            "__NET__" => section = "net",
            "__DISK__" => section = "disk",
            "__LOAD__" => section = "load",
            "__UP__" => section = "up",
            _ if t.starts_with("cpu ") => cpu = parse_cpu(t),
            _ => match section {
                "mem" => {
                    if let Some(v) = t.strip_prefix("MemTotal:") {
                        mem_total = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
                    } else if let Some(v) = t.strip_prefix("MemAvailable:") {
                        mem_avail = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
                    }
                }
                "net" => net_lines.push(line),
                "disk" if !t.is_empty() => disk_line = line,
                "load" if !t.is_empty() => load = t.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0.0),
                "up" if !t.is_empty() => uptime = t.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0.0),
                _ => {}
            },
        }
    }
    let (cpu_total, cpu_idle) = cpu?;
    let (rx, tx) = parse_net(&net_lines);
    let now = std::time::Instant::now();

    let (cpu_pct, net_rx, net_tx) = match prev.replace((cpu_total, cpu_idle, rx, tx, now)) {
        Some((pt, pi, prx, ptx, pt_time)) => {
            let dt = pt_time.elapsed().as_secs_f64().max(0.001);
            let dtot = cpu_total.saturating_sub(pt) as f64;
            let didle = cpu_idle.saturating_sub(pi) as f64;
            let cpu = if dtot > 0.0 { (100.0 * (1.0 - didle / dtot)).clamp(0.0, 100.0) } else { 0.0 };
            (cpu, (rx.saturating_sub(prx) as f64 / dt), (tx.saturating_sub(ptx) as f64 / dt))
        }
        None => (0.0, 0.0, 0.0),
    };

    // Disk: fields = fs, total_kb, used_kb, avail, pct, mount.
    let df: Vec<&str> = disk_line.split_whitespace().collect();
    let (disk_total, disk_used) = if df.len() >= 3 {
        (df[1].parse::<u64>().unwrap_or(0) * 1024, df[2].parse::<u64>().unwrap_or(0) * 1024)
    } else {
        (0, 0)
    };

    let mut m = serde_json::Map::new();
    m.insert("cpu".into(), (cpu_pct.round() as u64).into());
    m.insert("memUsed".into(), (mem_total.saturating_sub(mem_avail) * 1024).into());
    m.insert("memTotal".into(), (mem_total * 1024).into());
    m.insert("netRx".into(), (net_rx as u64).into());
    m.insert("netTx".into(), (net_tx as u64).into());
    m.insert("diskUsed".into(), disk_used.into());
    m.insert("diskTotal".into(), disk_total.into());
    m.insert("load".into(), serde_json::json!((load * 100.0).round() / 100.0));
    m.insert("uptime".into(), (uptime as u64).into());
    Some(m)
}

/// Tắt app: kill mọi tiến trình ssh con. Windows KHÔNG tự kill tiến trình con khi app thoát →
/// tunnel `ssh -N` (và phiên ssh) sẽ mồ côi, giữ kết nối tới server và chiếm cổng local cho lần mở sau.
pub fn kill_all(state: &SshState) {
    for (_, t) in state.terms.lock().unwrap().drain() {
        let _ = t.child.lock().unwrap().kill();
    }
    for (_, mut c) in state.tunnels.lock().unwrap().drain() {
        let _ = c.kill();
    }
    for (_, s) in state.stats.lock().unwrap().drain() {
        let _ = s.child.lock().unwrap().kill();
    }
}

/// Dừng phiên thống kê.
#[tauri::command]
pub fn ssh_stat_stop(state: State<SshState>, id: String) -> Result<(), String> {
    if let Some(s) = state.stats.lock().unwrap().remove(&id) {
        let _ = s.child.lock().unwrap().kill();
    }
    Ok(())
}

// ───────────────────────── Docker (liệt kê container để exec/duyệt) ─────────────────────────

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockerContainer {
    id: String,
    name: String,
    image: String,
    status: String,
    ports: String,
    /// Service mà container thuộc về (label `com.docker.swarm.service.name` hoặc `com.docker.compose.service`);
    /// rỗng = chạy lẻ (`docker run`) — UI tự đoán theo tên.
    service: String,
    /// Compose project (`com.docker.compose.project`) — phân biệt hai stack có cùng tên service.
    project: String,
    /// Thời điểm tạo container (`docker ps {{.CreatedAt}}`, cùng múi giờ server → so chuỗi được).
    created: String,
    /// Swarm: id task (label `com.docker.swarm.task.id`) và slot (số replica, từ `com.docker.swarm.task.name`).
    task_id: String,
    slot: Option<u32>,
    /// Swarm (chỉ khi node là manager): trạng thái MONG MUỐN của task theo `docker service ps` — "Running",
    /// "Shutdown"…; "missing" = Swarm không còn task này; rỗng = không biết (node worker / không phải Swarm).
    swarm_desired: String,
    /// Trạng thái hiện tại + lỗi của task theo Swarm ("Failed 5 days ago", "task: non-zero exit (137)").
    swarm_current: String,
    swarm_error: String,
}

/// Format tab-delimited để parse chắc tay (id đầy đủ, không cắt).
// Dấu phân cách cột: KHÔNG dùng tab — ConPTY render terminal sẽ GIÃN tab thành dấu cách (mất tab).
// Dùng token ASCII in được, hầu như không xuất hiện trong tên/image/ports của docker.
const DOCKER_DELIM: &str = "<%DS%>";
const DOCKER_PS_FMT: &str =
    "docker ps --no-trunc --format '{{.ID}}<%DS%>{{.Names}}<%DS%>{{.Image}}<%DS%>{{.Status}}<%DS%>{{.Ports}}<%DS%>{{.Label \"com.docker.swarm.service.name\"}}<%DS%>{{.Label \"com.docker.compose.service\"}}<%DS%>{{.Label \"com.docker.compose.project\"}}<%DS%>{{.CreatedAt}}<%DS%>{{.Label \"com.docker.swarm.task.id\"}}<%DS%>{{.Label \"com.docker.swarm.task.name\"}}' 2>&1; \
     S=$(docker ps --format '{{.Label \"com.docker.swarm.service.name\"}}' 2>/dev/null | sort -u | grep -v '^$' | grep -v '<no value>'); \
     if [ -n \"$S\" ] && docker node ls >/dev/null 2>&1; then echo __DS_TASKS__; \
     docker service ps --no-trunc --format '{{.ID}}<%DS%>{{.DesiredState}}<%DS%>{{.CurrentState}}<%DS%>{{.Error}}' $S 2>/dev/null; fi";

/// Mốc tách phần task Swarm (`docker service ps`, chỉ có khi node là manager) khỏi phần `docker ps`.
const DOCKER_TASKS_MARK: &str = "__DS_TASKS__";

/// Dấu nhắc mật khẩu sudo riêng của app (để nhận ra và tự điền, không lẫn với output).
const SUDO_PROMPT: &str = "__DS_SUDO__:";
/// Đặt trước lệnh docker: user không dùng được docker trực tiếp (không thuộc nhóm `docker`) mà có sudo
/// → hàm shell `docker` gọi qua `sudo` (dấu nhắc mật khẩu = SUDO_PROMPT, tự điền mật khẩu SSH đã lưu).
const DOCKER_SUDO_PRE: &str = "if ! command docker ps -q >/dev/null 2>&1 && command -v sudo >/dev/null 2>&1; then docker() { sudo -p __DS_SUDO__: docker \"$@\"; }; fi; ";

/// Lệnh docker kèm phần tự chuyển sang sudo.
fn with_docker_sudo(cmd: &str) -> String {
    if cmd.trim_start().starts_with("docker ") {
        format!("{DOCKER_SUDO_PRE}{cmd}")
    } else {
        cmd.to_string()
    }
}

/// Chạy một lệnh ssh **một-lần** (không tương tác) trong ConPTY, tự điền mật khẩu đã lưu qua `PwState`,
/// trả stdout đã lọc ANSI. Có timeout: quá hạn thì kill tiến trình và báo lỗi.
fn ssh_run_once(cfg: &ConnectCfg, command: &str, timeout: std::time::Duration, max_bytes: usize) -> Result<String, String> {
    let pair = native_pty_system()
        // Rộng để ssh/PTY ít ngắt dòng giữa chừng (cột Ports có thể dài).
        .openpty(PtySize { rows: 50, cols: 1000, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;

    let mut cmd = CommandBuilder::new("ssh");
    cmd.arg("-p");
    cmd.arg(cfg.port.to_string());
    cmd.arg("-o");
    cmd.arg("StrictHostKeyChecking=accept-new");
    cmd.arg("-o");
    cmd.arg("ConnectTimeout=10");
    if let Some(k) = cfg.key_path.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.arg("-i");
        cmd.arg(prepared_key(k)?);
    }
    add_jump(&mut cmd, cfg.jump.as_ref())?;
    cmd.arg(format!("{}@{}", cfg.user, cfg.host));
    // Marker báo "đã xong" để KHÔNG phụ thuộc EOF của ConPTY (ConPTY thường không trả EOF ngay
    // khi lệnh từ xa kết thúc → sẽ treo tới hết timeout). Thấy marker là dừng ngay.
    const MARKER: &str = "__DEVSTATION_DONE_7Qx9__";
    cmd.arg(format!("{command}; echo {MARKER}"));

    let mut child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    crate::procjob::adopt(child.process_id());
    drop(pair.slave);

    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer: SharedWriter = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
    let pw = Arc::new(Mutex::new(pw_state_for(&cfg.user, &cfg.host, cfg.port, cfg.jump.as_ref())));

    // Mật khẩu cho sudo (nếu lệnh phải chạy qua sudo): dùng mật khẩu SSH đã lưu của máy đích.
    let sudo_pw = keyring_get(&format!("{}@{}:{}", cfg.user, cfg.host, cfg.port));
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    {
        let pw = pw.clone();
        let writer = writer.clone();
        std::thread::spawn(move || {
            let mut reader = reader;
            let mut buf = [0u8; 8192];
            let mut acc = String::new();
            let mut sudo_sent = 0usize;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break, // EOF (fallback)
                    Ok(n) => {
                        handle_output(&pw, &writer, &buf[..n]); // tự điền mật khẩu lúc auth
                        acc.push_str(&crate::sftp::strip_ansi(&String::from_utf8_lossy(&buf[..n])));
                        // sudo hỏi mật khẩu: lần đầu điền mật khẩu SSH đã lưu; hỏi lại = sai → dừng, báo lỗi.
                        let asks = acc.matches(SUDO_PROMPT).count();
                        if asks > sudo_sent {
                            match (&sudo_pw, sudo_sent) {
                                (Some(p), 0) => {
                                    sudo_sent = asks;
                                    let mut w = writer.lock().unwrap();
                                    let _ = w.write_all(format!("{p}\r").as_bytes());
                                    let _ = w.flush();
                                }
                                (Some(_), _) => { acc = "\u{0}SUDO_BAD".into(); break; }
                                (None, _) => { acc = "\u{0}SUDO_NOPW".into(); break; }
                            }
                        }
                        // Xong khi thấy marker (bỏ marker + phần sau). Chỉ tính marker do `echo` in ra —
                        // không tính lần marker lặp trong dòng lệnh echo nếu PTY có vọng (hiếm): lấy lần CUỐI.
                        if let Some(i) = acc.rfind(MARKER) {
                            // Nếu marker nằm ngay sau một dòng lệnh echo (vọng), vẫn an toàn vì ta cắt tại marker
                            // và output docker nằm TRƯỚC đó.
                            acc.truncate(i);
                            break;
                        }
                        if acc.len() > max_bytes {
                            break;
                        }
                    }
                }
            }
            let _ = tx.send(acc);
        });
    }

    let out = rx.recv_timeout(timeout);
    let _ = child.kill();
    match out.as_deref() {
        Ok("\u{0}SUDO_NOPW") => return Err(
            "Cần sudo nhưng chưa có mật khẩu để điền (host dùng key hoặc chưa lưu mật khẩu SSH). \
             Hãy đăng nhập terminal bằng mật khẩu một lần để lưu, cấu hình sudo NOPASSWD, \
             hoặc với Docker: thêm user vào nhóm docker (sudo usermod -aG docker <user>).".into()),
        Ok("\u{0}SUDO_BAD") => return Err(
            "sudo từ chối mật khẩu SSH đã lưu (mật khẩu sudo khác mật khẩu đăng nhập?). \
             Cấu hình sudo NOPASSWD, hoặc với Docker: thêm user vào nhóm docker.".into()),
        _ => {}
    }
    let out = out.map(|s| s.replace(SUDO_PROMPT, ""));
    out.map_err(|_| {
        "Hết thời gian chờ server phản hồi (server chậm, hoặc host dùng mật khẩu nhưng chưa lưu — \
         hãy mở terminal đăng nhập một lần để lưu mật khẩu, hoặc dùng key)."
            .to_string()
    })
}

/// Parse output `docker ps` (tab-delimited) → danh sách container. Bắt vài lỗi docker thường gặp.
fn parse_docker_ps(out: &str) -> Result<Vec<DockerContainer>, String> {
    let low = out.to_lowercase();
    if low.contains("command not found") || low.contains("docker: not found") {
        return Err("Server không có Docker (lệnh `docker` không tìm thấy trong PATH).".into());
    }
    if low.contains("cannot connect to the docker daemon") {
        return Err("Docker daemon không chạy trên server.".into());
    }
    if low.contains("not in the sudoers") || low.contains("is not allowed to run sudo") || low.contains("may not run sudo") {
        return Err("User không thuộc nhóm docker và cũng không có quyền sudo — nhờ admin thêm vào nhóm docker (usermod -aG docker <user>).".into());
    }
    if low.contains("permission denied") && low.contains(".sock") {
        return Err("Không có quyền truy cập Docker (user không thuộc nhóm docker, server không có sudo).".into());
    }
    // Phần sau mốc = task Swarm (`docker service ps`): id → (desired, current, error).
    let mut tasks: Option<HashMap<String, (String, String, String)>> = None;
    let mut ps_part = String::new();
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim() == DOCKER_TASKS_MARK {
            tasks = Some(HashMap::new());
            continue;
        }
        match tasks.as_mut() {
            Some(t) => {
                let c: Vec<&str> = line.split(DOCKER_DELIM).map(|s| s.trim()).collect();
                if c.len() >= 3 && !c[0].is_empty() && c[0].chars().all(|ch| ch.is_ascii_alphanumeric()) {
                    t.insert(c[0].to_string(), (c[1].to_string(), c[2].to_string(), c.get(3).copied().unwrap_or("").to_string()));
                }
            }
            None => {
                ps_part.push_str(line);
                ps_part.push('\n');
            }
        }
    }
    let mut v = Vec::new();
    for line in ps_part.lines() {
        if !line.contains(DOCKER_DELIM) {
            continue;
        }
        let cols: Vec<&str> = line.split(DOCKER_DELIM).collect();
        if cols.len() < 2 {
            continue;
        }
        let id = cols[0].trim();
        // ID container luôn là hex — lọc bỏ banner/MOTD/prompt lẫn vào.
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let col = |i: usize| cols.get(i).map(|s| s.trim()).unwrap_or("").to_string();
        // Docker cũ in "<no value>" khi thiếu label.
        let label = |i: usize| {
            let s = col(i);
            if s == "<no value>" { String::new() } else { s }
        };
        let swarm = label(5);
        let task_id = label(9);
        // task.name = "<service>.<slot>.<task id>" (service global: "<service>.<node id>.<task id>" → không có slot)
        let task_name = label(10);
        let slot = if swarm.is_empty() {
            None
        } else {
            task_name.strip_prefix(&format!("{swarm}.")).and_then(|r| r.split('.').next()).and_then(|n| n.parse().ok())
        };
        let (swarm_desired, swarm_current, swarm_error) = match (&tasks, task_id.is_empty()) {
            (Some(t), false) => t.get(&task_id).cloned().unwrap_or_else(|| ("missing".into(), String::new(), String::new())),
            _ => Default::default(),
        };
        v.push(DockerContainer {
            id: id.to_string(),
            name: col(1),
            image: col(2),
            status: col(3),
            ports: col(4),
            service: if swarm.is_empty() { label(6) } else { swarm },
            project: label(7),
            created: col(8),
            task_id,
            slot,
            swarm_desired,
            swarm_current,
            swarm_error,
        });
    }
    // Không parse được container nào nhưng output CÓ nội dung → nhiều khả năng là lỗi khác
    // (thiếu quyền/sudo, lệnh lỗi, hoặc output bị ngắt dòng). Trả raw để người dùng thấy rõ.
    if v.is_empty() {
        let preview: String = out
            .lines()
            .map(|l| l.trim_end_matches('\r').trim())
            .filter(|l| !l.is_empty())
            .take(10)
            .collect::<Vec<_>>()
            .join("\n");
        if !preview.is_empty() {
            return Err(format!(
                "Không parse được container nào từ `docker ps`. Server trả về:\n{preview}"
            ));
        }
    }
    Ok(v)
}

/// Liệt kê container Docker đang chạy trên server (dùng cho panel Docker trong app SSH).
/// Lịch sử lệnh TRÊN SERVER: cuối `~/.bash_history` + `~/.zsh_history` (mới nhất trước, bỏ trùng).
/// bash chỉ ghi file khi phiên shell thoát → lệnh của phiên đang mở chưa có ở đây.
#[tauri::command]
pub async fn ssh_shell_history(cfg: ConnectCfg) -> Result<Vec<ShellHistLine>, String> {
    let script = "echo __DS_HIST_BEGIN__; for f in ~/.bash_history ~/.zsh_history; do [ -r \"$f\" ] && tail -n 3000 \"$f\"; done";
    let out = tauri::async_runtime::spawn_blocking(move || ssh_run_once(&cfg, script, std::time::Duration::from_secs(20), 4_000_000))
        .await
        .map_err(|e| e.to_string())??;
    Ok(parse_shell_history(&out))
}

/// Một mục lịch sử đọc từ file trên server.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct ShellHistLine {
    cmd: String,
    /// Giờ chạy (ms epoch) nếu file có ghi: bash `#<epoch>` (khi HISTTIMEFORMAT đặt lúc ghi), zsh `: <epoch>:0;lệnh`.
    ts: Option<i64>,
}

/// File history → mỗi lần chạy một mục (giống `history`, KHÔNG gộp trùng), mới nhất trước.
fn parse_shell_history(out: &str) -> Vec<ShellHistLine> {
    // Chỉ lấy phần sau mốc (bỏ dấu nhắc mật khẩu, "Warning: Permanently added…" của ssh).
    let out = out.rfind("__DS_HIST_BEGIN__").map_or(out, |i| &out[i + "__DS_HIST_BEGIN__".len()..]);
    let mut v = Vec::new();
    let mut ts: Option<i64> = None;
    for raw in out.lines() {
        let l = raw.trim_end_matches('\r').trim();
        if l.is_empty() {
            continue;
        }
        // bash: dòng "#1700000000" = giờ của lệnh NGAY SAU.
        if let Some(n) = l.strip_prefix('#').filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            ts = n.parse::<i64>().ok().map(|t| t * 1000);
            continue;
        }
        // zsh extended: ": 1700000000:0;lệnh"
        if let Some(rest) = l.strip_prefix(": ") {
            if let Some((meta, cmd)) = rest.split_once(';') {
                let t = meta.split(':').next().and_then(|x| x.trim().parse::<i64>().ok()).map(|t| t * 1000);
                if !cmd.trim().is_empty() {
                    v.push(ShellHistLine { cmd: cmd.trim().to_string(), ts: t });
                }
                ts = None;
                continue;
            }
        }
        v.push(ShellHistLine { cmd: l.to_string(), ts: ts.take() });
    }
    v.reverse();
    v
}

#[tauri::command]
pub async fn ssh_docker_ps(cfg: ConnectCfg) -> Result<Vec<DockerContainer>, String> {
    let out = tauri::async_runtime::spawn_blocking(move || {
        ssh_run_once(&cfg, &with_docker_sudo(DOCKER_PS_FMT), std::time::Duration::from_secs(20), 4_000_000)
    })
    .await
    .map_err(|e| e.to_string())??;
    parse_docker_ps(&out)
}

/// Xoá (dừng + gỡ) một container — dùng cho container mồ côi (Swarm đã bỏ task nhưng container vẫn chạy).
/// `docker rm -f <id>`; id phải là hex (id đầy đủ hoặc rút gọn) để không ghép được gì khác vào lệnh.
#[tauri::command]
pub async fn ssh_docker_rm(cfg: ConnectCfg, id: String) -> Result<(), String> {
    let id = id.trim().to_string();
    if id.len() < 12 || id.len() > 64 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Container id không hợp lệ".into());
    }
    let cmd = format!("docker rm -f {id} 2>&1; echo __DS_RC__$?");
    let out = tauri::async_runtime::spawn_blocking(move || {
        ssh_run_once(&cfg, &with_docker_sudo(&cmd), std::time::Duration::from_secs(60), 200_000)
    })
    .await
    .map_err(|e| e.to_string())??;
    if out.lines().any(|l| l.trim() == "__DS_RC__0") {
        return Ok(());
    }
    let msg: String = out
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with("__DS_RC__") && !l.contains(SUDO_PROMPT))
        .collect::<Vec<_>>()
        .join("\n");
    Err(if msg.is_empty() { "docker rm thất bại".into() } else { msg })
}

// ───────────── Duyệt file TRONG container Docker (qua `docker exec`, không phải sftp host) ─────────────

/// Trích dẫn POSIX cho shell từ xa: bọc single-quote, escape `'`.
fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Chạy một lệnh qua ssh (một-lần) — wrapper async cho `ssh_run_once`.
async fn ssh_run_cmd(cfg: ConnectCfg, command: String, secs: u64, max_bytes: usize) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        ssh_run_once(&cfg, &with_docker_sudo(&command), std::time::Duration::from_secs(secs), max_bytes)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Chặn `rm -rf` ở đường dẫn nguy hiểm: phải là đường dẫn tuyệt đối, ít nhất 2 cấp (`/a/b`), không có `..` / `~`.
/// (Thư mục cấp 1 như `/etc`, `/var`, `/home`… hay `/` không bao giờ xoá đệ quy từ app.)
fn rmrf_guard(path: &str) -> Result<(), String> {
    let p = path.trim();
    let segs: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    if !p.starts_with('/') || segs.len() < 2 || segs.iter().any(|s| *s == ".." || *s == "." || s.starts_with('~')) {
        return Err(format!("Không xoá đệ quy đường dẫn này: {p}"));
    }
    Ok(())
}

/// Xoá thư mục KÈM nội dung trên host (`rm -rf`) bằng một lệnh ssh một-lần — sftp.exe chỉ có `rmdir` cho thư mục rỗng
/// (thư mục còn file → "remote rmdir …: Failure"). Chạy bằng user SSH; không đủ quyền thì lỗi có "Permission denied" →
/// UI hỏi rồi thử lại bằng `ssh_sudo_fs` op `rmrf`.
#[tauri::command]
pub async fn ssh_fs_rmrf(cfg: ConnectCfg, path: String) -> Result<(), String> {
    rmrf_guard(&path)?;
    let cmd = format!("rm -rf -- {} 2>&1; echo __DS_RC__$?", shq(&path));
    let out = tauri::async_runtime::spawn_blocking(move || ssh_run_once(&cfg, &cmd, std::time::Duration::from_secs(120), 200_000))
        .await
        .map_err(|e| e.to_string())??;
    if out.lines().any(|l| l.trim() == "__DS_RC__0") {
        return Ok(());
    }
    let msg: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("__DS_RC__")).collect();
    // rm -rf in mỗi file không xoá được một dòng — giữ dòng đầu (đủ để thấy "Permission denied") + số dòng còn lại.
    Err(match msg.len() {
        0 => "Xoá thư mục thất bại.".to_string(),
        1 => msg[0].to_string(),
        n => format!("{} (+{} lỗi khác)", msg[0], n - 1),
    })
}

/// Thao tác file bằng **sudo** trên host — cho thư mục cần quyền root mà phiên SFTP (chạy bằng user SSH) không ghi được.
/// Một lệnh ssh một-lần: `sudo -p __DS_SUDO__: sh -c '…'`; dấu nhắc mật khẩu được `ssh_run_once` tự điền bằng mật khẩu SSH
/// đã lưu (keyring), sudo NOPASSWD thì không hỏi. `install`: chép file tạm (UI vừa đưa lên /tmp bằng SFTP) đè lên `to`
/// bằng `cp` — file đích đã có thì GIỮ owner/quyền — rồi xoá file tạm. `rmdir` chỉ xoá thư mục rỗng (như SFTP); `rmrf` xoá kèm nội dung (qua `rmrf_guard`).
#[tauri::command]
pub async fn ssh_sudo_fs(cfg: ConnectCfg, op: String, path: String, to: Option<String>) -> Result<(), String> {
    let p = shq(&path);
    let dest = || to.as_deref().map(shq).ok_or_else(|| "thiếu đường dẫn đích".to_string());
    let script = match op.as_str() {
        "touch" => format!("touch -- {p}"),
        "mkdir" => format!("mkdir -- {p}"),
        "rm" => format!("rm -f -- {p}"),
        "rmdir" => format!("rmdir -- {p}"),
        "rmrf" => {
            rmrf_guard(&path)?;
            format!("rm -rf -- {p}")
        }
        "rename" => format!("mv -- {p} {}", dest()?),
        "install" => format!("cp -- {p} {} && rm -f -- {p}", dest()?),
        o => return Err(format!("thao tác không hỗ trợ: {o}")),
    };
    let cmd = format!("sudo -p {SUDO_PROMPT} sh -c {} 2>&1", shq(&script));
    let out = tauri::async_runtime::spawn_blocking(move || ssh_run_once(&cfg, &cmd, std::time::Duration::from_secs(60), 100_000))
        .await
        .map_err(|e| e.to_string())??;
    let t = out.trim();
    if t.is_empty() {
        return Ok(());
    }
    let low = t.to_lowercase();
    if low.contains("sudo: command not found") || low.contains("sudo: not found") {
        return Err("Máy chủ không có sudo.".into());
    }
    if low.contains("is not in the sudoers") || low.contains("not allowed to execute") {
        return Err("User SSH không có quyền sudo trên máy này.".into());
    }
    Err(t.lines().last().unwrap_or(t).to_string())
}

/// Bắt các lỗi `docker exec` thường gặp từ output (trả thông báo gọn). None = không phải lỗi rõ ràng.
fn docker_exec_err(out: &str) -> Option<String> {
    let low = out.to_lowercase();
    if low.contains("no such container") || low.contains("is not running") {
        return Some("Container không tồn tại hoặc đã dừng.".into());
    }
    if low.contains("permission denied") && low.contains(".sock") {
        return Some("Không có quyền truy cập Docker (cần sudo/root).".into());
    }
    if low.contains("executable file not found") || low.contains("exec: ") && low.contains("not found") {
        return Some("Container thiếu lệnh cần thiết (ls/base64…) — có thể là image tối giản (distroless).".into());
    }
    if low.contains("cannot access") || low.contains("no such file or directory") {
        return Some("Không tìm thấy đường dẫn trong container.".into());
    }
    None
}

/// Liệt kê thư mục TRONG container: `docker exec <c> ls -la <path>`.
/// `tz`: chuỗi POSIX TZ của máy người dùng (vd `ICT-7`) để `ls` in giờ địa phương thay vì UTC của container.
#[tauri::command]
pub async fn docker_fs_list(cfg: ConnectCfg, container: String, path: String, tz: Option<String>) -> Result<Vec<crate::sftp::Entry>, String> {
    let tz_arg = match tz.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(z) => format!("-e TZ={} ", shq(z)),
        None => String::new(),
    };
    let cmd = format!("docker exec {}{} ls -la {} 2>&1", tz_arg, shq(&container), shq(&path));
    let out = ssh_run_cmd(cfg, cmd, 30, 4_000_000).await?;
    let entries = crate::sftp::parse_ls(&out);
    // Rỗng + có dấu hiệu lỗi → báo lỗi (phân biệt với thư mục rỗng thật).
    if entries.is_empty() {
        if let Some(e) = docker_exec_err(&out) {
            return Err(e);
        }
    }
    Ok(entries)
}

/// Thư mục làm việc mặc định (WORKDIR) của container.
#[tauri::command]
pub async fn docker_fs_home(cfg: ConnectCfg, container: String) -> Result<String, String> {
    let cmd = format!("docker exec {} pwd 2>/dev/null", shq(&container));
    let out = ssh_run_cmd(cfg, cmd, 15, 100_000).await?;
    let p = out.lines().map(|l| l.trim()).find(|l| l.starts_with('/')).unwrap_or("/");
    Ok(p.to_string())
}

/// Resolve lệnh cd trong container (neo theo cwd), trả path tuyệt đối hoặc lỗi nếu không vào được.
#[tauri::command]
pub async fn docker_fs_cd(cfg: ConnectCfg, container: String, cwd: String, arg: String) -> Result<String, String> {
    let inner = format!("cd {} 2>/dev/null; cd {} && pwd", shq(&cwd), shq(&arg));
    let cmd = format!("docker exec {} sh -c {} 2>&1", shq(&container), shq(&inner));
    let out = ssh_run_cmd(cfg, cmd, 15, 100_000).await?;
    match out.lines().map(|l| l.trim()).find(|l| l.starts_with('/')) {
        Some(p) => Ok(p.to_string()),
        None => Err("Không vào được thư mục.".into()),
    }
}

/// Preview một file trong container: lấy kích thước; nếu ≤ max thì base64 về rồi phân loại.
/// Base64 đi qua ConPTY an toàn (chỉ ký tự ASCII in được + xuống dòng) nên không bị méo như `cat`.
#[tauri::command]
pub async fn docker_fs_read(cfg: ConnectCfg, container: String, path: String, max: u64) -> Result<crate::sftp::Preview, String> {
    // Script: in "__SZ__<size>" rồi (nếu nhỏ) base64 nội dung.
    let inner = format!(
        "p={}; s=`wc -c < \"$p\" 2>/dev/null`; [ -z \"$s\" ] && {{ echo __DSERR__; exit 0; }}; echo \"__SZ__$s\"; [ \"$s\" -le {} ] && base64 \"$p\" 2>/dev/null",
        shq(&path), max
    );
    let cmd = format!("docker exec {} sh -c {} 2>&1", shq(&container), shq(&inner));
    // Cho phép tới ~ (max*4/3 + lề) byte base64.
    let cap = (max as usize).saturating_mul(2).max(4_000_000);
    let out = ssh_run_cmd(cfg, cmd, 60, cap).await?;
    if out.contains("__DSERR__") {
        return Err("Không đọc được file trong container (không tồn tại hoặc không có quyền).".into());
    }
    // Tìm dòng "__SZ__<n>".
    let size: u64 = out
        .lines()
        .find_map(|l| l.trim().strip_prefix("__SZ__").and_then(|n| n.trim().parse().ok()))
        .ok_or_else(|| {
            docker_exec_err(&out).unwrap_or_else(|| "Không đọc được kích thước file.".into())
        })?;
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    if size > max {
        return Ok(crate::sftp::preview_toolarge(size));
    }
    // Lấy phần base64 = mọi ký tự base64 sau dòng __SZ__.
    let after = out.split("__SZ__").nth(1).unwrap_or("");
    // Bỏ phần số kích thước ở đầu dòng đầu, rồi gom toàn bộ ký tự base64.
    let b64: String = after
        .chars()
        .skip_while(|c| c.is_ascii_digit())
        .filter(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/' || *c == '=')
        .collect();
    if b64.is_empty() {
        return Err("Container không có lệnh `base64` để đọc nội dung (image tối giản).".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| "Nội dung trả về không hợp lệ (base64 lỗi).".to_string())?;
    Ok(crate::sftp::classify(&bytes, &ext, max))
}

/// Tải một file trong container về máy (qua base64). Cap ~64MB để tránh ngốn RAM.
#[tauri::command]
pub async fn docker_fs_get(cfg: ConnectCfg, container: String, remote: String, local: String) -> Result<(), String> {
    const DL_MAX: u64 = 64 * 1024 * 1024;
    let inner = format!(
        "p={}; s=`wc -c < \"$p\" 2>/dev/null`; [ -z \"$s\" ] && {{ echo __DSERR__; exit 0; }}; [ \"$s\" -gt {} ] && {{ echo __DSBIG__; exit 0; }}; base64 \"$p\" 2>/dev/null",
        shq(&remote), DL_MAX
    );
    let cmd = format!("docker exec {} sh -c {} 2>&1", shq(&container), shq(&inner));
    let out = ssh_run_cmd(cfg, cmd, 180, 100_000_000).await?;
    if out.contains("__DSERR__") {
        return Err("Không đọc được file trong container.".into());
    }
    if out.contains("__DSBIG__") {
        return Err("File > 64MB — tải trong panel container chưa hỗ trợ (dùng terminal + docker cp).".into());
    }
    let b64: String = out
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '+' || *c == '/' || *c == '=')
        .collect();
    if b64.is_empty() {
        return Err("Container không có lệnh `base64`.".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| "base64 lỗi.".to_string())?;
    std::fs::write(&local, bytes).map_err(|e| e.to_string())
}

/// Tạo thư mục trong container.
#[tauri::command]
pub async fn docker_fs_mkdir(cfg: ConnectCfg, container: String, path: String) -> Result<(), String> {
    let cmd = format!("docker exec {} mkdir {} 2>&1", shq(&container), shq(&path));
    let out = ssh_run_cmd(cfg, cmd, 20, 100_000).await?;
    docker_op_result(&out)
}

/// Xoá file trong container.
#[tauri::command]
pub async fn docker_fs_rm(cfg: ConnectCfg, container: String, path: String) -> Result<(), String> {
    let cmd = format!("docker exec {} rm -f {} 2>&1", shq(&container), shq(&path));
    let out = ssh_run_cmd(cfg, cmd, 20, 100_000).await?;
    docker_op_result(&out)
}

/// Xoá thư mục (rỗng) trong container.
#[tauri::command]
pub async fn docker_fs_rmdir(cfg: ConnectCfg, container: String, path: String) -> Result<(), String> {
    let cmd = format!("docker exec {} rm -rf {} 2>&1", shq(&container), shq(&path));
    let out = ssh_run_cmd(cfg, cmd, 20, 100_000).await?;
    docker_op_result(&out)
}

/// Đổi tên / di chuyển trong container.
#[tauri::command]
pub async fn docker_fs_rename(cfg: ConnectCfg, container: String, from: String, to: String) -> Result<(), String> {
    let cmd = format!("docker exec {} mv {} {} 2>&1", shq(&container), shq(&from), shq(&to));
    let out = ssh_run_cmd(cfg, cmd, 20, 100_000).await?;
    docker_op_result(&out)
}

/// Tạo file rỗng trong container (`touch`).
#[tauri::command]
pub async fn docker_fs_touch(cfg: ConnectCfg, container: String, path: String) -> Result<(), String> {
    let cmd = format!("docker exec {} touch {} 2>&1", shq(&container), shq(&path));
    let out = ssh_run_cmd(cfg, cmd, 20, 100_000).await?;
    docker_op_result(&out)
}

/// Ghi đè nội dung file trong container (sửa từ preview). Nội dung đi dạng base64 theo từng khúc
/// (`printf … >> tmp` trong container — giới hạn độ dài dòng lệnh Windows ~32K), cuối cùng `base64 -d tmp > path`.
/// Dùng `cat >` để giữ owner/quyền của file gốc.
#[tauri::command]
pub async fn docker_fs_write(cfg: ConnectCfg, container: String, path: String, content: String) -> Result<(), String> {
    use base64::engine::general_purpose::STANDARD;
    let b64 = STANDARD.encode(content.as_bytes());
    let tmp = format!("/tmp/.ds-edit-{}", std::process::id());
    const CHUNK: usize = 12_000;
    let chunks: Vec<&str> = if b64.is_empty() { vec![""] } else { b64.as_bytes().chunks(CHUNK).map(|c| std::str::from_utf8(c).unwrap_or("")).collect() };
    for (i, c) in chunks.iter().enumerate() {
        let redir = if i == 0 { ">" } else { ">>" };
        let script = format!("printf %s '{c}' {redir} {}", shq(&tmp));
        let cmd = format!("docker exec {} sh -c {} 2>&1", shq(&container), shq(&script));
        let out = ssh_run_cmd(cfg.clone(), cmd, 30, 100_000).await?;
        docker_op_result(&out)?;
    }
    let script = format!("base64 -d {t} > {t}.d && cat {t}.d > {p}; r=$?; rm -f {t} {t}.d; exit $r", t = shq(&tmp), p = shq(&path));
    let cmd = format!("docker exec {} sh -c {} 2>&1", shq(&container), shq(&script));
    let out = ssh_run_cmd(cfg, cmd, 30, 100_000).await?;
    docker_op_result(&out)
}

/// Thao tác file không output = thành công; có output lỗi = trả lỗi.
fn docker_op_result(out: &str) -> Result<(), String> {
    let t = out.trim();
    if t.is_empty() {
        return Ok(());
    }
    Err(docker_exec_err(out).unwrap_or_else(|| t.lines().next().unwrap_or("Lỗi").to_string()))
}

#[cfg(all(test, windows))]
mod ppk_tests {
    use super::*;
    use std::process::Command;

    /// Convert file .ppk ở biến môi trường DS_TEST_PPK rồi kiểm tra ssh-keygen đọc được key kết quả.
    /// (Không hardcode đường dẫn/khoá của ai; bỏ qua nếu không đặt biến.)
    #[test]
    fn convert_real_ppk() {
        let Ok(path) = std::env::var("DS_TEST_PPK") else { return };
        let text = std::fs::read_to_string(&path).expect("đọc .ppk");
        let pem = convert_ppk_to_openssh(&text).expect("convert .ppk");
        let out = std::env::temp_dir().join("ds_ppk_test.key");
        std::fs::write(&out, pem).unwrap();
        // ssh-keygen -y đọc private key và in public key — chạy được = cấu trúc key hợp lệ.
        let o = Command::new("ssh-keygen").args(["-y", "-f", out.to_str().unwrap()]).output().expect("ssh-keygen");
        let stdout = String::from_utf8_lossy(&o.stdout);
        let stderr = String::from_utf8_lossy(&o.stderr);
        let _ = std::fs::remove_file(&out);
        assert!(o.status.success() && stdout.starts_with("ecdsa") || stdout.starts_with("ssh-"),
            "ssh-keygen từ chối key đã convert:\nSTDOUT: {stdout}\nSTDERR: {stderr}");
    }
}

#[cfg(test)]
mod jump_tests {
    use super::*;

    #[test]
    fn prompt_user_host_parsing() {
        assert_eq!(prompt_user_host("ubuntu@10.64.4.10's password: "), Some(("ubuntu".into(), "10.64.4.10".into())));
        assert_eq!(prompt_user_host("\r\nroot@db-01's password:"), Some(("root".into(), "db-01".into())));
        assert_eq!(prompt_user_host("password:"), None);
    }

    #[test]
    fn jump_then_target_order_and_prompt_selection() {
        let s = PwState::new("root@10.0.0.5:22".into(), Some("target-pw".into()))
            .with_jump("ubuntu@10.64.4.10:22".into(), None);
        // Jump host xác thực TRƯỚC → bộ đang xử lý là jump.
        assert_eq!(s.key, "ubuntu@10.64.4.10:22");
        assert_eq!(s.saved, None);
        assert_eq!(s.cred_for_prompt("ubuntu@10.64.4.10's password:"), Some(0));
        assert_eq!(s.cred_for_prompt("root@10.0.0.5's password:"), Some(1));
        assert_eq!(s.cred_for_prompt("someone@else's password:"), None);
    }

    #[test]
    fn switching_credentials_keeps_each_saved_password() {
        let mut s = PwState::new("root@t:22".into(), Some("T".into())).with_jump("u@j:2222".into(), Some("J".into()));
        assert_eq!(s.saved.as_deref(), Some("J"));
        s.switch_to(1);
        assert_eq!((s.key.as_str(), s.saved.as_deref()), ("root@t:22", Some("T")));
        s.set_saved(Some("T2".into()));
        s.switch_to(0);
        assert_eq!(s.saved.as_deref(), Some("J"));
        s.switch_to(1);
        assert_eq!(s.saved.as_deref(), Some("T2"));
    }

    #[test]
    fn jump_args_without_key_uses_plain_proxyjump() {
        let j = JumpCfg { host: "bastion".into(), port: 2222, user: "ops".into(), key_path: None };
        assert_eq!(jump_args(&j).unwrap(), vec!["-J".to_string(), "ops@bastion:2222".to_string()]);
    }
}

#[cfg(test)]
mod cmd_history_tests {
    use super::{after_prompt, parse_shell_history};

    #[test]
    fn prompt_split() {
        assert_eq!(after_prompt("root@s1:~# ls -la"), Some("ls -la"));
        assert_eq!(after_prompt("ubuntu@ip-10-0-1-1:/var/log$ tail -f syslog"), Some("tail -f syslog"));
        assert_eq!(after_prompt("user@mac ~ % git status"), Some("git status"));
        assert_eq!(after_prompt("mysql> select 1;"), Some("select 1;"));
        // ">" trong lệnh không cắt nhầm: lấy dấu nhắc xuất hiện sớm nhất
        assert_eq!(after_prompt("root@s1:~# echo a > b.txt"), Some("echo a > b.txt"));
        assert_eq!(after_prompt("  some vim text without prompt"), None);
    }

    #[test]
    fn screen_text_cursor_forward() {
        // ConPTY vẽ dấu cách sau dấu nhắc bằng ESC[C → vẫn nhận ra dấu nhắc.
        let t = super::screen_text("admin@devbox:~$\x1b[Cecho \x1b[32mhi\x1b[0m\x1b[3Cx");
        assert_eq!(t, "admin@devbox:~$ echo hi   x");
        assert_eq!(after_prompt(&t), Some("echo hi   x"));
    }

    #[test]
    fn server_history() {
        let out = "Warning: Permanently added 'x' (ED25519)\r\nroot@x's password: \r\n__DS_HIST_BEGIN__\r\nls\r\n#1700000000\r\ncd /etc\r\nls\r\n: 1700000001:0;git pull\r\n";
        let h = |c: &str, ts: Option<i64>| super::ShellHistLine { cmd: c.into(), ts };
        // Mỗi lần chạy một mục (không gộp "ls"), mới nhất trước, giờ của bash (#epoch) / zsh gắn đúng lệnh.
        assert_eq!(
            parse_shell_history(out),
            vec![h("git pull", Some(1_700_000_001_000)), h("ls", None), h("cd /etc", Some(1_700_000_000_000)), h("ls", None)]
        );
    }
}

#[cfg(test)]
mod docker_ps_tests {
    use super::*;
    #[test]
    fn labels_to_service() {
        let out = "motd\r\n\
            aaa111<%DS%>shop-crm-1<%DS%>crm:1<%DS%>Up 2 days<%DS%><%DS%><%DS%>crm<%DS%>shop<%DS%>2026-11-26 10:00:00 +0700 +07<%DS%><%DS%>\r\n\
            ccc333<%DS%>redis<%DS%>redis:7<%DS%>Up 5 days<%DS%><%DS%><no value><%DS%><no value><%DS%><no value>\r\n\
            ddd444<%DS%>old<%DS%>img<%DS%>Up<%DS%>\r\n";
        let v = parse_docker_ps(out).unwrap();
        let s: Vec<(String, String)> = v.iter().map(|c| (c.service.clone(), c.project.clone())).collect();
        assert_eq!(s, vec![("crm".into(), "shop".into()), ("".into(), "".into()), ("".into(), "".into())]);
        assert!(v.iter().all(|c| c.swarm_desired.is_empty() && c.slot.is_none()));
    }
    #[test]
    fn swarm_orphan_from_manager() {
        // Giống thật: task wpof… Swarm đã đánh failed (desired Shutdown) nhưng container vẫn chạy; zbyr… là task đang chạy.
        let out = "\
            0a1b<%DS%>stag-crm_crm-app.1.wpof<%DS%>sha256:1e8a<%DS%>Up 5 days<%DS%>5000/tcp<%DS%>stag-crm_crm-app<%DS%><%DS%><%DS%>2026-11-23 10:51:00 +0700 +07<%DS%>wpof<%DS%>stag-crm_crm-app.1.wpof\r\n\
            0c2d<%DS%>stag-crm_crm-app.1.zbyr<%DS%>reg/crm-app:8.0<%DS%>Up 23 hours<%DS%>5000/tcp<%DS%>stag-crm_crm-app<%DS%><%DS%><%DS%>2026-11-27 11:06:35 +0700 +07<%DS%>zbyr<%DS%>stag-crm_crm-app.1.zbyr\r\n\
            0e3f<%DS%>stag-crm_crm-service.1.zzd4<%DS%>hddt:latest<%DS%>Up 1 hour<%DS%><%DS%>stag-crm_crm-service<%DS%><%DS%><%DS%>2026-11-28 09:00:00 +0700 +07<%DS%>zzd4<%DS%>stag-crm_crm-service.1.zzd4\r\n\
            __DS_TASKS__\r\n\
            wpof<%DS%>Shutdown<%DS%>Failed 5 days ago<%DS%>task: non-zero exit (137)\r\n\
            zbyr<%DS%>Running<%DS%>Running 23 hours ago<%DS%>\r\n";
        let v = parse_docker_ps(out).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].slot, v[0].swarm_desired.as_str(), v[0].swarm_current.as_str()), (Some(1), "Shutdown", "Failed 5 days ago"));
        assert_eq!(v[0].swarm_error, "task: non-zero exit (137)");
        assert_eq!((v[1].slot, v[1].swarm_desired.as_str()), (Some(1), "Running"));
        // task không còn trong danh sách của Swarm → missing
        assert_eq!(v[2].swarm_desired, "missing");
    }
}

#[cfg(test)]
mod conpty_osc_probe {
    /// Thử: chuỗi OSC 633 do chương trình in ra có đi qua ConPTY tới phía đọc không (shell integration kiểu VS Code).
    #[test]
    fn osc_passes() {
        if std::env::var("DS_TEST_CONPTY").is_err() {
            return;
        }
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        use std::io::Read;
        let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 100, pixel_width: 0, pixel_height: 0 }).unwrap();
        let mut cmd = CommandBuilder::new("powershell");
        cmd.args(["-NoProfile", "-Command", "[Console]::Out.Write([char]27+']633;DS;123;1700000000;0;ls -la'+[char]7); Write-Output 'xong'"]);
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut r = pair.master.try_clone_reader().unwrap();
        let mut all = Vec::new();
        let t0 = std::time::Instant::now();
        let mut buf = [0u8; 4096];
        while t0.elapsed().as_secs() < 8 {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    all.extend_from_slice(&buf[..n]);
                    if String::from_utf8_lossy(&all).contains("xong") {
                        break;
                    }
                }
            }
        }
        let _ = child.kill();
        println!("{:?}", String::from_utf8_lossy(&all));
        println!("OSC qua được: {}", String::from_utf8_lossy(&all).contains("633;DS;123"));
    }
}

#[cfg(test)]
mod rmrf_tests {
    use super::rmrf_guard;
    #[test]
    fn guard() {
        for ok in ["/storage/vm/vpn-users/thangbn", "/home/u/x", "/a/b/"] {
            assert!(rmrf_guard(ok).is_ok(), "{ok}");
        }
        for bad in ["/", "", "/etc", "/home/", "relative/a/b", "/a/../b", "/a/./b", "~/x/y", "/home/~u"] {
            assert!(rmrf_guard(bad).is_err(), "{bad}");
        }
    }
}
