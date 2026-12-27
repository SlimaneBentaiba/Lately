use crate::db;
use crate::settings;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::time::Duration;

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
}

/// OpenAI-compatible provider presets. The base URL and model can be edited in Settings.
pub const PRESETS: &[Preset] = &[
    Preset {
        id: "groq",
        label: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        model: "llama-3.3-70b-versatile",
    },
    Preset {
        id: "cerebras",
        label: "Cerebras",
        base_url: "https://api.cerebras.ai/v1",
        model: "llama-3.3-70b",
    },
    Preset {
        id: "gemini",
        label: "Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-2.0-flash",
    },
    Preset {
        id: "custom",
        label: "Custom",
        base_url: "",
        model: "",
    },
];

#[derive(Clone, Debug)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AiError {
    NotConfigured,
    RateLimited,
    Auth,
    NotFound,
    Server(u16),
    Network,
    BadResponse,
}

impl AiError {
    /// Short message for the user. Never contains the API key.
    pub fn user_message(&self) -> String {
        match self {
            AiError::NotConfigured => "AI is not set up. Add a key in Settings.".to_string(),
            AiError::RateLimited => "AI limit reached. Try again later.".to_string(),
            AiError::Auth => "Check your API key in Settings.".to_string(),
            AiError::NotFound => "Check the base URL and model in Settings.".to_string(),
            AiError::Server(_) | AiError::Network => {
                "The AI service did not answer. Try again.".to_string()
            }
            AiError::BadResponse => "The AI service gave an unexpected answer.".to_string(),
        }
    }
}

fn get_setting(key: &str) -> String {
    db::with_conn(|c| db::setting_get(c, key))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Build the active provider config from its own stored credentials.
/// Never uses a key that belongs to another provider.
fn build_config(model_override: Option<&str>) -> Result<AiConfig, AiError> {
    let resolved = db::with_conn(|c| Ok(settings::resolve_ai_config(c, model_override)))
        .map_err(|_| AiError::NotConfigured)?;
    resolved
}

/// Config for the fast model (scoring, briefs, summaries).
pub fn load_config() -> Result<AiConfig, AiError> {
    build_config(None)
}

/// Config for Summary & Article tasks. Always uses the Gemini provider key.
pub fn load_gemini_config(model_override: Option<&str>) -> Result<AiConfig, String> {
    db::with_conn(|c| Ok(settings::resolve_gemini_config(c, model_override)))
        .map_err(|_| "Could not load Gemini settings.".to_string())?
}

/// Gemini config for translation. Uses the optional translation model, else
/// the Gemini model from Settings.
pub fn load_gemini_translate_config() -> Result<AiConfig, String> {
    let alt = get_setting("ai_translate_model");
    load_gemini_config(Some(&alt))
}

fn http_client() -> Result<Client, AiError> {
    Client::builder()
        .timeout(Duration::from_secs(45))
        .connect_timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0 (Linux; Android 14) Lately/0.1")
        .build()
        .map_err(|_| AiError::Network)
}

/// Send one chat completion request. Retries twice on HTTP 429 with backoff.
/// Every preset uses an OpenAI-compatible chat completions endpoint: Groq,
/// Cerebras, and Gemini via its `/v1beta/openai` compatibility endpoint.
pub fn chat(cfg: &AiConfig, system: &str, user: &str, max_tokens: u32) -> Result<String, AiError> {
    let client = http_client()?;
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let body = json!({
        "model": cfg.model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "temperature": 0.2,
        "max_tokens": max_tokens,
        "stream": false
    })
    .to_string();

    let mut attempt = 0;
    loop {
        let resp = client
            .post(&url)
            .header("Authorization", format!("Bearer {}", cfg.api_key))
            .header("Content-Type", "application/json")
            .body(body.clone())
            .send();
        match resp {
            Ok(r) => {
                let status = r.status().as_u16();
                if status == 429 && attempt < 2 {
                    attempt += 1;
                    std::thread::sleep(Duration::from_secs(if attempt == 1 { 2 } else { 5 }));
                    continue;
                }
                if status == 429 {
                    return Err(AiError::RateLimited);
                }
                if status == 401 || status == 403 {
                    return Err(AiError::Auth);
                }
                if status == 404 {
                    return Err(AiError::NotFound);
                }
                if !(200..300).contains(&status) {
                    return Err(AiError::Server(status));
                }
                let text = r.text().map_err(|_| AiError::Network)?;
                let v: Value = serde_json::from_str(&text).map_err(|_| AiError::BadResponse)?;
                let content = v["choices"][0]["message"]["content"]
                    .as_str()
                    .ok_or(AiError::BadResponse)?;
                return Ok(content.to_string());
            }
            Err(_) => return Err(AiError::Network),
        }
    }
}

/// Test button in Settings: send a tiny request.
pub fn test_connection(cfg: &AiConfig) -> Result<(), AiError> {
    let out = chat(cfg, "You are a connection test.", "Reply with OK.", 8)?;
    if out.trim().is_empty() {
        Err(AiError::BadResponse)
    } else {
        Ok(())
    }
}

/// Read a JSON array from a model reply. Tolerates code fences and extra text around it.
pub fn extract_json_array(text: &str) -> Option<Vec<Value>> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    if end < start {
        return None;
    }
    serde_json::from_str::<Vec<Value>>(&text[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_messages_never_contain_secrets() {
        for e in [
            AiError::NotConfigured,
            AiError::RateLimited,
            AiError::Auth,
            AiError::NotFound,
            AiError::Server(500),
            AiError::Network,
            AiError::BadResponse,
        ] {
            let msg = e.user_message();
            assert!(!msg.contains("Bearer"));
            assert!(!msg.contains("api_key"));
        }
    }

    #[test]
    fn parses_json_array_inside_reply() {
        let v = extract_json_array("```json\n[{\"id\": 1, \"score\": 8}]\n```").unwrap();
        assert_eq!(v.len(), 1);
    }
}
