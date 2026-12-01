//! API key của các dịch vụ AI (Gemini, DeepSeek, Groq, OpenRouter…) — cấu hình ở app Settings; Video Translate dùng để dịch phụ đề (`ai_translate`), sau này agent.
//!
//! Key nằm trong kho mật khẩu của hệ điều hành (keyring service `"DevStation AI"`, tài khoản = id mục cấu hình), KHÔNG
//! bao giờ trả về giao diện: UI chỉ biết "đã lưu / chưa", và nhờ Rust kiểm tra (`ai_key_test` gọi `GET <base>/models`).
//! Thông tin không bí mật của mục (nhà cung cấp, tên, base URL, model) giữ ở localStorage phía UI.

use serde::Serialize;
use std::sync::OnceLock;
use std::time::Duration;

const KEYRING_SERVICE: &str = "DevStation AI";

fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("id không hợp lệ".into());
    }
    Ok(())
}

fn entry(id: &str) -> Result<keyring::Entry, String> {
    check_id(id)?;
    keyring::Entry::new(KEYRING_SERVICE, id).map_err(|e| e.to_string())
}

pub(crate) fn key_of(id: &str) -> Option<String> {
    entry(id).ok()?.get_password().ok().filter(|k| !k.trim().is_empty())
}

#[tauri::command]
pub fn ai_key_save(id: String, key: String) -> Result<(), String> {
    let k = key.trim();
    if k.is_empty() {
        return Err("Key rỗng".into());
    }
    entry(&id)?.set_password(k).map_err(|e| e.to_string())
}

/// Mục nào đã có key (theo thứ tự `ids`).
#[tauri::command]
pub fn ai_key_has(ids: Vec<String>) -> Vec<bool> {
    ids.iter().map(|id| key_of(id).is_some()).collect()
}

#[tauri::command]
pub fn ai_key_forget(id: String) -> Result<(), String> {
    match entry(&id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn http() -> &'static reqwest::Client {
    static H: OnceLock<reqwest::Client> = OnceLock::new();
    H.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("DevStation").build().unwrap_or_default())
}

/// Chỉ https (http chỉ cho máy cục bộ — vd. Ollama / LM Studio), không có thông tin đăng nhập trong URL.
pub(crate) fn check_base(base: &str) -> Result<String, String> {
    let b = base.trim().trim_end_matches('/');
    let lower = b.to_ascii_lowercase();
    let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"].iter().any(|p| lower.starts_with(p));
    if !(lower.starts_with("https://") || local) || b.contains('@') || b.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Base URL phải là https:// (http chỉ cho localhost)".into());
    }
    Ok(b.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatProbe {
    ok: bool,
    /// Thời gian phản hồi (ms).
    ms: u64,
    /// Câu model trả lời (cắt ngắn) hoặc câu lỗi.
    text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyTest {
    /// Số model key này dùng được.
    models: usize,
    /// Vài tên model đầu (để người dùng nhận ra đúng tài khoản).
    sample: Vec<String>,
    /// Có model mặc định → đã thử hỏi một câu ngắn (key + model + hạn mức đều dùng được thật).
    chat: Option<ChatProbe>,
}

/// Lỗi HTTP gọn: mã + vài chữ đầu phản hồi, che key.
pub(crate) fn http_err(st: reqwest::StatusCode, body: &str, key: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    // OpenAI / Gemini đều có error.message
    let msg = v["error"]["message"].as_str().map(String::from).unwrap_or_else(|| body.chars().take(160).collect());
    format!("HTTP {} {}", st.as_u16(), msg.replace(key, "***").trim())
}

fn check_model(m: &str) -> Result<String, String> {
    let m = m.trim().trim_start_matches("models/");
    if m.is_empty() || m.len() > 120 || !m.chars().all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c)) || m.contains("..") {
        return Err("Tên model không hợp lệ".into());
    }
    Ok(m.to_string())
}

