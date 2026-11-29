use serde::{Deserialize, Serialize};

/// Past 7 steps the card overflows and the user is overwhelmed again.
pub const MAX_STEPS: usize = 7;
pub const MIN_STEPS_HINT: usize = 3;

/// Models like to wrap JSON in code fences; this is the fence character
/// expressed as an escape so the source stays free of literal fences.
const FENCE: char = '\u{60}';

pub const NOVA_SYSTEM: &str = "You are Nova, a calm, concise, non-judgmental desktop companion.
You help someone who feels overwhelmed find one small next step. You never use pressure, guilt, streaks, scores or timers.
Break the goal into 3-7 concrete micro-steps, each doable in 2-5 minutes. Each step is one plain action under 12 words.
Reply with JSON only, no prose and no code fences: {\"steps\": [\"\", \"\"]}";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Openai,
    Ollama,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub provider: Provider,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub local_base_url: String,
    pub local_model: String,
    pub local_vision_model: String,
    pub cloud_base_url: String,
    pub cloud_model: String,
    pub cloud_api_key: String,
    pub whisper_cli: String,
    pub whisper_model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Provider::Openai,
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
            api_key: String::new(),
            local_base_url: "http://localhost:11434".into(),
            local_model: "qwen3.5:0.8b".into(),
            local_vision_model: "qwen3.5:0.8b".into(),
            cloud_base_url: String::new(),
            cloud_model: String::new(),
            cloud_api_key: String::new(),
            whisper_cli: String::new(),
            whisper_model: String::new(),
        }
    }
}

impl Settings {
    /// Defaults for whichever provider is selected, for the settings popover.
    pub fn for_provider(provider: Provider) -> Self {
        match provider {
            Provider::Openai => Self::default(),
            Provider::Ollama => Self {
                provider: Provider::Ollama,
                base_url: "http://localhost:11434".to_string(),
                model: "llama3.1".to_string(),
                api_key: String::new(),
                ..Self::default()
            },
        }
    }

    fn base(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }

    pub fn vision_model(&self) -> Result<String, String> {
        let model =
            std::env::var("NOVA_VISION_MODEL").unwrap_or_else(|_| self.local_vision_model.clone());
        let model = model.trim();
        crate::companion::verify_local_model(model)?;
        Ok(model.to_owned())
    }

    pub fn cloud(&self) -> Self {
        let standard = Self::default();
        let legacy = if self.provider == Provider::Openai {
            self
        } else {
            &standard
        };
        let base_url = if self.cloud_base_url.trim().is_empty() {
            &legacy.base_url
        } else {
            &self.cloud_base_url
        };
        let model = if self.cloud_model.trim().is_empty() {
            &legacy.model
        } else {
            &self.cloud_model
        };
        let api_key = if !self.cloud_api_key.trim().is_empty() {
            self.cloud_api_key.clone()
        } else if base_url.trim_end_matches('/') == legacy.base_url.trim_end_matches('/')
            && legacy.provider == self.provider
        {
            legacy.api_key.clone()
        } else if base_url.trim_end_matches('/') == standard.base_url {
            std::env::var("OPENAI_API_KEY")
                .or_else(|_| std::env::var("NOVA_API_KEY"))
                .unwrap_or_default()
        } else {
            String::new()
        };
        Self {
            provider: Provider::Openai,
            base_url: base_url.clone(),
            model: model.clone(),
            api_key,
            ..self.clone()
        }
    }

    /// Environment variables win over the saved file, so a user can point
    /// Nova at a local endpoint without opening the settings popover.
    pub fn with_env(mut self) -> Self {
        if let Ok(p) = std::env::var("NOVA_PROVIDER") {
            match p.to_ascii_lowercase().as_str() {
                "ollama" => self.provider = Provider::Ollama,
                "openai" => self.provider = Provider::Openai,
                _ => {}
            }
        }
        if let Ok(v) = std::env::var("NOVA_BASE_URL") {
            if !v.trim().is_empty() {
                self.base_url = v;
            }
        }
        if let Ok(v) = std::env::var("NOVA_MODEL") {
            if !v.trim().is_empty() {
                self.model = v;
            }
        }
        let key = std::env::var("NOVA_API_KEY").or_else(|_| std::env::var("OPENAI_API_KEY"));
        if let Ok(v) = key {
            if !v.trim().is_empty() {
                self.api_key = v;
            }
        }
        if let Ok(v) = std::env::var("NOVA_WHISPER_CLI") {
            self.whisper_cli = v;
        }
        if let Ok(v) = std::env::var("NOVA_WHISPER_MODEL") {
            self.whisper_model = v;
        }
        if let Ok(v) = std::env::var("NOVA_CLOUD_BASE_URL") {
            self.cloud_base_url = v;
        }
        if let Ok(v) = std::env::var("NOVA_CLOUD_MODEL") {
            self.cloud_model = v;
        }
        if let Ok(v) = std::env::var("NOVA_CLOUD_API_KEY") {
            self.cloud_api_key = v;
        }
        self
    }
}

