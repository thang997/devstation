//! Nhận dạng giọng nói bằng **Whisper** — hai cách, cùng kiểu kết quả (câu + mốc thời gian):
//!
//! - **Trên máy** (`stt_whisper_local`): whisper.cpp (`whisper-cli.exe`, MIT) + mô hình large-v3-turbo q5_0, tải lần
//!   đầu qua hệ thống gói của `stt.rs` (gói `whisper` + `whisper-turbo`, kiểm SHA-256). Offline, chính xác hơn Vosk
//!   rất nhiều (cả giọng hát lẫn nhạc, tiếng Nhật), nhưng chỉ có CPU thì chậm (~3,4× thời gian thật trên Ryzen 5 2400G).
//! - **Qua API** (`stt_whisper_cloud`): `POST <base>/audio/transcriptions` chuẩn OpenAI (Groq `whisper-large-v3-turbo`)
//!   bằng key AI ở Settings. Âm thanh được GỬI lên dịch vụ đó. Bài 5 phút ~1s. Âm thanh nén mp3 32 kbps mono, cắt khúc
//!   20 phút (giới hạn file 25 MB của Groq miễn phí).
//!
//! Kết quả là các đoạn (segment) Whisper tự chia — thường là một câu; UI chia tiếp đoạn quá dài (`splitLongCues`).

use serde::Serialize;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::Manager;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Clone, Debug)]
pub struct Seg {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Serialize, Clone)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WEvent {
    Progress { ratio: f64 },
}

fn command(exe: &Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Chạy ffmpeg tới khi xong (huỷ được). Lỗi → dòng cuối stderr.
fn ffmpeg(args: &[String], cancel: &AtomicBool) -> Result<(), String> {
    let ff = crate::media::ffmpeg_path().ok_or("__NEED_FFMPEG__")?;
    let mut child = command(&ff)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Không chạy được ffmpeg: {e}"))?;
    crate::procjob::adopt(Some(child.id()));
    let mut err = child.stderr.take();
    let th = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = std::io::Read::read_to_end(e, &mut b);
        }
        String::from_utf8_lossy(&b).trim().to_string()
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("__CANCELLED__".into());
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            let msg = th.join().unwrap_or_default();
            return if st.success() { Ok(()) } else { Err(msg.lines().last().unwrap_or("ffmpeg lỗi").to_string()) };
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Thư mục tạm riêng của một lượt (xoá khi xong).
fn work_dir(tag: &str) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let d = crate::media::temp_dir().join(format!("{tag}-{stamp:x}"));
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

// ───────────────────────── trên máy (whisper.cpp) ─────────────────────────

#[tauri::command]
pub async fn stt_whisper_local(window: tauri::Window, id: String, input: String, lang: String, duration: Option<f64>, on_event: Channel<WEvent>) -> Result<Vec<Seg>, String> {
    let cancel = crate::stt::job_start(&id);
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Stt, &id);
    let res = tauri::async_runtime::spawn_blocking(move || run_local(&input, &lang, duration, &cancel, &on_event)).await.map_err(|e| e.to_string()).and_then(|r| r);
    crate::stt::job_end(&id);
    res
}

fn run_local(input: &str, lang: &str, _duration: Option<f64>, cancel: &Arc<AtomicBool>, ev: &Channel<WEvent>) -> Result<Vec<Seg>, String> {
    let (exe, model) = crate::stt::whisper_paths().ok_or("__NEED_WHISPER__")?;
    let dir = work_dir("whisper")?;
    let res = (|| {
        let wav = dir.join("audio.wav");
        ffmpeg(&["-i".into(), input.into(), "-vn".into(), "-ac".into(), "1".into(), "-ar".into(), "16000".into(), wav.to_string_lossy().into_owned()], cancel)?;
        let out_base = dir.join("out");
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).to_string();
        // Giải mã tham lam (beam 1): nhanh hơn beam search mặc định (5) nhiều, chất lượng gần như nhau với turbo.
        let mut child = command(&exe)
            .args(["-m", &model.to_string_lossy(), "-f", &wav.to_string_lossy(), "-l", lang, "-t", &threads, "-bs", "1", "-bo", "1", "-oj", "-pp", "-of", &out_base.to_string_lossy()])
            .current_dir(exe.parent().unwrap_or(Path::new(".")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("Không chạy được whisper-cli: {e}"))?;
        crate::procjob::adopt(Some(child.id()));
        // Tiến trình: "whisper_print_progress_callback: progress =  25%" trên stderr. Giữ vài dòng cuối để báo lỗi.
        let err = child.stderr.take().ok_or("whisper: không có stderr")?;
        let ev2 = ev.clone();
        let th = std::thread::spawn(move || {
            let mut tail: Vec<String> = Vec::new();
            for line in BufReader::new(err).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&line).trim().to_string();
                if let Some(p) = l.split("progress =").nth(1).and_then(|x| x.trim().trim_end_matches('%').trim().parse::<f64>().ok()) {
                    let _ = ev2.send(WEvent::Progress { ratio: (p / 100.0).min(0.99) });
                } else if !l.is_empty() {
                    tail.push(l);
                    if tail.len() > 8 {
                        tail.remove(0);
                    }
                }
            }
            tail.join("\n")
        });
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("__CANCELLED__".to_string());
            }
            if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
                break st;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let tail = th.join().unwrap_or_default();
        let json = out_base.with_extension("json");
        if !status.success() || !json.is_file() {
            return Err(format!("whisper-cli lỗi: {}", tail.lines().last().unwrap_or("")));
        }
        let text = std::fs::read(&json).map_err(|e| e.to_string())?;
        parse_local(&String::from_utf8_lossy(&text))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    res
}

