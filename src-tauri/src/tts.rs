//! Read-aloud for the three engines the Voice section offers.
//!
//! One dispatcher decides which engine speaks, so a failure can never leave silence or talk twice:
//! anything that is not the system voice hands the text to SAPI and reports a single line for the
//! panel to show inline.

use base64::Engine as _;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use tauri::{AppHandle, Emitter};

use crate::desktop;
use crate::llm::{Settings, VoiceCloud, VoiceEngine};

/// Audio for the renderer, which plays it through a blob URL. No decoder runs in Rust.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Audio {
    pub mime: &'static str,
    pub base64: String,
}

/// What a spoken reply turned out to be.
pub enum Speech {
    /// The Windows voice said it; the renderer has nothing to play.
    System,
    Audio(Audio),
}

/// 2 MB of base64 is about 1.5 MB of audio, far more than the 400 characters handed to a provider
/// can turn into. The cap keeps an endpoint that ignores `input` from pushing its whole answer
/// into the webview.
const MAX_AUDIO: usize = 2 * 1024 * 1024;

/// Speaks `text` with the configured engine and returns what happened plus, when the chosen
/// engine could not speak, the line that explains why. The system voice has already said the text
/// by then, so the notice is information, not a failure.
pub fn speak(text: &str, settings: &Settings) -> (Speech, Option<String>) {
    speak_with(text, settings, desktop::speak, crate::kokoro::synth)
}

/// `speak` with the Windows voice and the local engine injectable, so the dispatch itself is
/// testable without making the test machine talk or loading a model.
pub fn speak_with(
    text: &str,
    settings: &Settings,
    system: fn(&str) -> Result<(), String>,
    local: fn(&str, &Settings) -> Result<Audio, String>,
) -> (Speech, Option<String>) {
    // The markdown-stripping, 400-character excerpt is the one the system voice has always used,
    // and it is also what the cloud and local engines are asked to say.
    let spoken = desktop::speech_text(text);
    if spoken.trim().is_empty() {
        return (Speech::System, None);
    }
    match settings.voice_engine {
        // The system voice is the fallback itself, so its own failure is all there is to report.
        VoiceEngine::System => match system(&spoken) {
            Ok(()) => (Speech::System, None),
            Err(error) => (Speech::System, Some(error)),
        },
        VoiceEngine::Local => match local(&spoken, settings) {
            Ok(audio) => (Speech::Audio(audio), None),
            Err(error) => fall_back(&spoken, settings.voice_engine, &error, system),
        },
        VoiceEngine::Cloud => match cloud(&spoken, settings) {
            Ok(audio) => (Speech::Audio(audio), None),
            Err(error) => fall_back(&spoken, settings.voice_engine, &error, system),
        },
    }
}

/// Any engine that cannot speak still gets the reply heard, through the Windows voice.
fn fall_back(
    text: &str,
    engine: VoiceEngine,
    reason: &str,
    system: fn(&str) -> Result<(), String>,
) -> (Speech, Option<String>) {
    let _ = system(text);
    (
        Speech::System,
        Some(notice_for(engine_name(engine), reason)),
    )
}

/// One sentence for the panel; the engine names itself so the user knows which choice was skipped.
pub fn notice_for(engine: &str, reason: &str) -> String {
    format!("{engine} voice unavailable: {reason}. The Windows voice read it instead.")
}

fn engine_name(engine: VoiceEngine) -> &'static str {
    match engine {
        VoiceEngine::System => "system",
        VoiceEngine::Local => "local",
        VoiceEngine::Cloud => "cloud",
    }
}

fn cloud(text: &str, settings: &Settings) -> Result<Audio, String> {
    let key = settings.voice_key();
    if key.trim().is_empty() {
        return Err(format!(
            "no {} key is saved",
            provider_name(settings.voice_cloud)
        ));
    }
    match settings.voice_cloud {
        VoiceCloud::Gemini => gemini(text, &key, settings),
        // OpenRouter speaks the same request shape as OpenAI; only the endpoint and the defaults
        // differ, so one function covers both.
        provider => openai(text, &key, settings, provider),
    }
}

fn provider_name(provider: VoiceCloud) -> &'static str {
    match provider {
        VoiceCloud::Openai => "OpenAI",
        VoiceCloud::Gemini => "Gemini",
        VoiceCloud::Openrouter => "OpenRouter",
    }
}