pub struct ChatRequest {
    pub url: String,
    pub body: serde_json::Value,
    pub api_key: Option<String>,
}

/// Pure request builder: OpenAI-compatible `/chat/completions` and Ollama
/// `/api/chat` differ only in URL, auth header and the stream flag.
pub fn build_request(settings: &Settings, system: &str, user: &str) -> ChatRequest {
    let local_context = match user.len() {
        0..=8192 => 4096,
        8193..=32768 => 16384,
        _ => 32768,
    };
    let messages = serde_json::json!([
        { "role": "system", "content": system },
        { "role": "user", "content": user },
    ]);
    match settings.provider {
        Provider::Openai => ChatRequest {
            url: format!("{}/chat/completions", settings.base()),
            body: serde_json::json!({
                "model": settings.model,
                "messages": messages,
                "temperature": 0.4,
            }),
            api_key: (!settings.api_key.trim().is_empty()).then(|| settings.api_key.clone()),
        },
        Provider::Ollama => ChatRequest {
            url: format!("{}/api/chat", settings.base()),
            body: serde_json::json!({
                "model": settings.model,
                "messages": messages,
                "stream": false,
                "think": false,
                "keep_alive": "2m",
                "options": { "num_ctx": local_context, "num_predict": 512 },
            }),
            api_key: None,
        },
    }
}

/// Pull the assistant text out of either provider response envelope.
pub fn extract_content(raw: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Nova got a non-JSON reply: {e}"))?;
    if let Some(text) = v.pointer("/message/content").and_then(|c| c.as_str()) {
        return Ok(text.to_string());
    }
    if let Some(text) = v
        .pointer("/choices/0/message/content")
        .and_then(|c| c.as_str())
    {
        return Ok(text.to_string());
    }
    Err("Nova's reply had no message content.".to_string())
}

fn strip_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.starts_with(FENCE) {
        return trimmed.to_string();
    }
    let after_open = trimmed
        .find('\n')
        .map(|i| &trimmed[i + 1..])
        .unwrap_or(trimmed);
    after_open
        .rfind(FENCE)
        .map(|i| &after_open[..i])
        .unwrap_or(after_open)
        .trim()
        .to_string()
}

fn text_of(value: &serde_json::Value) -> Option<String> {
    if let Some(s) = value.as_str() {
        return Some(s.to_string());
    }
    let obj = value.as_object()?;
    for key in ["text", "step", "task", "title", "action"] {
        if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    None
}

fn steps_from(value: &serde_json::Value) -> Result<Vec<String>, String> {
    let array = match value {
        serde_json::Value::Array(items) => items.as_slice(),
        serde_json::Value::Object(obj) => obj
            .get("steps")
            .and_then(|s| s.as_array())
            .ok_or_else(|| "Nova's reply had no step list.".to_string())?
            .as_slice(),
        _ => return Err("Nova's reply was not a step list.".to_string()),
    };
    let steps: Vec<String> = array
        .iter()
        .filter_map(text_of)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(MAX_STEPS)
        .collect();
    if steps.is_empty() {
        return Err("Nova's reply had no usable steps.".to_string());
    }
    Ok(steps)
}

/// Models sometimes wrap JSON in fences or prose; accept the first JSON
/// document found rather than failing the user over formatting.
pub fn parse_steps(raw: &str) -> Result<Vec<String>, String> {
    let text = strip_fences(raw);
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
        return steps_from(&v);
    }
    // Prefer the outermost object: a bracket in the surrounding prose would
    // otherwise cut the slice in the wrong place.
    let start = text
        .find('{')
        .or_else(|| text.find('['))
        .ok_or_else(|| "Nova's reply contained no JSON.".to_string())?;
    let end = text
        .rfind('}')
        .or_else(|| text.rfind(']'))
        .ok_or_else(|| "Nova's reply contained no JSON.".to_string())?;
    if end <= start {
        return Err("Nova's reply contained no JSON.".to_string());
    }
    let v: serde_json::Value = serde_json::from_str(&text[start..=end])
        .map_err(|e| format!("Nova's step list didn't parse: {e}"))?;
    steps_from(&v)
}

fn user_prompt_decompose(goal: &str) -> String {
    format!(
        "Goal: {goal}\n\nBreak it into {MIN_STEPS_HINT}-{MAX_STEPS} tiny steps, each 2-5 minutes. Start with the smallest possible first move."
    )
}

