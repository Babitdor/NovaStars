use serde::{Deserialize, Serialize};

/// Past 7 steps the card overflows and the user is overwhelmed again.
pub const MAX_STEPS: usize = 7;
pub const MIN_STEPS_HINT: usize = 3;

/// User-defined quick actions share one row with the four built-in ones: past this many, the
/// row stops being scannable and the settings list outgrows the panel.
pub const MAX_ACTIONS: usize = 8;
pub const MAX_ACTION_LABEL: usize = 24;
pub const MAX_ACTION_PROMPT: usize = 500;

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

/// Read-aloud engine. `System` is the Windows voice and needs nothing installed; `Local` is the
/// Kokoro model; `Cloud` is an HTTP voice service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceEngine {
    #[default]
    System,
    Local,
    Cloud,
}

/// Which service voices a cloud reply. All three answer the same two request shapes, so a user
/// who already pays for one of them needs no second account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceCloud {
    #[default]
    Openai,
    Gemini,
    Openrouter,
}

/// One quick action the user wrote: a chip label and the instruction sent when it is clicked.
/// It rides the ordinary `ask` path, so a custom action needs no routing of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomAction {
    pub label: String,
    pub prompt: String,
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
    /// Folder holding the Canary 180M Flash encoder, decoder and `vocab.txt`. Blank disables
    /// push-to-talk; `download_canary` fills it.
    pub canary_model: String,
    /// Opt-in: read each reply aloud with the Windows speech voice. Defaulted so an existing
    /// settings.json without the field still loads.
    #[serde(default)]
    pub speak_replies: bool,
    /// Read-aloud engine and, for the cloud one, its provider. A blank name, model or key means
    /// "the provider's default voice/model" and "the key already saved above".
    pub voice_engine: VoiceEngine,
    pub voice_cloud: VoiceCloud,
    pub voice_name: String,
    pub voice_cloud_model: String,
    pub voice_api_key: String,
    /// Local Kokoro engine. Both paths are blank until `download_kokoro` runs; a blank model
    /// path is what `VoiceEngine::Local` treats as "not installed". `voice_local_name` is a
    /// voice file stem under `kokoro_voices_dir` (e.g. `af_heart`).
    pub kokoro_model: String,
    pub kokoro_voices_dir: String,
    pub voice_local_name: String,
    /// Quick actions the user wrote, in chip order.
    pub custom_actions: Vec<CustomAction>,
    /// Send the app in front and the local time with every request. On by default, because an
    /// answer that knows what you are looking at is the point; the panel says so on screen and
    /// the switch also gates the command, so nothing is shown that a request would not send.
    pub grounding: bool,
    /// Second brain: the notes folder the agent may read (and, with actions on, write). Blank
    /// disables the file tools and keeps every reply on the plain single-shot path.
    pub second_brain: String,
    /// Whether the agent may edit notes and run commands at all. Off by default: reads are
    /// always safe, actions are opt-in, and risky steps ask before they run either way.
    pub allow_actions: bool,
    /// Skip the per-step confirmation. Blocked steps stay blocked regardless of this.
    pub skip_allow: bool,
    /// Keep the last few exchanges on disk and feed them back to the next request. On by default
    /// because continuity is the point; the panel shows the count and has a Forget button.
    pub remember_chats: bool,
    /// A lighter agent for small local models: no screen tools, shorter guidance.
    pub lite_mode: bool,
    /// When a cloud request fails, answer with the local model instead of failing. Cloud to
    /// local only: a local request is never sent to the cloud.
    pub backup_local: bool,
    /// The first conversation each day starts with what is due.
    pub morning_briefing: bool,
    /// Comma-separated apps, sites, or title words focus mode nudges about; blank = defaults.
    pub focus_distractions: String,
    /// Microphone device id for dictation; blank = the system default.
    pub mic_device: String,
    /// What Nova calls the user; also names a new Second Brain ("<Name> OS").
    pub user_name: String,
    /// The first-run tour finished (or was skipped).
    pub onboarded: bool,
    /// Custom chords; blank fields fall back to the defaults.
    pub shortcuts: crate::shortcuts::Shortcuts,
    /// After a spoken reply finishes, open the mic hands-free for a follow-up.
    pub keep_listening: bool,
    /// Listen for "Hey Nova" (transcribed locally with Canary). Off by default.
    pub wake_word: bool,
    /// Gemini Live calls: model, prebuilt voice and key (blank key uses the voice or cloud key).
    pub live_model: String,
    pub live_voice: String,
    pub live_api_key: String,
    /// Speaking style (`personality`) and avatar tint (`look`), by id.
    pub personality: String,
    pub look: String,
    /// MCP servers Nova may use as tools.
    pub connections: Vec<crate::mcp::Connection>,
    /// A folder both computers share (OneDrive, Dropbox…) and the passphrase that encrypts it.
    pub sync_folder: String,
    pub sync_passphrase: String,
    /// Where requests go: "ask" (local), "auto" (cloud when set up) or "reason" (cloud). Used by
    /// the panel, the command pill, voice and the wake word alike.
    pub route: String,
    /// How to say words the voice gets wrong, one per line: `Babitdor = bah bit door`, or IPA
    /// between slashes: `Nova = /ˈnoʊvə/`. Applies to the local Kokoro voice.
    pub pronunciations: String,
    /// What Translate translates into by default.
    pub translate_to: String,
    /// The evening "here's what you finished" card, and the hour it may appear from.
    pub evening_recap: bool,
    pub recap_hour: u8,
    /// Offer help once when an error dialog appears or the user seems stuck.
    pub notice_stuck: bool,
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
            canary_model: String::new(),
            speak_replies: false,
            voice_engine: VoiceEngine::System,
            voice_cloud: VoiceCloud::Openai,
            voice_name: String::new(),
            voice_cloud_model: String::new(),
            voice_api_key: String::new(),
            kokoro_model: String::new(),
            kokoro_voices_dir: String::new(),
            voice_local_name: "af_heart".into(),
            custom_actions: Vec::new(),
            grounding: true,
            second_brain: String::new(),
            allow_actions: false,
            skip_allow: false,
            remember_chats: true,
            lite_mode: false,
            backup_local: true,
            morning_briefing: true,
            focus_distractions: String::new(),
            mic_device: String::new(),
            user_name: String::new(),
            onboarded: false,
            shortcuts: crate::shortcuts::Shortcuts::default(),
            keep_listening: false,
            wake_word: false,
            live_model: "gemini-3.8-live".into(),
            live_voice: "Kore".into(),
            live_api_key: String::new(),
            personality: "nova".into(),
            look: "nova".into(),
            connections: Vec::new(),
            sync_folder: String::new(),
            sync_passphrase: String::new(),
            route: "auto".into(),
            pronunciations: String::new(),
            translate_to: "English".into(),
            evening_recap: true,
            recap_hour: 18,
            notice_stuck: true,
        }
    }
}