/// Endpoint, model and voice for a provider. Blank fields fall back to that provider's documented
/// default, so the panel can leave them empty and still work.
///
/// shortcut: `gpt-4o-mini-tts` is deprecated with a shutdown date of 2027-01-06 and the docs point
/// new code at the Realtime API. Re-pin this default (and the endpoint above) before that date.
fn target(provider: VoiceCloud, settings: &Settings) -> (String, String, String) {
    let (base, model, voice) = match provider {
        // An OpenAI-compatible proxy is exactly what the cloud endpoint field already holds.
        VoiceCloud::Openai => (settings.cloud().base_url, "gpt-4o-mini-tts", "alloy"),
        VoiceCloud::Gemini => (
            "https://generativelanguage.googleapis.com/v1beta".to_string(),
            "gemini-3.8-flash-lite-tts",
            "Kore",
        ),
        VoiceCloud::Openrouter => (
            "https://openrouter.ai/api/v1".to_string(),
            "google/gemini-3.8-flash-lite-tts",
            "Kore",
        ),
    };
    let base = if base.trim().is_empty() {
        "https://api.openai.com/v1".to_string()
    } else {
        base
    };
    let model = if settings.voice_cloud_model.trim().is_empty() {
        model.to_string()
    } else {
        settings.voice_cloud_model.trim().to_string()
    };
    let voice = if settings.voice_name.trim().is_empty() {
        voice.to_string()
    } else {
        settings.voice_name.trim().to_string()
    };
    (base.trim_end_matches('/').to_string(), model, voice)
}

/// OpenAI's Speech API, and OpenRouter's clone of it: one JSON POST, MP3 bytes back.
fn openai(
    text: &str,
    key: &str,
    settings: &Settings,
    provider: VoiceCloud,
) -> Result<Audio, String> {
    let (base, model, voice) = target(provider, settings);
    let body = serde_json::json!({
        "model": model,
        "input": text,
        "voice": voice,
        "response_format": "mp3",
    });
    let bytes = post(
        &format!("{base}/audio/speech"),
        &[("Authorization", format!("Bearer {key}"))],
        &body,
    )?;
    // The docs promise an octet-stream of the format that was asked for, but a proxied model can
    // answer with the WAV it prefers; the browser needs the label to match the bytes.
    let mime = if bytes.starts_with(b"RIFF") {
        "audio/wav"
    } else {
        "audio/mpeg"
    };
    audio(&bytes, mime, MAX_AUDIO)
}

/// Gemini's Interactions endpoint. Current models answer with a complete 24 kHz WAV; the older
/// preview ones send headerless PCM, which a browser will not play until it has the RIFF header.
fn gemini(text: &str, key: &str, settings: &Settings) -> Result<Audio, String> {
    let (base, model, voice) = target(VoiceCloud::Gemini, settings);
    let body = serde_json::json!({
        "model": model,
        "input": [{ "type": "user_input", "content": [{ "type": "text", "text": text }] }],
        "response_format": { "type": "audio" },
        "generation_config": { "speech_config": [{ "voice": voice }] },
    });
    let reply = post(
        &format!("{base}/interactions"),
        &[("x-goog-api-key", key.to_string())],
        &body,
    )?;
    let reply: serde_json::Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("Gemini sent something that is not JSON: {error}"))?;
    let data = gemini_audio(&reply).ok_or("Gemini sent no audio")?;
    let pcm = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|error| format!("Gemini sent audio Nova could not read: {error}"))?;
    let bytes = if pcm.starts_with(b"RIFF") {
        pcm
    } else {
        wav_from_pcm(&pcm)
    };
    audio(&bytes, "audio/wav", MAX_AUDIO)
}

/// The last audio block of the model's output: `steps[].content[]` with `type: "audio"`.
fn gemini_audio(reply: &serde_json::Value) -> Option<&str> {
    let steps = reply.get("steps")?.as_array()?;
    let blocks = steps.iter().flat_map(|step| {
        step.get("content")
            .and_then(|content| content.as_array())
            .into_iter()
            .flatten()
    });
    let mut found = None;
    for block in blocks {
        if block.get("type").and_then(|kind| kind.as_str()) == Some("audio") {
            found = block.get("data").and_then(|data| data.as_str());
        }
    }
    found
}

fn post(
    url: &str,
    headers: &[(&str, String)],
    body: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("NovaStars")
        // A reply is read aloud as it arrives, so a hung request is worse than the system voice.
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let mut request = client.post(url).json(body);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let response = request
        .send()
        .map_err(|error| format!("{url} could not be reached: {error}"))?;
    let status = response.status();
    let bytes = response
        .bytes()
        .map_err(|error| format!("{url} stopped mid-answer: {error}"))?;
    if !status.is_success() {
        // The body carries the reason (bad key, unknown model). 300 characters is enough to act on
        // and keeps an HTML error page from becoming the notice.
        let detail: String = String::from_utf8_lossy(&bytes).chars().take(300).collect();
        return Err(format!("{url} answered HTTP {status}: {}", detail.trim()));
    }
    Ok(bytes.to_vec())
}