fn user_prompt_split(step: &str) -> String {
    format!(
        "This step still feels too big: {step}\n\nSplit it into 2-3 even smaller steps, each 1-2 minutes."
    )
}

pub(crate) fn is_loopback(url: &reqwest::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

pub(crate) fn send(req: ChatRequest) -> Result<String, String> {
    response(req)?.text().map_err(|e| e.to_string())
}

fn response(req: ChatRequest) -> Result<reqwest::blocking::Response, String> {
    let url = reqwest::Url::parse(&req.url).map_err(|e| format!("Invalid model endpoint: {e}"))?;
    let mut client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::none());
    // Local context must not be forwarded through an environment-configured proxy.
    if is_loopback(&url) {
        client = client.no_proxy();
    }
    let client = client.build().map_err(|e| e.to_string())?;
    let mut builder = client.post(&req.url).json(&req.body);
    if let Some(key) = req.api_key {
        builder = builder.bearer_auth(key);
    }
    let response = builder
        .send()
        .map_err(|e| format!("Couldn't reach the model at {}: {e}", req.url))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().map_err(|e| e.to_string())?;
        return Err(format!(
            "Model endpoint returned {status}: {}",
            body.chars().take(200).collect::<String>()
        ));
    }
    Ok(response)
}

pub(crate) fn stream(req: ChatRequest, delta: &dyn Fn(&str)) -> Result<String, String> {
    use std::io::{BufRead, BufReader, Read};
    let cloud = req.url.ends_with("/chat/completions");
    let reader = BufReader::new(response(req)?.take(4 * 1024 * 1024));
    let mut result = String::new();
    for line in reader.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let payload = if cloud {
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            data.trim()
        } else {
            line.trim()
        };
        if payload == "[DONE]" {
            return Ok(result);
        }
        if payload.is_empty() {
            continue;
        }
        let value: serde_json::Value =
            serde_json::from_str(payload).map_err(|e| format!("Invalid model stream: {e}"))?;
        if let Some(error) = value.get("error") {
            return Err(format!("Model stream failed: {error}"));
        }
        if let Some(content) = value
            .pointer(if cloud {
                "/choices/0/delta/content"
            } else {
                "/message/content"
            })
            .and_then(|v| v.as_str())
        {
            result.push_str(content);
            delta(content);
        }
        if value["done"] == true
            || value
                .pointer("/choices/0/finish_reason")
                .is_some_and(|v| v.is_string())
        {
            return Ok(result);
        }
    }
    Err("The model connection closed before the answer finished.".into())
}

fn chat_steps(settings: &Settings, user: &str) -> Result<Vec<String>, String> {
    let raw = send(build_request(settings, NOVA_SYSTEM, user))?;
    parse_steps(&extract_content(&raw)?)
}

pub fn decompose(settings: &Settings, goal: &str) -> Result<Vec<String>, String> {
    chat_steps(settings, &user_prompt_decompose(goal))
}