/// Hỏi một câu rất ngắn (max 8 token) để chắc key + model + hạn mức dùng được.
async fn chat_probe(base: &str, auth: &str, key: &str, model: &str) -> ChatProbe {
    let t0 = std::time::Instant::now();
    const PROMPT: &str = "Reply with just: OK";
    let res = async {
        let r = if auth == "query-key" {
            http()
                .post(format!("{base}/models/{model}:generateContent"))
                .query(&[("key", key)])
                .header("Content-Type", "application/json")
                .body(serde_json::json!({ "contents": [{ "parts": [{ "text": PROMPT }] }], "generationConfig": { "maxOutputTokens": 8 } }).to_string())
                .send()
                .await
        } else {
            http()
                .post(format!("{base}/chat/completions"))
                .bearer_auth(key)
                .header("Content-Type", "application/json")
                .body(serde_json::json!({ "model": model, "messages": [{ "role": "user", "content": PROMPT }], "max_tokens": 8 }).to_string())
                .send()
                .await
        }
        .map_err(|e| format!("Không kết nối được: {}", e.without_url()))?;
        let st = r.status();
        let body = r.text().await.map_err(|e| e.without_url().to_string())?;
        if !st.is_success() {
            return Err(http_err(st, &body, key));
        }
        let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Phản hồi không phải JSON".to_string())?;
        let text = v["choices"][0]["message"]["content"]
            .as_str()
            .or_else(|| v["candidates"][0]["content"]["parts"][0]["text"].as_str())
            .unwrap_or("")
            .trim()
            .chars()
            .take(80)
            .collect::<String>();
        Ok(if text.is_empty() { "(trả lời rỗng)".to_string() } else { text })
    }
    .await;
    let ms = t0.elapsed().as_millis() as u64;
    match res {
        Ok(text) => ChatProbe { ok: true, ms, text },
        Err(text) => ChatProbe { ok: false, ms, text },
    }
}

/// Kiểm tra key: liệt kê model (key hợp lệ?) + nếu có `model` thì hỏi thử một câu (model dùng được, còn hạn mức?).
/// `key`: key vừa gõ (thử TRƯỚC khi lưu — không ghi đi đâu); không có thì lấy key đã lưu của mục `id`.
/// `auth`: `bearer` (chuẩn OpenAI — DeepSeek, Groq, OpenRouter, Mistral…) | `query-key` (Google Gemini: `?key=`).
#[tauri::command]
pub async fn ai_key_test(id: String, base_url: String, auth: String, key: Option<String>, model: Option<String>) -> Result<KeyTest, String> {
    let key = match key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        Some(k) => k,
        None => key_of(&id).ok_or("__NO_KEY__")?,
    };
    let base = check_base(&base_url)?;
    let model = match model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => Some(check_model(m)?),
        None => None,
    };
    let req = if auth == "query-key" {
        http().get(format!("{base}/models")).query(&[("key", key.as_str())])
    } else {
        http().get(format!("{base}/models")).bearer_auth(&key)
    };
    // reqwest có thể in URL kèm ?key= → bỏ URL khỏi câu lỗi.
    let r = req.send().await.map_err(|e| format!("Không kết nối được: {}", e.without_url()))?;
    let st = r.status();
    let body = r.text().await.map_err(|e| e.without_url().to_string())?;
    if !st.is_success() {
        return Err(http_err(st, &body, &key));
    }
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Phản hồi không phải JSON".to_string())?;
    // OpenAI: {data:[{id}]}; Gemini: {models:[{name:"models/gemini-…"}]}
    let list: Vec<String> = v["data"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
        .or_else(|| v["models"].as_array().map(|a| a.iter().filter_map(|m| m["name"].as_str().map(|n| n.trim_start_matches("models/").to_string())).collect()))
        .unwrap_or_default();
    let chat = match model {
        Some(m) => Some(chat_probe(&base, &auth, &key, &m).await),
        None => None,
    };
    Ok(KeyTest { models: list.len(), sample: list.into_iter().take(4).collect(), chat })
}

// ───────────────────────── dịch phụ đề bằng AI ─────────────────────────

pub(crate) fn http_long() -> &'static reqwest::Client {
    static H: OnceLock<reqwest::Client> = OnceLock::new();
    H.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(120)).user_agent("DevStation").build().unwrap_or_default())
}