/// Base64 the bytes for IPC, refusing anything the player would choke on. `max_base64` is the
/// caller's budget: the cloud guard stays at 2 MB, the self-generated local WAV gets more.
pub(crate) fn audio(
    bytes: &[u8],
    mime: &'static str,
    max_base64: usize,
) -> Result<Audio, String> {
    let base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    if base64.len() > max_base64 {
        return Err("the audio was longer than Nova will hand to the player".to_string());
    }
    Ok(Audio { mime, base64 })
}

/// Headerless 24 kHz mono 16-bit samples are what an older Gemini TTS model sends, and what the
/// WAV header in front of them has to describe.
pub fn wav_from_pcm(pcm: &[u8]) -> Vec<u8> {
    const RATE: u32 = 24_000;
    const CHANNELS: u16 = 1;
    const BITS: u16 = 16;
    let block = CHANNELS * BITS / 8;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * u32::from(block)).to_le_bytes());
    wav.extend_from_slice(&block.to_le_bytes());
    wav.extend_from_slice(&BITS.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

/// One spoken piece of a streaming reply: audio for the renderer's sequencer.
#[derive(Clone, serde::Serialize)]
pub struct StreamChunk {
    pub id: u64,
    pub seq: u32,
    pub mime: &'static str,
    pub base64: String,
}

/// Cuts a streaming reply into speakable sentences as the deltas arrive.
///
/// Not everything a good answer contains should be read aloud: code fences are dropped whole,
/// list bullets are dropped, links keep their words but lose the URL, and emphasis markers are
/// stripped. The splitter is pure, so the sentence rules are unit-tested rather than listened to.
#[derive(Default)]
pub struct SentenceSplitter {
    buffer: String,
    in_fence: bool,
    /// Consecutive backticks, so a fence split across model deltas is still recognized.
    fence: u8,
}

/// A sentence longer than this is cut at the last space: a 400-character single sentence would
/// synthesize for too long and hold the next one hostage.
const MAX_SENTENCE: usize = 300;
/// How much waiting text one synthesis may take after the first sentence.
const BATCH_CHARS: usize = 280;

/// Abbreviations whose period is not a sentence end (lower case, with the period).
const ABBREVIATIONS: &[&str] = &[
    "e.g.", "i.e.", "etc.", "vs.", "mr.", "mrs.", "ms.", "dr.", "prof.", "st.", "jr.", "sr.",
    "approx.", "no.", "fig.", "inc.", "ltd.", "co.", "dept.", "est.", "min.", "max.", "a.m.", "p.m.",
];

impl SentenceSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one delta and returns every sentence it completed. Fenced code is dropped as it
    /// arrives, including when the three backticks are split across deltas.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        for character in delta.chars() {
            if character == '`' {
                self.fence = (self.fence + 1).min(3);
                if self.fence == 3 {
                    self.in_fence = !self.in_fence;
                    self.fence = 0;
                    // Words on either side of a fenced block must not run together.
                    if !self.buffer.is_empty() && !self.buffer.ends_with(char::is_whitespace) {
                        self.buffer.push(' ');
                    }
                }
                continue;
            }
            if self.in_fence {
                self.fence = 0;
                continue;
            }
            // One or two backticks are inline-code markers; `speakable` handles the rest.
            self.fence = 0;
            self.buffer.push(character);
        }
        self.drain()
    }

    /// Flushes whatever the stream left mid-sentence, cutting an overlong tail safely.
    pub fn finish(mut self) -> Vec<String> {
        let mut spoken = self.drain();
        while !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            let (sentence, tail) = split_overlong(&rest);
            let sentence = speakable(sentence);
            if !sentence.trim().is_empty() {
                spoken.push(sentence.trim().to_string());
            }
            self.buffer = tail.to_string();
        }
        spoken
    }

    /// Emits every complete sentence currently in the buffer, or cuts an overlong one at a space.
    fn drain(&mut self) -> Vec<String> {
        let mut spoken = Vec::new();
        loop {
            let buffer = self.buffer.clone();
            let Some(end) = sentence_end(&buffer) else {
                if buffer.chars().count() > MAX_SENTENCE {
                    let (sentence, rest) = split_overlong(&buffer);
                    self.buffer = rest.to_string();
                    let sentence = speakable(sentence);
                    if !sentence.trim().is_empty() {
                        spoken.push(sentence.trim().to_string());
                    }
                    continue;
                }
                break;
            };
            let sentence = speakable(&buffer[..end]);
            self.buffer = buffer[end..].to_string();
            if !sentence.trim().is_empty() {
                spoken.push(sentence.trim().to_string());
            }
        }
        spoken
    }
}

