//! Lịch sử lệnh SSH lấy từ CHÍNH shell (kiểu "shell integration" của VS Code) thay vì đoán theo phím gõ.
//!
//! Đoán theo phím (dòng đã gõ / dòng trên màn hình lúc Enter) sai khi dùng Tab, ↑, Ctrl+R, lệnh dài xuống dòng, dấu
//! nhắc lạ… và không có giờ chạy thật. Giờ: thấy dấu nhắc đầu tiên sau khi đăng nhập → gửi MỘT dòng khởi tạo (bash):
//! gắn hàm vào `PROMPT_COMMAND`, mỗi dấu nhắc in chuỗi OSC ẩn:
//! - `ESC ] 633;DS;<mã thoát>;<epoch>;<lệnh base64> BEL` — mục `history` MỚI (đúng như lệnh `history` in, giờ bắt
//!   đầu chạy do bash ghi, đã qua Tab / ↑ / mở rộng `!!`);
//! - `ESC ] 633;DSP BEL` — dấu nhắc mà không có mục mới (Enter trống, Ctrl+C, lệnh bị bỏ do ignorespace/ignoredups).
//! ConPTY (Windows 10) cho OSC đi qua nguyên vẹn (đã thử); Rust lọc các chuỗi này khỏi luồng gửi xterm.
//! Dòng khởi tạo: bắt đầu bằng dấu cách (ignorespace), tự xoá khỏi `history` nếu vẫn bị ghi, rồi tự xoá khỏi màn hình
//! (lùi con trỏ đúng số dòng đã chiếm theo `$COLUMNS`).
//! Server chưa đặt `HISTTIMEFORMAT` → hook đặt nó RỖNG: bash chỉ ghi dòng `#<epoch>` vào ~/.bash_history khi biến này
//! được đặt (kể cả rỗng), còn lệnh `history` chỉ in giờ khi biến khác rỗng → tab "Lịch sử trên server" có giờ cho
//! các phiên mở từ app mà người dùng không thấy gì khác. Lệnh ghi trước đó (không có `#epoch`) không lấy lại được giờ. Chỉ bash; shell khác (zsh, sh, container) → vẫn đoán như cũ.

use base64::Engine;

/// Mốc trong dòng khởi tạo (để hook nhận ra và xoá dòng đó khỏi history; Rust bỏ mục chứa mốc).
pub const INIT_MARK: &str = "__DS_INIT";