impl Settings {
    /// One place that decides what a custom action may be. The panel trims as it types and this
    /// runs again on the way to disk, so a hand-edited settings.json gets the same list and a
    /// chip can never be wider than the row it shares.
    /// Older settings kept the cloud model in the "task planner" fields. Setup now shows only
    /// Local and Cloud, so those values move into the Cloud fields once, where they can be seen.
    pub fn adopt_legacy_cloud(mut self) -> Self {
        let legacy_cloud = self.provider == Provider::Openai
            && !self.api_key.trim().is_empty()
            && self.cloud_base_url.trim().is_empty()
            && self.cloud_model.trim().is_empty()
            && self.cloud_api_key.trim().is_empty();
        if legacy_cloud {
            self.cloud_base_url = self.base_url.clone();
            self.cloud_model = self.model.clone();
            self.cloud_api_key = self.api_key.clone();
        }
        self
    }

    pub fn sanitized(mut self) -> Self {
        self = self.adopt_legacy_cloud();
        self.custom_actions = self
            .custom_actions
            .into_iter()
            .filter_map(|action| {
                let label = action.label.replace(['\r', '\n'], " ").trim().to_string();
                let prompt = action.prompt.trim().to_string();
                if label.is_empty() || prompt.is_empty() {
                    return None;
                }
                Some(CustomAction {
                    label: label.chars().take(MAX_ACTION_LABEL).collect(),
                    prompt: prompt.chars().take(MAX_ACTION_PROMPT).collect(),
                })
            })
            .take(MAX_ACTIONS)
            .collect();
        self
    }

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