/// Split at a UTF-8 boundary no later than `MAX_SENTENCE` characters, preferring a space.
fn split_overlong(text: &str) -> (&str, &str) {
    let boundary = text
        .char_indices()
        .nth(MAX_SENTENCE)
        .map_or(text.len(), |(index, _)| index);
    let cut = text[..boundary]
        .rfind(char::is_whitespace)
        .filter(|index| *index > 0)
        .unwrap_or(boundary);
    text.split_at(cut)
}

/// The first index after a sentence-ending punctuation, when followed by a space, a line end, or
/// the end of the text.
fn sentence_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if !matches!(byte, b'.' | b'!' | b'?') {
            continue;
        }
        if *byte == b'.' {
            let line_start = text[..index].rfind('\n').map_or(0, |start| start + 1);
            let prefix = text[line_start..index].trim();
            if !prefix.is_empty() && prefix.chars().all(|character| character.is_ascii_digit()) {
                // The period in a numbered list item is not the end of a sentence.
                continue;
            }
            let word_start = text[..index].rfind(char::is_whitespace).map_or(0, |at| at + 1);
            let word = text[word_start..=index].trim_start_matches(['(', '"', '\'', '“']).to_lowercase();
            let initial = word.chars().count() == 2 && word.starts_with(|c: char| c.is_alphabetic());
            if ABBREVIATIONS.contains(&word.as_str()) || initial {
                continue;
            }
        }
        let mut end = index + 1;
        // Keep closing quotes and brackets with the sentence they close.
        while let Some(character) = text[end..].chars().next() {
            if matches!(character, '"' | '\'' | '”' | '’' | ')' | ']') {
                end += character.len_utf8();
            } else {
                break;
            }
        }
        if text[end..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
        {
            return Some(end);
        }
    }
    None
}

/// What a piece of reply text sounds like when read: links become their words, code spans and
/// emphasis lose their markers, list bullets and bare URLs are dropped.
fn speakable(text: &str) -> String {
    let mut spoken = String::new();
    for line in text.split('\n') {
        let trimmed = line.trim();
        let first = trimmed.split_whitespace().next().unwrap_or_default();
        let numbered = first
            .strip_suffix('.')
            .or_else(|| first.strip_suffix(')'))
            .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()));
        let is_list = ["- ", "* ", "+ "].iter().any(|mark| trimmed.starts_with(mark)) || numbered;
        let item = if is_list {
            trimmed.trim_start_matches(['-', '*', '+']).trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start_matches(['.', ')']).trim()
        } else {
            trimmed
        };
        let mut spoke = strip_markdown(item);
        if spoke.contains("://") {
            spoke = spoke
                .split_whitespace()
                .filter(|word| !word.contains("://"))
                .collect::<Vec<_>>()
                .join(" ");
        }
        if spoke.trim().is_empty() {
            continue;
        }
        // A list item is its own short sentence, so it gets the pause a period gives.
        if is_list && spoke.trim_end().ends_with(|c: char| c.is_alphanumeric()) {
            spoke = format!("{}.", spoke.trim_end());
        }
        if !spoken.is_empty() {
            spoken.push(' ');
        }
        spoken.push_str(spoke.trim());
    }
    say_it(&spoken)
}