/// JSON của `whisper-cli -oj`: `transcription[] { offsets {from,to} (ms), text }`.
fn parse_local(s: &str) -> Result<Vec<Seg>, String> {
    let v: serde_json::Value = serde_json::from_str(s).map_err(|e| format!("whisper: JSON lạ: {e}"))?;
    let arr = v["transcription"].as_array().ok_or("whisper: thiếu transcription")?;
    Ok(arr
        .iter()
        .filter_map(|t| {
            let text = t["text"].as_str()?.trim().to_string();
            let from = t["offsets"]["from"].as_f64()? / 1000.0;
            let to = t["offsets"]["to"].as_f64()? / 1000.0;
            (!text.is_empty() && !is_noise(&text)).then_some(Seg { start: from, end: to.max(from + 0.3), text })
        })
        .collect())
}

/// Câu Whisper hay "bịa" ở đoạn chỉ có nhạc / im lặng, và nhãn không phải lời.
fn is_noise(t: &str) -> bool {
    let l = t.to_lowercase();
    let only_marks = t.chars().all(|c| !c.is_alphanumeric());
    only_marks
        || (l.starts_with('[') && l.ends_with(']'))
        || (l.starts_with('(') && l.ends_with(')'))
        || ["ご視聴ありがとうございました", "チャンネル登録", "thanks for watching", "thank you for watching", "subtitles by"].iter().any(|x| l.contains(x))
}

// ───────────────────────── qua API (Groq…) ─────────────────────────

/// Độ dài mỗi khúc gửi đi (giây): mp3 32 kbps × 20 phút ≈ 4,8 MB < 25 MB.
const CHUNK_S: u64 = 1200;

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn stt_whisper_cloud(
    window: tauri::Window,
    id: String,
    entry: String,
    base_url: String,
    model: Option<String>,
    input: String,
    lang: String,
    on_event: Channel<WEvent>,
) -> Result<Vec<Seg>, String> {
    let key = crate::aikeys::key_of(&entry).ok_or("__NO_KEY__")?;
    let base = crate::aikeys::check_base(&base_url)?;
    let model = model.filter(|m| !m.trim().is_empty()).unwrap_or_else(|| "whisper-large-v3-turbo".into());
    let cancel = crate::stt::job_start(&id);
    crate::owners::track(window.app_handle(), window.label(), crate::owners::Kind::Stt, &id);
    let res = async {
        let dir = work_dir("whisper-api")?;
        let r = async {
            // 1. Tách âm thanh thành các khúc mp3.
            let pattern = dir.join("c%03d.mp3").to_string_lossy().into_owned();
            let c2 = cancel.clone();
            let inp = input.clone();
            tauri::async_runtime::spawn_blocking(move || {
                ffmpeg(
                    &[
                        "-i".into(), inp, "-vn".into(), "-ac".into(), "1".into(), "-ar".into(), "16000".into(), "-c:a".into(), "libmp3lame".into(), "-b:a".into(), "32k".into(),
                        "-f".into(), "segment".into(), "-segment_time".into(), CHUNK_S.to_string(), "-reset_timestamps".into(), "1".into(), pattern,
                    ],
                    &c2,
                )
            })
            .await
            .map_err(|e| e.to_string())??;
            let mut chunks: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "mp3")).collect();
            chunks.sort();
            if chunks.is_empty() {
                return Err("Video không có âm thanh".to_string());
            }
            let _ = on_event.send(WEvent::Progress { ratio: 0.05 });
            // 2. Gửi từng khúc (lần lượt — giới hạn tốc độ của gói miễn phí), cộng mốc đầu khúc.
            let mut out: Vec<Seg> = Vec::new();
            for (i, c) in chunks.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Err("__CANCELLED__".to_string());
                }
                let audio = std::fs::read(c).map_err(|e| e.to_string())?;
                let segs = transcribe_api(&base, &key, &model, &lang, audio, &cancel).await?;
                let off = (i as u64 * CHUNK_S) as f64;
                out.extend(segs.into_iter().map(|s| Seg { start: s.start + off, end: s.end + off, text: s.text }));
                let _ = on_event.send(WEvent::Progress { ratio: 0.05 + 0.95 * (i + 1) as f64 / chunks.len() as f64 });
            }
            Ok(out)
        }
        .await;
        let _ = std::fs::remove_dir_all(&dir);
        r
    }
    .await;
    crate::stt::job_end(&id);
    res
}