    /// The cloud voice's key. Its own field wins, then the cloud key, then the chat key `cloud`
    /// already resolved (saved field, legacy field, or the environment), so one saved key is
    /// enough for chat and speech both.
    pub fn voice_key(&self) -> String {
        let own = self.voice_api_key.trim();
        if !own.is_empty() {
            return own.to_owned();
        }
        self.cloud().api_key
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
        if let Ok(v) = std::env::var("NOVA_CANARY_MODEL") {
            if !v.trim().is_empty() {
                self.canary_model = v;
            }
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
        if let Ok(v) = std::env::var("NOVA_KOKORO_MODEL") {
            if !v.trim().is_empty() {
                self.kokoro_model = v;
            }
        }
        if let Ok(v) = std::env::var("NOVA_KOKORO_VOICES") {
            if !v.trim().is_empty() {
                self.kokoro_voices_dir = v;
            }
        }
        if let Ok(v) = std::env::var("NOVA_BRAIN") {
            if !v.trim().is_empty() {
                self.second_brain = v;
            }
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

/// A request with caller-built messages and, optionally, a `tools` array already in the
/// provider's shape. The agent loop uses this; everything else keeps `build_request`.
pub fn request_with(
    settings: &Settings,
    messages: serde_json::Value,
    tools: Option<serde_json::Value>,
) -> ChatRequest {
    // The loop always reads a stream; sizing from the real serialized messages (not an empty
    // placeholder prompt) is what keeps a long memory plus a screen question inside Ollama's
    // context window.
    let size = messages.to_string().len();
    let local_context = match size {
        0..=8192 => 4096,
        8193..=32768 => 16384,
        _ => 32768,
    };
    let (url, api_key) = match settings.provider {
        Provider::Openai => (
            format!("{}/chat/completions", settings.base()),
            (!settings.api_key.trim().is_empty()).then(|| settings.api_key.clone()),
        ),
        Provider::Ollama => (format!("{}/api/chat", settings.base()), None),
    };
    let mut body = match settings.provider {
        Provider::Openai => serde_json::json!({
            "model": settings.model,
            "messages": messages,
            "temperature": 0.4,
            "stream": true,
        }),
        Provider::Ollama => serde_json::json!({
            "model": settings.model,
            "messages": messages,
            "stream": true,
            "think": false,
            "keep_alive": "2m",
            "options": { "num_ctx": local_context, "num_predict": 512 },
        }),
    };
    if let Some(tools) = tools {
        body["tools"] = tools;
    }
    ChatRequest { url, body, api_key }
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

fn user_prompt_decompose(goal: &str, tiny: bool) -> String {
    if tiny {
        format!(
            "Goal: {goal}\n\nBreak it into {MIN_STEPS_HINT}-{MAX_STEPS} tiny steps, each 2-5 minutes. Start with the smallest possible first move."
        )
    } else {
        format!(
            "Goal: {goal}\n\nBreak it into {MIN_STEPS_HINT}-{MAX_STEPS} concrete steps, each 10-30 minutes, in the order to do them. Each step starts with a verb and says what done looks like."
        )
    }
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

/// Headers some providers require beyond the key. opencode.ai's gateway refuses a request with
/// no `x-opencode-session` ("MissingSessionID"); one id per app run groups Nova's requests.
fn provider_headers(url: &reqwest::Url) -> Vec<(&'static str, String)> {
    static SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let host = url.host_str().unwrap_or_default();
    if host == "opencode.ai" || host.ends_with(".opencode.ai") {
        let session = SESSION.get_or_init(|| {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
            format!("nova-{:x}-{:x}", std::process::id(), nanos)
        });
        return vec![("x-opencode-session", session.clone())];
    }
    Vec::new()
}

fn response(req: ChatRequest) -> Result<reqwest::blocking::Response, String> {
    let url = reqwest::Url::parse(&req.url).map_err(|e| format!("Invalid model endpoint: {e}"))?;
    // The whole streamed reply has to fit: a reasoning model working through screenshots can
    // take well over the old 45 seconds.
    let mut client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(concat!("NovaStars/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none());
    // Local context must not be forwarded through an environment-configured proxy.
    if is_loopback(&url) {
        client = client.no_proxy();
    }
    let client = client.build().map_err(|e| e.to_string())?;
    let mut builder = client.post(&req.url).json(&req.body);
    for (name, value) in provider_headers(&url) {
        builder = builder.header(name, value);
    }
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

/// One tool call the model asked for. `arguments` is always a JSON object; OpenAI streams it as
/// an argument-string that has to be assembled across chunks, Ollama sends it whole.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

/// One model turn: what it said and what it wants done. No calls means this turn is the answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub text: String,
    pub calls: Vec<ToolCall>,
}

/// Streams one model turn, forwarding text deltas as they arrive and collecting tool calls.
/// The plain-stream behavior (`stream`) is this function without the calls.
pub(crate) fn stream_turn(req: ChatRequest, delta: &dyn Fn(&str)) -> Result<Turn, String> {
    use std::io::{BufRead, BufReader, Read};
    let cloud = req.url.ends_with("/chat/completions");
    let reader = BufReader::new(response(req)?.take(4 * 1024 * 1024));
    let mut turn = Turn::default();
    let mut argument_fragments: Vec<String> = Vec::new();
    let mut finished = false;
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
            finished = true;
            break;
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
            turn.text.push_str(content);
            delta(content);
        }
        if cloud {
            if let Some(calls) = value
                .pointer("/choices/0/delta/tool_calls")
                .and_then(|v| v.as_array())
            {
                for call in calls {
                    let index = call["index"].as_u64().unwrap_or(0) as usize;
                    while argument_fragments.len() <= index {
                        argument_fragments.push(String::new());
                        turn.calls.push(ToolCall {
                            id: String::new(),
                            name: String::new(),
                            arguments: serde_json::Value::Null,
                        });
                    }
                    let slot = &mut turn.calls[index];
                    if let Some(id) = call["id"].as_str() {
                        slot.id = id.to_string();
                    }
                    if let Some(name) = call.pointer("/function/name").and_then(|v| v.as_str()) {
                        slot.name = name.to_string();
                    }
                    if let Some(fragment) =
                        call.pointer("/function/arguments").and_then(|v| v.as_str())
                    {
                        argument_fragments[index].push_str(fragment);
                    }
                }
            }
        } else if let Some(calls) = value.pointer("/message/tool_calls").and_then(|v| v.as_array()) {
            for (position, call) in calls.iter().enumerate() {
                let name = call
                    .pointer("/function/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let arguments = call
                    .pointer("/function/arguments")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                turn.calls.push(ToolCall {
                    id: call["id"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("call_{position}")),
                    name,
                    arguments,
                });
            }
        }
        if value["done"] == true
            || value
                .pointer("/choices/0/finish_reason")
                .is_some_and(|v| v.is_string())
        {
            finished = true;
            break;
        }
    }
    if !finished {
        return Err("The model connection closed before the answer finished.".into());
    }
    for (slot, fragment) in turn.calls.iter_mut().zip(argument_fragments) {
        if slot.arguments.is_null() {
            slot.arguments = if fragment.trim().is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(&fragment)
                    .unwrap_or(serde_json::json!({ "_unparsed": fragment }))
            };
        }
    }
    Ok(turn)
}

/// The pre-tool stream: text only, exactly as it always was.
pub(crate) fn stream(req: ChatRequest, delta: &dyn Fn(&str)) -> Result<String, String> {
    stream_turn(req, delta).map(|turn| turn.text)
}

fn chat_steps(settings: &Settings, user: &str) -> Result<Vec<String>, String> {
    let raw = send(build_request(settings, NOVA_SYSTEM, user))?;
    parse_steps(&extract_content(&raw)?)
}

pub fn decompose(settings: &Settings, goal: &str, tiny: bool) -> Result<Vec<String>, String> {
    chat_steps(settings, &user_prompt_decompose(goal, tiny))
}

pub fn split_step(settings: &Settings, step: &str) -> Result<Vec<String>, String> {
    chat_steps(settings, &user_prompt_split(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_planner_credentials_move_into_the_cloud_fields_once() {
        let old = Settings { base_url: "https://x.example/v1".into(), model: "m".into(), api_key: "k".into(), ..Settings::default() };
        let moved = old.adopt_legacy_cloud();
        assert_eq!((moved.cloud_base_url.as_str(), moved.cloud_model.as_str(), moved.cloud_api_key.as_str()), ("https://x.example/v1", "m", "k"));
        // Cloud fields the user filled in are never overwritten.
        let kept = Settings { cloud_model: "mine".into(), api_key: "k".into(), ..Settings::default() }.adopt_legacy_cloud();
        assert_eq!(kept.cloud_model, "mine");
        assert!(kept.cloud_base_url.is_empty());
    }

    #[test]
    fn opencode_requests_carry_one_session_id_and_others_carry_none() {
        let opencode = reqwest::Url::parse("https://opencode.ai/inference/go/openai/v1/chat/completions").unwrap();
        let first = provider_headers(&opencode);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, "x-opencode-session");
        assert_eq!(provider_headers(&opencode), first, "one id for the whole run");
        let openai = reqwest::Url::parse("https://api.openai.com/v1/chat/completions").unwrap();
        assert!(provider_headers(&openai).is_empty());
    }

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
        // The two fields added for custom buttons and grounding must not break an old file.
        assert!(parsed.custom_actions.is_empty());
        assert!(parsed.grounding);
        // Continuity is on for a settings file written before the field existed.
        assert!(parsed.remember_chats);
    }

    #[test]
    fn the_agent_request_always_streams_and_sizes_local_context_from_messages() {
        let settings = Settings::for_provider(Provider::Ollama);
        let messages = serde_json::json!([
            { "role": "system", "content": "system" },
            { "role": "user", "content": "question" },
        ]);
        let request = request_with(&settings, messages, Some(serde_json::json!([])));
        assert_eq!(request.body["stream"], true);
        assert_eq!(request.body["options"]["num_ctx"], 4096);
        assert!(request.body["tools"].is_array());

        let long = serde_json::json!([{ "role": "user", "content": "x".repeat(10_000) }]);
        let request = request_with(&settings, long, None);
        assert_eq!(request.body["options"]["num_ctx"], 16384);

        let cloud = Settings::default();
        let request = request_with(&cloud, serde_json::json!([]), None);
        assert_eq!(request.body["stream"], true);
        assert_eq!(request.url, "https://api.openai.com/v1/chat/completions");
    }

    #[test]
    fn custom_actions_are_trimmed_filtered_and_capped() {
        let action = |label: &str, prompt: &str| CustomAction {
            label: label.into(),
            prompt: prompt.into(),
        };
        let settings = Settings {
            custom_actions: vec![
                action("  Polite reply  ", "\n Rewrite politely \n"),
                action("   ", "no label"),
                action("no prompt", " "),
                action(&"x".repeat(40), &"y".repeat(MAX_ACTION_PROMPT + 40)),
            ]
            .into_iter()
            .chain((0..MAX_ACTIONS).map(|n| action(&format!("extra {n}"), "do it")))
            .collect(),
            ..Settings::default()
        }
        .sanitized();
        assert_eq!(settings.custom_actions.len(), MAX_ACTIONS);
        assert_eq!(settings.custom_actions[0].label, "Polite reply");
        assert_eq!(settings.custom_actions[0].prompt, "Rewrite politely");
        assert_eq!(settings.custom_actions[1].label.chars().count(), MAX_ACTION_LABEL);
        assert_eq!(
            settings.custom_actions[1].prompt.chars().count(),
            MAX_ACTION_PROMPT
        );
        // A newline in a label would wrap the chip, so it collapses to a space instead.
        assert_eq!(
            Settings {
                custom_actions: vec![action("two\nlines", "p")],
                ..Settings::default()
            }
            .sanitized()
            .custom_actions[0]
                .label,
            "two lines"
        );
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
        let steps = decompose(&settings, "clean the kitchen", true).expect("stub reply");
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], "clear one square of counter");
    }
}