pub fn split_step(settings: &Settings, step: &str) -> Result<Vec<String>, String> {
    chat_steps(settings, &user_prompt_split(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_sse_and_ndjson_and_rejects_incomplete_answers() {
        use std::io::{BufRead, BufReader, Read, Write};
        let cases = [
            (Provider::Openai, "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\" two\"}}]}\n\ndata: [DONE]\n", true),
            (Provider::Ollama, "{\"message\":{\"content\":\"one\"}}\n{\"message\":{\"content\":\" two\"}}\n{\"done\":true}\n", true),
            (Provider::Ollama, "{\"message\":{\"content\":\"one\"}}\n", false),
        ];
        for (provider, reply, complete) in cases {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            });
            let settings = Settings {
                provider,
                base_url: format!("http://{address}"),
                ..Settings::default()
            };
            let mut request = build_request(&settings, "system", "user");
            request.body["stream"] = true.into();
            let output = std::cell::RefCell::new(Vec::new());
            let result = stream(request, &|chunk| output.borrow_mut().push(chunk.to_owned()));
            if complete {
                assert_eq!(result.unwrap(), "one two");
                assert_eq!(output.into_inner(), ["one", " two"]);
            } else {
                assert!(result.is_err());
                assert_eq!(output.into_inner(), ["one"]);
            }
            server.join().unwrap();
        }
    }

    fn fence() -> String {
        FENCE.to_string().repeat(3)
    }

    #[test]
    fn parses_fenced_json_object() {
        let f = fence();
        let raw = format!("{f}json\n{{\"steps\": [\"open the doc\", \"write the title\"]}}\n{f}");
        assert_eq!(
            parse_steps(&raw).unwrap(),
            vec!["open the doc".to_string(), "write the title".to_string()]
        );
    }

    #[test]
    fn parses_bare_array() {
        assert_eq!(
            parse_steps(r#"["a", "b", "c"]"#).unwrap(),
            vec!["a", "b", "c"]
        );
    }

    #[test]
    fn parses_array_of_objects() {
        let raw = r#"[{"step": "fill the kettle"}, {"text": "put a teabag in"}]"#;
        assert_eq!(
            parse_steps(raw).unwrap(),
            vec!["fill the kettle", "put a teabag in"]
        );
    }

    #[test]
    fn parses_object_surrounded_by_prose() {
        let raw = "Sure! Here you go:\n{\"steps\": [\"one\", \"two\"]}\nHope that helps.";
        assert_eq!(parse_steps(raw).unwrap(), vec!["one", "two"]);
    }

    #[test]
    fn prose_brackets_do_not_swallow_the_object() {
        let raw = "Here [you go]: {\"steps\": [\"one\", \"two\"]}";
        assert_eq!(parse_steps(raw).unwrap(), vec!["one", "two"]);
    }

    #[test]
    fn drops_empty_entries_and_caps_at_seven() {
        let raw = r#"{"steps": ["a", "", "  ", "b", "c", "d", "e", "f", "g", "h", "i"]}"#;
        let steps = parse_steps(raw).unwrap();
        assert_eq!(steps.len(), MAX_STEPS);
        assert_eq!(steps[0], "a");
        assert!(!steps.iter().any(|s| s.trim().is_empty()));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(parse_steps("I can't help with that.").is_err());
        assert!(parse_steps(r#"{"steps": []}"#).is_err());
        assert!(parse_steps("").is_err());
        assert!(parse_steps(r#"{"steps": "nope"}"#).is_err());
    }

    #[test]
    fn extracts_content_from_both_envelopes() {
        let openai = r#"{"choices":[{"message":{"role":"assistant","content":"hi"}}]}"#;
        let ollama = r#"{"message":{"role":"assistant","content":"hi"}}"#;
        assert_eq!(extract_content(openai).unwrap(), "hi");
        assert_eq!(extract_content(ollama).unwrap(), "hi");
        assert!(extract_content(r#"{"choices":[]}"#).is_err());
    }

    #[test]
    fn builds_openai_and_ollama_requests() {
        let openai = Settings {
            api_key: "sk-test".to_string(),
            ..Settings::default()
        };
        let req = build_request(&openai, "sys", "user");
        assert_eq!(req.url, "https://api.openai.com/v1/chat/completions");
        assert_eq!(req.api_key.as_deref(), Some("sk-test"));
        assert_eq!(req.body["messages"][1]["content"], "user");

        let ollama = Settings::for_provider(Provider::Ollama);
        let req = build_request(&ollama, "sys", "user");
        assert_eq!(req.url, "http://localhost:11434/api/chat");
        assert_eq!(req.body["stream"], false);
        assert!(req.api_key.is_none());
    }

    #[test]
    fn trailing_slash_in_base_url_is_tolerated() {
        let settings = Settings {
            provider: Provider::Ollama,
            base_url: "http://localhost:11434/".to_string(),
            ..Settings::default()
        };
        assert_eq!(
            build_request(&settings, "s", "u").url,
            "http://localhost:11434/api/chat"
        );
    }

    #[test]
    fn system_prompt_is_calm_and_advisory() {
        assert!(NOVA_SYSTEM.contains("calm"));
        assert!(NOVA_SYSTEM.contains("3-7"));
        assert!(NOVA_SYSTEM.contains("JSON"));
    }

    #[test]
    fn settings_json_tolerates_missing_fields() {
        let parsed: Settings = serde_json::from_str(r#"{"model": "llama3"}"#).unwrap();
        assert_eq!(parsed.model, "llama3");
        assert_eq!(parsed.provider, Provider::Openai);
        assert!(parsed.api_key.is_empty());
    }

    /// Exercises the real HTTP boundary against a stub provider. Ignored by
    /// default so the suite stays offline; run with:
    ///   NOVA_TEST_BASE_URL=http://127.0.0.1:11434 cargo test -- --ignored
    #[test]
    #[ignore]
    fn decompose_over_http_against_stub() {
        let base_url =
            std::env::var("NOVA_TEST_BASE_URL").expect("set NOVA_TEST_BASE_URL to a stub provider");
        let settings = Settings {
            provider: Provider::Ollama,
            base_url,
            model: "stub".to_string(),
            api_key: String::new(),
            ..Settings::default()
        };
        let steps = decompose(&settings, "clean the kitchen").expect("stub reply");
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], "clear one square of counter");
    }
}
