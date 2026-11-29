//! Memory of past conversation: a small, bounded transcript kept next to Nova's settings.
//!
//! Only the user's request and Nova's final answer are stored — never attached screens, images,
//! clipboard contents, or grounding metadata. The store lives in the app data folder (not the
//! Second Brain, which belongs to the user's notes), is capped, and can be cleared in one click.
//! A corrupt file is preserved rather than overwritten; chat continues without memory.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const VERSION: u8 = 1;
pub const MAX_EXCHANGES: usize = 40;
const MAX_PROMPT_CHARS: usize = 2_000;
const MAX_REPLY_CHARS: usize = 8_000;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_MODEL_CHARS: usize = 120;
const MAX_ACTION_CHARS: usize = 32;

/// How much transcript reaches one model request. The file can hold more; the prompt stays small
/// because the default local model has a 4K context window.
pub const MAX_HISTORY_CHARS: usize = 6_000;

/// Mutations are read-modify-write; one process-wide lock keeps two concurrent asks from losing
/// each other's exchange.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exchange {
    pub at: u64,
    pub action: String,
    pub prompt: String,
    pub reply: String,
    pub model: String,
    pub local: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub version: u8,
    #[serde(default)]
    pub exchanges: Vec<Exchange>,
}

impl Default for Conversation {
    fn default() -> Self {
        Self {
            version: VERSION,
            exchanges: Vec::new(),
        }
    }
}

impl Conversation {
    /// Loads the store. A missing file is an empty conversation; an unreadable or invalid one is
    /// an error so the caller never silently replaces the user's data.
    pub fn load(path: &Path) -> Result<Self, String> {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(format!("Couldn't inspect the conversation store: {error}")),
        };
        if metadata.len() > MAX_FILE_BYTES as u64 {
            return Err("The conversation store is larger than Nova allows.".into());
        }
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("Couldn't read the conversation store: {error}"))?;
        let mut conversation: Self = serde_json::from_str(&text)
            .map_err(|error| format!("The conversation store is not valid JSON: {error}"))?;
        if conversation.version != VERSION {
            return Err(format!(
                "The conversation store uses unsupported version {}.",
                conversation.version
            ));
        }
        conversation.sanitize();
        Ok(conversation)
    }

    /// Writes the store atomically. Callers must not call this after a failed `load`: that is how a
    /// corrupt file would be destroyed.
    fn save_unlocked(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| error.to_string())?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err("The conversation store would be larger than Nova allows.".into());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Couldn't prepare the storage folder: {error}"))?;
        }
        let temporary = unique_temp(path);
        let mut file = std::fs::File::create(&temporary)
            .map_err(|error| format!("Couldn't create the conversation store: {error}"))?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|error| format!("Couldn't write the conversation store: {error}"))?;
        std::fs::rename(&temporary, path).map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            format!("Couldn't replace the conversation store: {error}")
        })
    }

    /// Keeps the newest exchanges and trims every field to its cap. Applied on load as well as on
    /// record, so a hand-edited file cannot grow the prompt without bound.
    pub fn sanitize(&mut self) {
        if self.version == 0 {
            self.version = VERSION;
        }
        if self.exchanges.len() > MAX_EXCHANGES {
            let keep_from = self.exchanges.len() - MAX_EXCHANGES;
            self.exchanges.drain(..keep_from);
        }
        for exchange in &mut self.exchanges {
            exchange.prompt = truncate(exchange.prompt.trim(), MAX_PROMPT_CHARS);
            exchange.reply = truncate(exchange.reply.trim(), MAX_REPLY_CHARS);
            exchange.model = truncate(exchange.model.trim(), MAX_MODEL_CHARS);
            exchange.action = truncate(exchange.action.trim(), MAX_ACTION_CHARS);
        }
        self.exchanges.retain(|exchange| !exchange.prompt.is_empty() && !exchange.reply.is_empty());
    }
}

/// Appends one successful exchange and saves. An empty prompt or reply is not worth remembering.
pub fn record(
    path: &Path,
    action: &str,
    prompt: &str,
    reply: &str,
    model: &str,
    local: bool,
) -> Result<(), String> {
    let prompt = prompt.trim();
    let reply = reply.trim();
    if prompt.is_empty() || reply.is_empty() {
        return Ok(());
    }
    let _guard = LOCK.lock().expect("the conversation lock never poisons");
    let mut conversation = Conversation::load(path)?;
    conversation.exchanges.push(Exchange {
        at: now(),
        action: truncate(action, MAX_ACTION_CHARS),
        prompt: truncate(prompt, MAX_PROMPT_CHARS),
        reply: truncate(reply, MAX_REPLY_CHARS),
        model: truncate(model, MAX_MODEL_CHARS),
        local,
    });
    conversation.sanitize();
    conversation.save_unlocked(path)
}