fn lang_name(code: &str) -> String {
    let n = match code.split(['-', '_']).next().unwrap_or(code) {
        "vi" => "Vietnamese",
        "en" => "English",
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "th" => "Thai",
        "id" => "Indonesian",
        "it" => "Italian",
        _ => return code.to_string(),
    };
    n.to_string()
}

/// Một cặp câu đã dịch ở lô trước — gửi kèm làm ngữ cảnh (giữ cách xưng hô, tên riêng nhất quán giữa các lô).
#[derive(serde::Deserialize)]
pub struct CtxPair {
    src: String,
    tr: String,
}

fn tr_prompt(from: &str, to: &str) -> String {
    let (f, t) = (lang_name(from), lang_name(to));
    // Tiếng Việt: "I/you" phải chọn theo vai — model hay mặc định "mình/cậu" cho mọi người.
    let vi = if to.starts_with("vi") {
        "- Vietnamese pronouns: do NOT default to mình/cậu. Parent→child: ta/bố/cha … con; child→parent: con … bố/cha; lord/elder/arrogant noble: ta … ngươi/cậu; peers: tôi/cậu or tao/mày for rough speech; polite to superiors: tôi/tại hạ … ngài. Inner monologue narration: tôi.
"
    } else {
        ""
    };
    format!(
        "You translate video subtitles from {f} to {t}. The input is consecutive subtitle lines of one video (often anime), in order.\n\
Rules:\n\
- Translate each line naturally as spoken dialogue in {t}, using the surrounding lines for meaning; a sentence may continue across lines — translate it smoothly but keep it split at the same line boundaries.\n\
- Infer who speaks to whom and keep forms of address/pronouns consistent (for Vietnamese: con/bố, cha/con, anh/em, tôi/cậu… by relationship and politeness).\n\
- Work out who is speaking each line from the conversation flow; the same character keeps the same voice.
{vi}- Keep character names, skill and class names consistent with the context translations given.\n\
- Lines may contain OCR noise (stray characters); ignore obvious noise.\n\
- Output ONLY JSON: {{\"t\": [ ... ]}} with exactly one translated string per input line, same order, no notes."
    )
}

/// Lấy JSON trong câu trả lời (bỏ ```json … ```, chữ thừa trước/sau) → mảng chuỗi.
fn parse_tr(text: &str, n: usize) -> Result<Vec<String>, String> {
    let s = text.trim();
    let obj = s.find('{').zip(s.rfind('}')).filter(|(a, b)| a < b).and_then(|(a, b)| serde_json::from_str::<serde_json::Value>(&s[a..=b]).ok());
    let arr = obj
        .as_ref()
        .and_then(|v| v["t"].as_array().or_else(|| v.as_object().and_then(|o| o.values().find_map(|x| x.as_array()))))
        .cloned()
        .or_else(|| s.find('[').zip(s.rfind(']')).filter(|(a, b)| a < b).and_then(|(a, b)| serde_json::from_str::<Vec<serde_json::Value>>(&s[a..=b]).ok()))
        .ok_or_else(|| format!("__AI_BAD__\n{}", s.chars().take(200).collect::<String>()))?;
    let out: Vec<String> = arr.iter().map(|x| x.as_str().map(|t| t.trim().to_string()).unwrap_or_else(|| x.to_string())).collect();
    if out.len() != n {
        return Err(format!("__AI_BAD__\n{} / {} dòng", out.len(), n));
    }
    Ok(out)
}

/// Dịch một lô câu phụ đề bằng model AI của mục cấu hình `id` (key trong keyring). `context`: vài cặp câu đã dịch
/// ngay trước lô này. Trả đúng `lines.len()` câu. 429 (hết hạn mức / quá nhanh) → chờ rồi thử lại 3 lần, vẫn lỗi →
/// `__AI_QUOTA__\n<chi tiết>`; trả lời sai định dạng → `__AI_BAD__`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ai_translate(id: String, base_url: String, auth: String, model: String, from: String, to: String, lines: Vec<String>, context: Vec<CtxPair>) -> Result<Vec<String>, String> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    if lines.len() > 200 || lines.iter().map(|l| l.len()).sum::<usize>() > 40_000 {
        return Err("Lô quá lớn".into());
    }
    let key = key_of(&id).ok_or("__NO_KEY__")?;
    let base = check_base(&base_url)?;
    let model = check_model(&model)?;
    let system = tr_prompt(&from, &to);
    let ctx: Vec<serde_json::Value> = context.iter().take(20).map(|c| serde_json::json!({ "src": c.src, "tr": c.tr })).collect();
    let user = serde_json::json!({ "context_already_translated": ctx, "lines": lines }).to_string();
    let mut json_mode = true;
    let mut attempt = 0;
    loop {
        attempt += 1;
        let req = if auth == "query-key" {
            http_long().post(format!("{base}/models/{model}:generateContent")).query(&[("key", key.as_str())]).body(
                serde_json::json!({
                    "systemInstruction": { "parts": [{ "text": system }] },
                    "contents": [{ "role": "user", "parts": [{ "text": user }] }],
                    "generationConfig": { "temperature": 0.3, "responseMimeType": "application/json" }
                })
                .to_string(),
            )
        } else {
            let mut body = serde_json::json!({
                "model": model,
                "temperature": 0.3,
                "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }]
            });
            if json_mode {
                body["response_format"] = serde_json::json!({ "type": "json_object" });
            }
            http_long().post(format!("{base}/chat/completions")).bearer_auth(&key).body(body.to_string())
        };
        let r = req.header("Content-Type", "application/json").send().await.map_err(|e| format!("Không kết nối được: {}", e.without_url()))?;
        let st = r.status();
        let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
        let body = r.text().await.map_err(|e| e.without_url().to_string())?;
        if st.as_u16() == 429 || st.as_u16() == 503 {
            if attempt <= 3 {
                tokio::time::sleep(Duration::from_secs(retry_after.unwrap_or(4 * attempt).min(40))).await;
                continue;
            }
            return Err(format!("__AI_QUOTA__\n{}", http_err(st, &body, &key)));
        }
        // Nhà cung cấp không hỗ trợ response_format → thử lại không có nó.
        if st.as_u16() == 400 && json_mode && body.to_lowercase().contains("response_format") {
            json_mode = false;
            continue;
        }
        if !st.is_success() {
            return Err(http_err(st, &body, &key));
        }
        let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Phản hồi không phải JSON".to_string())?;
        let text = v["choices"][0]["message"]["content"].as_str().or_else(|| v["candidates"][0]["content"]["parts"][0]["text"].as_str()).unwrap_or("");
        match parse_tr(text, lines.len()) {
            Ok(t) => return Ok(t),
            // Model trả thiếu/thừa dòng → hỏi lại một lần.
            Err(e) if attempt <= 1 => {
                let _ = e;
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `DS_TEST_AI_ID=<id mục> DS_TEST_AI_FILE=<file mỗi dòng một câu> [DS_TEST_AI_BASE/AUTH/MODEL]` — dịch thật sang tiếng Việt.
    #[test]
    fn live_translate() {
        let (Ok(id), Ok(f)) = (std::env::var("DS_TEST_AI_ID"), std::env::var("DS_TEST_AI_FILE")) else { return };
        let base = std::env::var("DS_TEST_AI_BASE").unwrap_or_else(|_| "https://api.groq.com/openai/v1".into());
        let auth = std::env::var("DS_TEST_AI_AUTH").unwrap_or_else(|_| "bearer".into());
        let model = std::env::var("DS_TEST_AI_MODEL").unwrap_or_else(|_| "llama-3.3-70b-versatile".into());
        if std::env::var("DS_TEST_AI_LIST").is_ok() {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let base2 = check_base(&base).unwrap();
            let key = key_of(&id).unwrap();
            let body = rt.block_on(async { let r = if auth == "query-key" { http().get(format!("{base2}/models")).query(&[("key", key.as_str())]) } else { http().get(format!("{base2}/models")).bearer_auth(&key) }; r.send().await.unwrap().text().await.unwrap() });
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            let ids: Vec<String> = v["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect()).or_else(|| v["models"].as_array().map(|a| a.iter().filter_map(|m| m["name"].as_str().map(String::from)).collect())).unwrap_or_default();
            println!("MODELS: {}", ids.join(", "));
            return;
        }
        let lines: Vec<String> = std::fs::read_to_string(f).unwrap().lines().map(String::from).collect();
        let t0 = std::time::Instant::now();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(ai_translate(id, base, auth, model, "en".into(), "vi".into(), lines.clone(), Vec::new())).unwrap();
        for (a, b) in lines.iter().zip(&out) {
            println!("{a}
   → {b}");
        }
        println!("{} câu, {:.1}s", out.len(), t0.elapsed().as_secs_f64());
    }

    /// `DS_TEST_GROQ_ID=<id mục Groq> DS_TEST_GROQ_AUDIO=<mp3>` — đo Whisper của Groq (multipart dựng tay).
    #[test]
    fn live_groq_whisper() {
        let (Ok(id), Ok(f)) = (std::env::var("DS_TEST_GROQ_ID"), std::env::var("DS_TEST_GROQ_AUDIO")) else { return };
        let key = key_of(&id).unwrap();
        let audio = std::fs::read(f).unwrap();
        let b = "----dsboundary7Qx9";
        let mut body: Vec<u8> = Vec::new();
        for (k, v) in [("model", "whisper-large-v3-turbo"), ("language", "ja"), ("response_format", "verbose_json")] {
            body.extend(format!("--{b}
Content-Disposition: form-data; name=\"{k}\"

{v}
").as_bytes());
        }
        body.extend(format!("--{b}
Content-Disposition: form-data; name=\"file\"; filename=\"a.mp3\"
Content-Type: audio/mpeg

").as_bytes());
        body.extend(&audio);
        body.extend(format!("
--{b}--
").as_bytes());
        let t0 = std::time::Instant::now();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let txt = rt.block_on(async { http_long().post("https://api.groq.com/openai/v1/audio/transcriptions").bearer_auth(&key).header("Content-Type", format!("multipart/form-data; boundary={b}")).body(body).send().await.unwrap().text().await.unwrap() });
        let v: serde_json::Value = serde_json::from_str(&txt).unwrap_or_default();
        match v["segments"].as_array() {
            Some(a) => a.iter().for_each(|s| println!("{:6.1}-{:6.1} {}", s["start"].as_f64().unwrap_or(0.0), s["end"].as_f64().unwrap_or(0.0), s["text"].as_str().unwrap_or(""))),
            None => println!("{}", txt.chars().take(500).collect::<String>()),
        }
        println!("{:.1}s", t0.elapsed().as_secs_f64());
    }

    #[test]
    fn parse_translation() {
        assert_eq!(parse_tr("```json\n{\"t\": [\"Con làm được rồi, bố!\", \"Bố?\"]}\n```", 2).unwrap(), vec!["Con làm được rồi, bố!", "Bố?"]);
        assert_eq!(parse_tr(r#"["a","b"]"#, 2).unwrap(), vec!["a", "b"]);
        assert!(parse_tr(r#"{"t": ["a"]}"#, 2).unwrap_err().starts_with("__AI_BAD__"));
    }

    #[test]
    fn ids_and_bases() {
        assert!(check_id("groq-1a2b").is_ok());
        assert!(check_id("bad id").is_err() && check_id("").is_err());
        assert_eq!(check_base("https://api.groq.com/openai/v1/").unwrap(), "https://api.groq.com/openai/v1");
        assert!(check_base("http://localhost:11434/v1").is_ok());
        assert!(check_base("http://evil.com/v1").is_err());
        assert!(check_base("https://user:pw@x.com").is_err());
        assert_eq!(check_model("models/gemini-2.5-flash").unwrap(), "gemini-2.5-flash");
        assert!(check_model("deepseek/deepseek-chat-v3-0324:free").is_ok());
        assert!(check_model("../x").is_err() && check_model("a b").is_err());
    }
}