/// Text as a person would read it aloud: abbreviations, symbols and ordinals become words, and
/// emoji are dropped rather than read by name.
fn say_it(text: &str) -> String {
    use std::sync::LazyLock;
    static WORDS: LazyLock<Vec<(regex::Regex, &'static str)>> = LazyLock::new(|| {
        [
            (r"(?i)\be\.g\.", "for example"),
            (r"(?i)\bi\.e\.", "that is"),
            (r"(?i)\betc\.", "et cetera"),
            (r"(?i)\bvs\.?(\s)", "versus$1"),
            (r"(?i)\bapprox\.", "approximately"),
            (r"\bMr\.", "Mister"),
            (r"\bMrs\.", "Missus"),
            (r"\bDr\.", "Doctor"),
            (r"(\d)\s?%", "$1 percent"),
            (r"(\d)\s?°C\b", "$1 degrees Celsius"),
            (r"(\d)\s?°F\b", "$1 degrees Fahrenheit"),
            (r"(\d)\s?°", "$1 degrees"),
            (r"\s&\s", " and "),
            (r"\s(?:->|→|=>)\s", " to "),
            (r"\s\+\s", " plus "),
            (r"\s=\s", " equals "),
            (r"~\s?(\d)", "about $1"),
            // Letters only: 11/29 and 1/2 are dates and fractions, not choices.
            (r"([A-Za-z])/([A-Za-z])", "$1 or $2"),
        ]
        .into_iter()
        .map(|(pattern, words)| (regex::Regex::new(pattern).expect("speech pattern"), words))
        .collect()
    });
    static ORDINAL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\b(\d{1,2})(st|nd|rd|th)\b").expect("ordinal pattern"));
    let mut out = text.chars().filter(|c| !is_emoji(*c)).collect::<String>();
    for (pattern, words) in WORDS.iter() {
        out = pattern.replace_all(&out, *words).into_owned();
    }
    out = ORDINAL
        .replace_all(&out, |caps: &regex::Captures| {
            caps[1].parse::<usize>().ok().and_then(ordinal_word).map_or_else(|| caps[0].to_string(), str::to_string)
        })
        .into_owned();
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D)
}

fn ordinal_word(n: usize) -> Option<&'static str> {
    const WORDS: [&str; 32] = [
        "", "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth",
        "eleventh", "twelfth", "thirteenth", "fourteenth", "fifteenth", "sixteenth", "seventeenth",
        "eighteenth", "nineteenth", "twentieth", "twenty-first", "twenty-second", "twenty-third",
        "twenty-fourth", "twenty-fifth", "twenty-sixth", "twenty-seventh", "twenty-eighth",
        "twenty-ninth", "thirtieth", "thirty-first",
    ];
    WORDS.get(n).copied().filter(|word| !word.is_empty())
}

fn strip_markdown(text: &str) -> String {
    let text = text.trim_start_matches(['#', '>', ' ']);
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        match char {
            '`' | '*' | '_' | '#' => continue,
            '[' => {
                // [words](url) keeps the words.
                let mut label = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == ']' {
                        closed = true;
                        break;
                    }
                    label.push(inner);
                }
                if closed {
                    plain.push_str(&label);
                    // Swallow the (url) part, if it is there.
                    if chars.peek() == Some(&'(') {
                        for inner in chars.by_ref() {
                            if inner == ')' {
                                break;
                            }
                        }
                    }
                } else {
                    plain.push('[');
                    plain.push_str(&label);
                }
            }
            other => plain.push(other),
        }
    }
    plain
}

/// What the streaming speaker is doing: the id it speaks for, and a flag the stop command and
/// the worker both watch. Only one reply speaks at a time; starting a new one stops the old.
static STREAMING: Mutex<Option<Streaming>> = Mutex::new(None);

struct Streaming {
    id: u64,
    stop: Arc<AtomicBool>,
}

/// A reply's voice. Splitting happens on the model-stream thread; only synthesis runs on the
/// worker, so a slow Kokoro or cloud request never holds up incoming text. Once started, the
/// stream owns the reply's speech even when there is nothing speakable or the user interrupts it;
/// the renderer must never fall back and read the full reply over the user.
pub(crate) struct StreamingSpeaker {
    sender: Option<mpsc::Sender<String>>,
    splitter: Mutex<SentenceSplitter>,
    stop: Arc<AtomicBool>,
    id: u64,
    finished: bool,
}

/// Starts speaking a reply with the configured engine, replacing any speaker already running.
/// `None` when read-aloud is off or the caller did not reserve a speech id.
pub(crate) fn start_streaming(
    app: &AppHandle,
    id: Option<u64>,
    settings: &Settings,
) -> Option<StreamingSpeaker> {
    // A new answer always silences the previous one, even if read-aloud was just switched off.
    stop_streaming();
    let id = id.filter(|_| settings.speak_replies)?;
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, queue) = mpsc::channel::<String>();
    let engine = settings.clone();
    let worker = app.clone();
    let stop_flag = stop.clone();
    std::thread::spawn(move || {
        let mut seq = 0u32;
        let mut first = true;
        while let Ok(mut text) = queue.recv() {
            // The first sentence goes out alone so the voice starts quickly. After that, every
            // sentence already waiting is spoken in one breath: the intonation carries across
            // them instead of resetting, and there are fewer seams between clips.
            if !first {
                while text.chars().count() < BATCH_CHARS {
                    match queue.try_recv() {
                        Ok(more) => {
                            text.push(' ');
                            text.push_str(&more);
                        }
                        Err(_) => break,
                    }
                }
            }
            first = false;
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            speak_one(&worker, &engine, &text, id, &mut seq);
        }
        clear_stream(id);
    });
    let speaker = StreamingSpeaker {
        sender: Some(sender),
        splitter: Mutex::new(SentenceSplitter::new()),
        stop,
        id,
        finished: false,
    };
    *STREAMING.lock().expect("the speaker registry never poisons") =
        Some(Streaming { id: speaker.id, stop: speaker.stop.clone() });
    Some(speaker)
}