/// Một lần gọi `/audio/transcriptions` (multipart dựng tay — reqwest không bật feature multipart).
/// 429 / 503 → chờ Retry-After (≤ 60s) thử lại 5 lần → `__AI_QUOTA__`.
async fn transcribe_api(base: &str, key: &str, model: &str, lang: &str, audio: Vec<u8>, cancel: &AtomicBool) -> Result<Vec<Seg>, String> {
    let b = "----devstation-whisper-7Qx9";
    let mut body: Vec<u8> = Vec::new();
    for (k, v) in [("model", model), ("language", lang), ("response_format", "verbose_json"), ("temperature", "0")] {
        body.extend(format!("--{b}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    body.extend(format!("--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.mp3\"\r\nContent-Type: audio/mpeg\r\n\r\n").as_bytes());
    body.extend(&audio);
    body.extend(format!("\r\n--{b}--\r\n").as_bytes());
    let mut attempt = 0u64;
    loop {
        attempt += 1;
        let r = crate::aikeys::http_long()
            .post(format!("{base}/audio/transcriptions"))
            .bearer_auth(key)
            .header("Content-Type", format!("multipart/form-data; boundary={b}"))
            .body(body.clone())
            .send()
            .await
            .map_err(|e| format!("Không kết nối được: {}", e.without_url()))?;
        let st = r.status();
        let retry = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
        let text = r.text().await.map_err(|e| e.without_url().to_string())?;
        if st.as_u16() == 429 || st.as_u16() == 503 {
            if attempt <= 5 {
                let wait = retry.map(|x| x.ceil() as u64).unwrap_or(5 * attempt).min(60);
                for _ in 0..wait * 4 {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("__CANCELLED__".into());
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                continue;
            }
            return Err(format!("__AI_QUOTA__\n{}", crate::aikeys::http_err(st, &text, key)));
        }
        if !st.is_success() {
            return Err(crate::aikeys::http_err(st, &text, key));
        }
        return parse_api(&text);
    }
}

/// `verbose_json`: `segments[] { start, end, text, no_speech_prob }` — bỏ đoạn gần chắc là không có lời.
fn parse_api(s: &str) -> Result<Vec<Seg>, String> {
    let v: serde_json::Value = serde_json::from_str(s).map_err(|_| "Phản hồi không phải JSON".to_string())?;
    let arr = v["segments"].as_array().ok_or("Phản hồi thiếu segments")?;
    Ok(arr
        .iter()
        .filter_map(|t| {
            let text = t["text"].as_str()?.trim().to_string();
            let nsp = t["no_speech_prob"].as_f64().unwrap_or(0.0);
            let (s, e) = (t["start"].as_f64()?, t["end"].as_f64()?);
            (!text.is_empty() && nsp < 0.8 && !is_noise(&text)).then_some(Seg { start: s, end: e.max(s + 0.3), text })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_both() {
        let l = r#"{"transcription":[{"offsets":{"from":30000,"to":33680},"text":" あなたに出会えてよかった"},{"offsets":{"from":33680,"to":39720},"text":"[音楽]"}]}"#;
        let a = parse_local(l).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].start, 30.0);
        assert_eq!(a[0].text, "あなたに出会えてよかった");
        let c = r#"{"segments":[{"start":1.0,"end":3.0,"text":" Hello","no_speech_prob":0.1},{"start":3.0,"end":5.0,"text":"Thanks for watching!","no_speech_prob":0.2},{"start":5,"end":9,"text":"hmm","no_speech_prob":0.95}]}"#;
        let b = parse_api(c).unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].text, "Hello");
    }
}