/// The most recent exchanges that fit in the prompt budget, oldest first. Any load failure means
/// no memory for this request, never a failed answer.
pub fn recent(path: &Path, max_chars: usize) -> Vec<(String, String)> {
    let Ok(conversation) = Conversation::load(path) else {
        return Vec::new();
    };
    let mut budget = max_chars;
    let mut pairs = Vec::new();
    for exchange in conversation.exchanges.iter().rev() {
        let prompt_length = exchange.prompt.chars().count();
        let reply_length = exchange.reply.chars().count();
        let cost = prompt_length + reply_length;
        if cost > budget {
            // Keep the newest exchange even when it alone is over budget, split between request
            // and answer so the model still sees the most recent thing that was said.
            if pairs.is_empty() && budget > 2 {
                let prompt_budget = (budget / 3).max(1);
                let reply_budget = budget.saturating_sub(prompt_budget).max(1);
                pairs.push((
                    truncate(&exchange.prompt, prompt_budget),
                    truncate(&exchange.reply, reply_budget),
                ));
            }
            break;
        }
        pairs.push((exchange.prompt.clone(), exchange.reply.clone()));
        budget -= cost;
        if budget < 64 {
            break;
        }
    }
    pairs.reverse();
    pairs
}

/// Removes the store. Missing is already clear, so that is success.
pub fn clear(path: &Path) -> Result<(), String> {
    let _guard = LOCK.lock().expect("the conversation lock never poisons");
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("Couldn't clear the conversation store: {error}")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub count: usize,
    pub last_at: Option<u64>,
}

pub fn status(path: &Path) -> Status {
    match Conversation::load(path) {
        Ok(conversation) => Status {
            count: conversation.exchanges.len(),
            last_at: conversation.exchanges.last().map(|exchange| exchange.at),
        },
        Err(_) => Status {
            count: 0,
            last_at: None,
        },
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut cut = text.chars().take(limit).collect::<String>();
    cut.push('…');
    cut
}

fn unique_temp(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("conversations");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    path.with_file_name(format!(".{name}.{}-{stamp}.tmp", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nova-conversation-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("conversations.json")
    }

    #[test]
    fn missing_store_is_empty_and_round_trips() {
        let path = scratch("roundtrip");
        assert_eq!(Conversation::load(&path).unwrap().exchanges.len(), 0);
        record(&path, "ask", "  what failed?  ", "  a dependency  ", "llama", true).unwrap();
        let loaded = Conversation::load(&path).unwrap();
        assert_eq!(loaded.exchanges.len(), 1);
        assert_eq!(loaded.exchanges[0].prompt, "what failed?");
        assert_eq!(loaded.exchanges[0].reply, "a dependency");
        assert_eq!(loaded.exchanges[0].action, "ask");
        assert!(loaded.exchanges[0].at > 0);
    }

    #[test]
    fn empty_prompts_and_replies_are_not_stored() {
        let path = scratch("empty");
        record(&path, "ask", " ", "answer", "m", true).unwrap();
        record(&path, "ask", "question", "", "m", true).unwrap();
        assert_eq!(Conversation::load(&path).unwrap().exchanges.len(), 0);
    }

    #[test]
    fn corrupt_files_are_preserved_and_status_stays_calm() {
        let path = scratch("corrupt");
        std::fs::write(&path, b"{broken").unwrap();
        assert!(Conversation::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
        assert_eq!(status(&path), Status { count: 0, last_at: None });
        // Recording refuses rather than replacing the user's file.
        assert!(record(&path, "ask", "q", "a", "m", true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
    }

    #[test]
    fn the_oldest_exchanges_fall_off_at_the_cap() {
        let path = scratch("cap");
        for index in 0..(MAX_EXCHANGES + 5) {
            record(&path, "ask", &format!("question {index}"), &format!("answer {index}"), "m", true).unwrap();
        }
        let loaded = Conversation::load(&path).unwrap();
        assert_eq!(loaded.exchanges.len(), MAX_EXCHANGES);
        assert_eq!(loaded.exchanges.first().unwrap().prompt, "question 5");
        assert_eq!(
            loaded.exchanges.last().unwrap().prompt,
            format!("question {}", MAX_EXCHANGES + 4)
        );
    }

    #[test]
    fn recent_is_oldest_first_and_bounded() {
        let path = scratch("recent");
        for index in 0..4 {
            record(&path, "ask", &format!("question {index}"), &format!("answer {index}"), "m", true).unwrap();
        }
        let all = recent(&path, 10_000);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].0, "question 0");
        assert_eq!(all[3].1, "answer 3");
        let small = recent(&path, 30);
        assert!(!small.is_empty());
        assert!(
            small
                .iter()
                .map(|(q, a)| q.chars().count() + a.chars().count())
                .sum::<usize>()
                <= 33,
            "one clipped exchange plus two ellipses stays near the budget"
        );
        assert_eq!(small.last().unwrap().0, "question 3", "newest survives");
    }

    #[test]
    fn clear_removes_the_store_and_is_idempotent() {
        let path = scratch("clear");
        record(&path, "ask", "q", "a", "m", true).unwrap();
        clear(&path).unwrap();
        assert!(!path.exists());
        clear(&path).unwrap();
    }

    #[test]
    fn oversized_files_are_refused_before_parsing() {
        let path = scratch("oversized");
        std::fs::write(&path, vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();
        assert!(Conversation::load(&path).is_err());
    }
}