/// Hàm bash gắn vào PROMPT_COMMAND (gửi đi dạng base64 nên không lo dấu nháy / `!` bị readline mở rộng).
const BASH_HOOK: &str = r#"if [ -n "$BASH_VERSION" ] && [ -z "$__ds_on" ]; then
__ds_on=1
__ds_h() {
  local e=$? l n t c
  l=$(HISTTIMEFORMAT='%s ' builtin history 1)
  l=${l#"${l%%[![:space:]]*}"}
  n=${l%%[[:space:]]*}
  if [ -n "$n" ] && [ "$n" != "$__ds_n" ]; then
    __ds_n=$n
    l=${l#"$n"}; l=${l#"${l%%[![:space:]]*}"}
    t=${l%%[[:space:]]*}; c=${l#"$t"}; c=${c#[[:space:]]}
    printf '\033]633;DS;%s;%s;%s\007' "$e" "$t" "$(printf '%s' "$c" | base64 | tr -d '\r\n')"
  else
    printf '\033]633;DSP\007'
  fi
  return $e
}
case "$(builtin history 1)" in *__DS_INIT*) builtin history -d "$(builtin history 1 | awk '{print $1}')" 2>/dev/null;; esac
__ds_n=$(builtin history 1 | awk '{print $1}')
[ -z "${HISTTIMEFORMAT+x}" ] && HISTTIMEFORMAT=
PROMPT_COMMAND="__ds_h${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
printf '\033]633;DSREADY\007'
fi
"#;

/// Dòng gõ vào shell để gắn hook (kèm `\r`). `prompt_len`: số ký tự dấu nhắc đang hiện trên dòng (để tính số dòng
/// màn hình mà dấu nhắc + dòng này chiếm, rồi xoá chúng — shell tự in dấu nhắc mới ngay chỗ cũ).
pub fn init_line(prompt_len: usize) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(BASH_HOOK);
    let make = |total: usize| {
        format!(
            " : {INIT_MARK};eval \"$(echo {b64}|base64 -d 2>/dev/null)\";printf '\\033[%dA\\r\\033[J' $((({total}+${{COLUMNS:-80}}-1)/${{COLUMNS:-80}}))"
        )
    };
    // Độ dài dòng phụ thuộc chính số `total` trong nó → lặp tới khi ổn định.
    let mut total = prompt_len + make(0).chars().count();
    for _ in 0..3 {
        let t = prompt_len + make(total).chars().count();
        if t == total {
            break;
        }
        total = t;
    }
    format!("{}\r", make(total))
}

/// Một sự kiện hook đọc được từ output.
#[derive(Debug, PartialEq)]
pub enum HookEv {
    /// Hook đã gắn xong.
    Ready,
    /// Dấu nhắc không kèm mục history mới.
    Prompt,
    /// Mục history mới: lệnh, giờ bắt đầu (giây epoch, None nếu bash không có), mã thoát.
    Cmd { cmd: String, ts: Option<i64>, code: Option<i32> },
}

/// Tách chuỗi `ESC ] 633;DS… BEL` khỏi luồng output (có thể bị cắt ngang giữa hai lần đọc).
#[derive(Default)]
pub struct OscSplit {
    carry: Vec<u8>,
}

const OSC_HEAD: &[u8] = b"\x1b]633;DS";

impl OscSplit {
    /// Trả (byte gửi tiếp cho terminal, các sự kiện hook).
    pub fn feed(&mut self, data: &[u8]) -> (Vec<u8>, Vec<HookEv>) {
        let mut buf = std::mem::take(&mut self.carry);
        buf.extend_from_slice(data);
        let mut out = Vec::with_capacity(buf.len());
        let mut evs = Vec::new();
        let mut i = 0;
        while i < buf.len() {
            if buf[i] == 0x1b {
                let rest = &buf[i..];
                if rest.len() < OSC_HEAD.len() {
                    // Có thể là đầu một chuỗi OSC bị cắt → giữ lại chờ lần đọc sau.
                    if OSC_HEAD.starts_with(rest) {
                        self.carry = rest.to_vec();
                        return (out, evs);
                    }
                } else if rest.starts_with(OSC_HEAD) {
                    match rest.iter().position(|&b| b == 0x07) {
                        Some(end) => {
                            if let Some(ev) = parse(&rest[OSC_HEAD.len()..end]) {
                                evs.push(ev);
                            }
                            i += end + 1;
                            continue;
                        }
                        None if rest.len() < 65536 => {
                            self.carry = rest.to_vec();
                            return (out, evs);
                        }
                        None => {} // quá dài mà không kết thúc → coi như byte thường
                    }
                }
            }
            out.push(buf[i]);
            i += 1;
        }
        (out, evs)
    }
}

/// Phần sau `633;DS`: `READY` | `P` | `;<mã>;<epoch>;<base64>`.
fn parse(p: &[u8]) -> Option<HookEv> {
    let s = std::str::from_utf8(p).ok()?;
    match s {
        "READY" => return Some(HookEv::Ready),
        "P" => return Some(HookEv::Prompt),
        _ => {}
    }
    let mut it = s.strip_prefix(';')?.splitn(3, ';');
    let code = it.next()?.parse::<i32>().ok();
    let ts = it.next()?.parse::<i64>().ok().filter(|t| *t > 0);
    let raw = base64::engine::general_purpose::STANDARD.decode(it.next()?.trim()).ok()?;
    let cmd = String::from_utf8_lossy(&raw).trim().to_string();
    if cmd.is_empty() || cmd.contains(INIT_MARK) {
        return Some(HookEv::Prompt);
    }
    Some(HookEv::Cmd { cmd, ts, code })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osc(s: &str) -> Vec<u8> {
        let mut v = b"\x1b]633;DS".to_vec();
        v.extend_from_slice(s.as_bytes());
        v.push(0x07);
        v
    }

    #[test]
    fn split_and_parse() {
        let b64 = base64::engine::general_purpose::STANDARD.encode("ls -la | grep x");
        let mut data = b"abc".to_vec();
        data.extend(osc(&format!(";0;1700000000;{b64}")));
        data.extend(b"user@h:~$ ");
        let mut s = OscSplit::default();
        // Cắt ngang chuỗi OSC giữa hai lần đọc.
        let (a, e1) = s.feed(&data[..10]);
        let (b, e2) = s.feed(&data[10..]);
        assert_eq!([a, b].concat(), b"abcuser@h:~$ ");
        assert!(e1.is_empty());
        assert_eq!(e2, vec![HookEv::Cmd { cmd: "ls -la | grep x".into(), ts: Some(1_700_000_000), code: Some(0) }]);
        let (o, e) = s.feed(&[osc("P"), osc("READY"), b"x".to_vec()].concat());
        assert_eq!(o, b"x");
        assert_eq!(e, vec![HookEv::Prompt, HookEv::Ready]);
        // Giờ "??" (bash không có), mục là chính dòng khởi tạo → coi như dấu nhắc thường.
        let init = base64::engine::general_purpose::STANDARD.encode(format!(" : {INIT_MARK};eval x"));
        let (_, e) = s.feed(&[osc(";1;??;bHM="), osc(&format!(";0;1;{init}"))].concat());
        assert_eq!(e, vec![HookEv::Cmd { cmd: "ls".into(), ts: None, code: Some(1) }, HookEv::Prompt]);
        // ESC thường (màu) đi qua nguyên vẹn.
        assert_eq!(s.feed(b"\x1b[31mred\x1b[0m").0, b"\x1b[31mred\x1b[0m");
    }

    #[test]
    fn init_line_shape() {
        let l = init_line(12);
        assert!(l.starts_with(" : __DS_INIT;eval"));
        assert!(l.ends_with('\r'));
        assert!(!l.contains('!'), "readline sẽ mở rộng !");
        // Số tổng trong dòng = độ dài dấu nhắc + độ dài dòng (không tính \r).
        let total: usize = l.split("$(((").nth(1).unwrap().split('+').next().unwrap().parse().unwrap();
        assert_eq!(total, 12 + l.trim_end_matches('\r').chars().count());
    }

    /// `DS_TEST_BASH=<bash.exe>` — chạy bash THẬT trong ConPTY: gắn hook, gõ lệnh (có Tab, ↑, lệnh bỏ qua do
    /// ignorespace), so với `history` của chính bash.
    #[test]
    fn real_bash() {
        let Ok(bash) = std::env::var("DS_TEST_BASH") else { return };
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        use std::io::{Read, Write};
        let pair = native_pty_system().openpty(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 }).unwrap();
        let mut cmd = CommandBuilder::new(bash);
        cmd.args(["--norc", "--noprofile", "-i"]);
        cmd.env("PS1", "u@h:\\w$ ");
        cmd.env("HISTCONTROL", "ignorespace");
        // History tạm riêng — KHÔNG đụng ~/.bash_history thật của máy.
        let hf = std::env::temp_dir().join(format!("ds-hook-test-{}.hist", std::process::id()));
        let _ = std::fs::write(&hf, "");
        cmd.env("HISTFILE", hf.to_string_lossy().to_string());
        cmd.env("TERM", "xterm-256color");
        // Công cụ msys (base64, tr, awk) của Git for Windows — server Linux thật luôn có sẵn.
        let bin = std::path::Path::new(&std::env::var("DS_TEST_BASH").unwrap()).parent().unwrap().to_string_lossy().to_string();
        cmd.env("PATH", format!("{bin};{}", std::env::var("PATH").unwrap_or_default()));
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut r = pair.master.try_clone_reader().unwrap();
        let mut w = pair.master.take_writer().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut b = [0u8; 8192];
            while let Ok(n) = r.read(&mut b) {
                if n == 0 || tx.send(b[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut split = OscSplit::default();
        let mut shown = Vec::new();
        let mut evs = Vec::new();
        let mut pump = |ms: u64, shown: &mut Vec<u8>, evs: &mut Vec<HookEv>| {
            let t0 = std::time::Instant::now();
            while t0.elapsed().as_millis() < ms as u128 {
                if let Ok(d) = rx.recv_timeout(std::time::Duration::from_millis(50)) {
                    let (o, e) = split.feed(&d);
                    shown.extend(o);
                    evs.extend(e);
                }
            }
        };
        pump(1500, &mut shown, &mut evs);
        w.write_all(init_line(7).as_bytes()).unwrap();
        pump(1500, &mut shown, &mut evs);
        for line in ["echo one\r", "ech\to two\r", " echo secret\r", "\x1b[A\r", "\r", "false\r", "history\r"] {
            w.write_all(line.as_bytes()).unwrap();
            pump(700, &mut shown, &mut evs);
        }
        let _ = child.kill();
        let text = crate::sftp::strip_ansi(&String::from_utf8_lossy(&shown));
        println!("--- màn hình ---\n{text}\n--- sự kiện ---");
        for e in &evs {
            println!("{e:?}");
        }
        assert!(evs.contains(&HookEv::Ready), "hook không gắn được");
        let cmds: Vec<&str> = evs.iter().filter_map(|e| if let HookEv::Cmd { cmd, .. } = e { Some(cmd.as_str()) } else { None }).collect();
        // Đáp án = output lệnh `history` của chính bash ("  N  lệnh"), lấy phần sau dòng gõ `history` cuối.
        let after = &text[text.rfind("$ history").expect("không thấy lệnh history") + 9..];
        let truth: Vec<String> = after
            .lines()
            .filter_map(|l| {
                let l = l.trim_start();
                let (n, rest) = l.split_once(char::is_whitespace)?;
                n.chars().all(|c| c.is_ascii_digit()).then(|| rest.trim().to_string())
            })
            .collect();
        println!("history của bash: {truth:?}");
        assert_eq!(cmds, truth.iter().map(String::as_str).collect::<Vec<_>>(), "lệnh bắt được khác `history`");
        assert!(!truth.iter().any(|c| c.contains("__DS_INIT")), "dòng khởi tạo còn trong history");
        assert!(!cmds.contains(&"echo secret"), "lệnh bắt đầu bằng dấu cách không được ghi (ignorespace)");
        assert!(evs.iter().any(|e| matches!(e, HookEv::Cmd { cmd, code: Some(1), ts: Some(_) } if cmd == "false")));
    }
}