/// Speaks one sentence through the ordinary dispatcher: its engine choice and its
/// fall-back-to-Windows-voice behaviour are exactly what a full reply gets.
fn speak_one(app: &AppHandle, settings: &Settings, sentence: &str, id: u64, seq: &mut u32) {
    let (speech, notice) = speak(sentence, settings);
    if let Some(message) = notice {
        let _ = app.emit("nova-speech", serde_json::json!({ "engine": settings.voice_engine, "message": message }));
    }
    if let Speech::Audio(audio) = speech {
        let _ = app.emit(
            "nova-speech-chunk",
            StreamChunk { id, seq: *seq, mime: audio.mime, base64: audio.base64 },
        );
        *seq += 1;
    }
}

impl StreamingSpeaker {
    /// Hands one streamed delta to the speaker.
    pub fn feed(&self, delta: &str) {
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut splitter) = self.splitter.lock() else {
            return;
        };
        for sentence in splitter.push(delta) {
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            if self.sender.as_ref().is_none_or(|sender| sender.send(sentence).is_err()) {
                return;
            }
        }
    }

    /// Flushes the final partial sentence and reports that streaming speech owns this reply.
    /// The worker may still be synthesizing; the renderer's sequencer owns playback. This stays
    /// true after an interrupt, so finishing the answer cannot restart speech over the user.
    pub fn finish(&mut self) -> bool {
        self.finished = true;
        let sender = self.sender.take();
        if !self.stop.load(Ordering::Acquire) {
            if let Ok(mut splitter) = self.splitter.lock() {
                for sentence in std::mem::take(&mut *splitter).finish() {
                    if let Some(sender) = &sender {
                        if sender.send(sentence).is_err() {
                            break;
                        }
                    }
                }
            }
        }
        true
    }

    /// Aborts without flushing an incomplete answer. Used on errors, unmount and explicit stop.
    pub fn cancel(&mut self) {
        self.finished = true;
        self.stop.store(true, Ordering::Release);
        self.sender = None;
        if clear_stream(self.id) {
            desktop::speak_cancel();
        }
    }

}

impl Drop for StreamingSpeaker {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel();
        }
    }
}

/// Remove only this speaker's registry slot; an older worker must never clear a newer reply.
fn clear_stream(id: u64) -> bool {
    let mut registry = STREAMING.lock().expect("the speaker registry never poisons");
    if registry.as_ref().is_some_and(|streaming| streaming.id == id) {
        registry.take();
        true
    } else {
        false
    }
}

/// Whether a streamed reply is still being synthesized (its audio may still be queued in the panel).
pub(crate) fn streaming_active() -> bool {
    STREAMING.lock().expect("the speaker registry never poisons").is_some()
}

