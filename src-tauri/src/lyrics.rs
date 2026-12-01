//! Lời bài hát có mốc thời gian từ **LRCLIB** (lrclib.net — kho lời bài hát mở, miễn phí, không cần key).
//!
//! Vì sao: video bài hát (nhất là kênh "Topic" YouTube tự tạo) thường không có phụ đề, mà Vosk được huấn luyện cho
//! GIỌNG NÓI — giọng hát lẫn nhạc nhận ra gần như toàn sai (đã gặp: RSP さくら → "Tôi không thể đến ăn trừ khi bạn
//! ổn"). Lời bài hát đồng bộ (định dạng LRC) cho đúng từng câu + mốc → đem dịch.
//!
//! Chỉ nhận bản khớp chắc: có lời đồng bộ, không phải bản nhạc không lời, độ dài lệch ≤ 3 giây so với video, chữ
//! đúng ngôn ngữ nói (tiếng Nhật phải có kana/kanji…). Không khớp / lỗi mạng → None (app dùng Vosk như cũ).
//! Chỉ gửi tên bài / nghệ sĩ / tiêu đề video tới LRCLIB.

use serde::Serialize;
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    pub artist: String,
    pub track: String,
    pub duration: f64,
    /// Lời đồng bộ dạng LRC (`[mm:ss.xx] câu`).
    pub lrc: String,
}

fn http() -> &'static reqwest::Client {
    static H: OnceLock<reqwest::Client> = OnceLock::new();
    // LRCLIB đề nghị User-Agent nêu tên ứng dụng.
    H.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).user_agent("DevStation (lyrics lookup)").build().unwrap_or_default())
}

/// Chữ của lời có đúng ngôn ngữ nói không (lời bản romaji / bản dịch cùng tên bị loại).
fn script_ok(lrc: &str, lang: &str) -> bool {
    let text: String = lrc.lines().map(|l| l.rsplit(']').next().unwrap_or("")).collect();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count().max(1);
    let cjk = text.chars().filter(|c| matches!(*c as u32, 0x3040..=0x30FF | 0x4E00..=0x9FFF | 0xFF66..=0xFF9F)).count();
    match lang {
        "ja" => cjk * 3 >= letters,
        "en" => cjk * 20 < letters,
        _ => true,
    }
}

/// Tìm lời. `duration`: độ dài video (giây) — bắt buộc (không có thì không đủ chắc để dùng).
#[tauri::command]
pub async fn lyrics_find(title: String, artist: Option<String>, track: Option<String>, duration: Option<f64>, lang: String) -> Option<Lyrics> {
    let dur = duration.filter(|d| *d > 20.0)?;
    let mut queries: Vec<Vec<(&str, String)>> = Vec::new();
    if let Some(t) = track.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let mut q = vec![("track_name", t.to_string())];
        if let Some(a) = artist.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
            q.push(("artist_name", a.to_string()));
        }
        queries.push(q);
    }
    let t = title.trim();
    if !t.is_empty() {
        queries.push(vec![("q", t.chars().take(150).collect())]);
    }
    let mut cands: Vec<serde_json::Value> = Vec::new();
    for q in queries {
        let Ok(r) = http().get("https://lrclib.net/api/search").query(&q).send().await else { continue };
        if !r.status().is_success() {
            continue;
        }
        let body = r.text().await.unwrap_or_default();
        if let Ok(serde_json::Value::Array(a)) = serde_json::from_str::<serde_json::Value>(&body) {
            cands.extend(a);
        }
        if cands.iter().any(|c| pick_ok(c, dur, &lang)) {
            break;
        }
    }
    cands
        .into_iter()
        .filter(|c| pick_ok(c, dur, &lang))
        .min_by(|a, b| (a["duration"].as_f64().unwrap_or(0.0) - dur).abs().total_cmp(&(b["duration"].as_f64().unwrap_or(0.0) - dur).abs()))
        .map(|c| Lyrics {
            artist: c["artistName"].as_str().unwrap_or("").to_string(),
            track: c["trackName"].as_str().unwrap_or("").to_string(),
            duration: c["duration"].as_f64().unwrap_or(0.0),
            lrc: c["syncedLyrics"].as_str().unwrap_or("").to_string(),
        })
}

fn pick_ok(c: &serde_json::Value, dur: f64, lang: &str) -> bool {
    let lrc = c["syncedLyrics"].as_str().unwrap_or("");
    let d = c["duration"].as_f64().unwrap_or(0.0);
    let name = format!("{} {}", c["trackName"].as_str().unwrap_or(""), c["name"].as_str().unwrap_or("")).to_lowercase();
    !lrc.trim().is_empty()
        && !c["instrumental"].as_bool().unwrap_or(false)
        && !name.contains("instrumental")
        && !name.contains("karaoke")
        && (d - dur).abs() <= 3.0
        && lrc.lines().filter(|l| l.starts_with('[')).count() >= 4
        && script_ok(lrc, lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_rules() {
        let c = |d: f64, lrc: &str, name: &str| serde_json::json!({ "duration": d, "syncedLyrics": lrc, "trackName": name, "instrumental": false });
        let ja = "[00:01.00] さくら さくら\n[00:02.00] 会いたいよ\n[00:03.00] いやだ\n[00:04.00] 君に";
        let ro = "[00:01.00] sakura sakura\n[00:02.00] aitai yo\n[00:03.00] iya da\n[00:04.00] kimi ni";
        assert!(pick_ok(&c(301.0, ja, "Sakura"), 301.5, "ja"));
        assert!(!pick_ok(&c(301.0, ro, "Sakura"), 301.5, "ja"), "romaji không phải lời tiếng Nhật");
        assert!(!pick_ok(&c(329.0, ja, "Sakura"), 301.5, "ja"), "lệch độ dài");
        assert!(!pick_ok(&c(301.0, ja, "Sakura (Instrumental)"), 301.5, "ja"));
        assert!(pick_ok(&c(200.0, ro, "Song"), 199.0, "en"));
    }

    /// `DS_TEST_LYRICS=<tiêu đề> [DS_TEST_LYRICS_DUR=301] [DS_TEST_LYRICS_LANG=ja]` — tìm thật trên LRCLIB.
    #[test]
    fn live() {
        let Ok(t) = std::env::var("DS_TEST_LYRICS") else { return };
        let d: f64 = std::env::var("DS_TEST_LYRICS_DUR").ok().and_then(|x| x.parse().ok()).unwrap_or(301.0);
        let lang = std::env::var("DS_TEST_LYRICS_LANG").unwrap_or_else(|_| "ja".into());
        let rt = tokio::runtime::Runtime::new().unwrap();
        let r = rt.block_on(lyrics_find(t, Some("RSP".into()), None, Some(d), lang));
        match r {
            Some(l) => println!("{} — {} ({}s)\n{}", l.artist, l.track, l.duration, l.lrc.lines().take(5).collect::<Vec<_>>().join("\n")),
            None => println!("không thấy"),
        }
    }
}