/// Stops the reply that is currently speaking, if any: the worker stops between sentences, the
/// renderer drops stale chunks, and the system voice purges what it has queued. Purging SAPI is
/// unconditional because a one-shot `speak_text` may be talking even when no stream is registered.
pub(crate) fn stop_streaming() {
    let streaming = STREAMING.lock().expect("the speaker registry never poisons").take();
    if let Some(streaming) = streaming {
        streaming.stop.store(true, Ordering::Release);
    }
    desktop::speak_cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    // Per-thread, because `fn` pointers cannot capture and every test runs on its own thread.
    thread_local! {
        static SPOKEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Stands in for the Windows voice: counts the sentences it was handed.
    fn record(_text: &str) -> Result<(), String> {
        SPOKEN.with(|count| count.set(count.get() + 1));
        Ok(())
    }

    fn spoken() -> usize {
        SPOKEN.with(std::cell::Cell::get)
    }

    fn split(deltas: &[&str]) -> Vec<String> {
        let mut splitter = SentenceSplitter::new();
        let mut sentences = Vec::new();
        for delta in deltas {
            sentences.extend(splitter.push(delta));
        }
        sentences.extend(splitter.finish());
        sentences
    }

    #[test]
    fn streaming_sentences_cross_delta_boundaries() {
        assert_eq!(
            split(&["Hello", " wor", "ld. Next", " one!"]),
            ["Hello world.", "Next one!"]
        );
    }

    #[test]
    fn code_fences_and_urls_are_not_read_aloud_but_list_items_are() {
        // List items used to be skipped, which left gaps in the answer; they are read now,
        // without their bullets or numbers.
        assert_eq!(
            split(&[
                "Before. ```rust\nconst secret = 1;\n```\n",
                "- read this\n1. and this\n",
                "[Read the docs](https://example.org) now."
            ]),
            ["Before.", "read this. and this. Read the docs now."]
        );
    }

    #[test]
    fn a_fence_split_across_deltas_still_hides_its_code() {
        assert_eq!(
            split(&["Before. ``", "`\nhidden();\n", "```\nAfter."]),
            ["Before.", "After."]
        );
    }

    #[test]
    fn an_overlong_unicode_tail_is_split_without_panicking() {
        let sentences = split(&[&"é".repeat(350)]);
        assert_eq!(sentences.len(), 2);
        assert_eq!(sentences[0].chars().count(), 300);
        assert_eq!(sentences[1].chars().count(), 50);
        assert!(sentences.iter().all(|sentence| sentence.chars().all(|c| c == 'é')));
    }

    /// Stands in for the local engine on tests that must never reach it.
    fn never_local(_text: &str, _settings: &Settings) -> Result<Audio, String> {
        panic!("this dispatch must not consult the local engine");
    }

    /// A local engine that works.
    fn working_local(_text: &str, _settings: &Settings) -> Result<Audio, String> {
        Ok(Audio { mime: "audio/wav", base64: "UklGRg==".to_string() })
    }

    /// A local engine whose model is missing.
    fn broken_local(_text: &str, _settings: &Settings) -> Result<Audio, String> {
        Err("the local voice model file is missing".to_string())
    }

    #[test]
    fn wav_header_describes_24_khz_mono_16_bit() {
        let wav = wav_from_pcm(&[1, 2, 3, 4]);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 40);
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 48_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 4);
        assert_eq!(&wav[44..], &[1, 2, 3, 4]);
        assert_eq!(wav.len(), 48);
    }

    #[test]
    fn a_cloud_failure_is_spoken_by_the_system_voice_exactly_once() {
        let settings = Settings {
            voice_engine: VoiceEngine::Cloud,
            ..Settings::default()
        };
        let before = spoken();
        let (speech, notice) = speak_with("The build failed.", &settings, record, never_local);
        assert!(
            matches!(speech, Speech::System),
            "a failed cloud voice must never return audio"
        );
        assert_eq!(spoken() - before, 1, "the reply is still read aloud, once");
        let notice = notice.expect("a fallback has to say why");
        assert!(notice.starts_with("cloud voice unavailable:"), "{notice}");
        assert!(notice.contains("OpenAI key"), "{notice}");
    }

    #[test]
    fn the_local_engine_speaks_audio_and_the_system_voice_stays_silent() {
        let settings = Settings {
            voice_engine: VoiceEngine::Local,
            ..Settings::default()
        };
        let before = spoken();
        let (speech, notice) = speak_with("Anything.", &settings, record, working_local);
        assert!(matches!(speech, Speech::Audio(_)));
        assert!(notice.is_none());
        assert_eq!(spoken(), before, "a working local voice never touches SAPI");
    }

    #[test]
    fn a_local_failure_is_spoken_by_the_system_voice_exactly_once() {
        let settings = Settings {
            voice_engine: VoiceEngine::Local,
            ..Settings::default()
        };
        let before = spoken();
        let (speech, notice) = speak_with("Anything.", &settings, record, broken_local);
        assert!(matches!(speech, Speech::System));
        assert_eq!(spoken() - before, 1);
        let notice = notice.expect("a fallback has to say why");
        assert!(notice.starts_with("local voice unavailable:"), "{notice}");
        assert!(notice.contains("model file is missing"), "{notice}");
    }

    #[test]
    fn a_missing_local_model_never_reports_the_placeholder() {
        let settings = Settings {
            voice_engine: VoiceEngine::Local,
            ..Settings::default()
        };
        // The stub from Phase 1 is gone: whatever the engine says is what the notice shows.
        let (speech, notice) = speak_with("Anything.", &settings, record, broken_local);
        assert!(matches!(speech, Speech::System));
        assert!(!notice.unwrap().contains("not installed"));
    }

    #[test]
    fn nothing_to_say_says_nothing() {
        let settings = Settings {
            voice_engine: VoiceEngine::Cloud,
            ..Settings::default()
        };
        let before = spoken();
        let (speech, notice) = speak_with("  **  ", &settings, record, never_local);
        assert!(matches!(speech, Speech::System));
        assert!(notice.is_none());
        assert_eq!(spoken(), before);
    }

    #[test]
    fn the_voice_key_falls_back_to_the_cloud_then_the_chat_key() {
        let mut settings = Settings {
            api_key: "chat".into(),
            ..Settings::default()
        };
        assert_eq!(
            settings.voice_key(),
            "chat",
            "the chat key speaks when nothing voice-specific is saved"
        );
        settings.cloud_api_key = "cloud".into();
        assert_eq!(settings.voice_key(), "cloud");
        settings.voice_api_key = "voice".into();
        assert_eq!(settings.voice_key(), "voice");
    }

    #[test]
    fn audio_over_the_cap_is_refused() {
        let oversized = vec![0u8; MAX_AUDIO * 3 / 4 + 8];
        assert!(audio(&oversized, "audio/mpeg", MAX_AUDIO).is_err());
        let small = audio(b"RIFF", "audio/wav", MAX_AUDIO).unwrap();
        assert_eq!(small.mime, "audio/wav");
        assert_eq!(small.base64, "UklGRg==");
    }

    #[test]
    fn the_local_cap_is_wider_than_the_cloud_guard() {
        // A 400-character reply can stretch past a minute of audio; the self-generated WAV must
        // fit while a hostile endpoint stays at the 2 MB guard.
        let long = vec![0u8; MAX_AUDIO]; // ~2.7 MB of base64, over the cloud cap
        assert!(audio(&long, "audio/wav", MAX_AUDIO).is_err());
        assert!(audio(&long, "audio/wav", 8 * 1024 * 1024).is_ok());
    }

    #[test]
    fn gemini_audio_is_the_last_audio_block() {
        let reply = serde_json::json!({
            "steps": [
                { "type": "user_input", "content": [] },
                { "type": "model_output", "content": [
                    { "type": "audio", "data": "b2xk" },
                    { "type": "audio", "data": "bmV3" }
                ]}
            ]
        });
        assert_eq!(gemini_audio(&reply), Some("bmV3"));
        assert_eq!(gemini_audio(&serde_json::json!({ "steps": [] })), None);
    }

    #[test]
    fn sentence_splitter_releases_complete_sentences_and_drops_fences() {
        let mut splitter = SentenceSplitter::new();
        let mut spoken = Vec::new();
        spoken.extend(splitter.push("Hello there. This is "));
        spoken.extend(splitter.push("partial"));
        assert_eq!(spoken, ["Hello there."]);
        spoken.extend(splitter.push(". Second sentence!\n```rust\ncode()\n```\nThird?"));
        spoken.extend(splitter.finish());
        assert_eq!(spoken, ["Hello there.", "This is partial.", "Second sentence!", "Third?"]);
    }

    #[test]
    fn speakable_keeps_link_words_and_drops_urls_and_lists() {
        let plain = speakable("See [the docs](https://example.com) for details.\n- first\n1. second\nhttps://alone.example\nDone.");
        assert_eq!(plain, "See the docs for details. first. second. Done.");
    }

    #[test]
    fn text_is_said_the_way_a_person_reads_it() {
        assert_eq!(say_it("Use tabs, e.g. in Go & Rust (approx. 90% of files)."), "Use tabs, for example in Go and Rust (approximately 90 percent of files).");
        assert_eq!(say_it("Meet Dr. Lee on the 3rd at 21°C 🙂"), "Meet Doctor Lee on the third at 21 degrees Celsius");
        assert_eq!(say_it("Pick read/write, A -> B"), "Pick read or write, A to B");
        assert_eq!(say_it("the 45th and 1st"), "the 45th and first");
    }

    #[test]
    fn abbreviations_and_initials_do_not_end_a_sentence() {
        let mut splitter = SentenceSplitter::new();
        let spoken = splitter.push("Try a tool, e.g. Notepad. Ask Dr. Lee and J. Smith today. Next one");
        assert_eq!(spoken, ["Try a tool, for example Notepad.", "Ask Doctor Lee and J. Smith today."]);
    }
}
