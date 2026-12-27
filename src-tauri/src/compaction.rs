//! Context compaction: when a long agent run's messages outgrow the model's window, the older tool
//! rounds are replaced by one model-written handoff and the newest rounds stay verbatim. The
//! system prompt, conversation history and the user's request are never touched. If the summary
//! call fails, the tail of a plain transcript stands in, so compaction itself cannot fail a run.

use serde_json::{json, Value};

/// Serialized size that triggers compaction (about 15k tokens; local models cap near 32k).
pub const COMPACT_CHARS: usize = 60_000;
const KEEP_ROUNDS: usize = 2;
const TRANSCRIPT_CHARS: usize = 24_000;
const FALLBACK_CHARS: usize = 4_000;

pub const SYSTEM: &str = "You hand over work in progress to yourself. From this transcript of tool calls and \
results, write a short handoff: what was asked of the tools, what was found (keep exact names, paths, numbers and \
URLs), what is done, and what remains. No preamble.";

fn is_round(message: &Value) -> bool {
    message["role"] == "assistant" && message.get("tool_calls").is_some_and(|calls| !calls.is_null())
}

/// A screenshot rides on this message (OpenAI content parts or Ollama's `images`).
pub fn has_image(message: &Value) -> bool {
    message.get("images").is_some()
        || message["content"].as_array().is_some_and(|parts| parts.iter().any(|part| part["type"] == "image_url"))
}

fn tail(text: &str, chars: usize) -> String {
    let skip = text.chars().count().saturating_sub(chars);
    text.chars().skip(skip).collect()
}

fn render(middle: &[Value]) -> String {
    let mut lines = Vec::new();
    for message in middle {
        match message["role"].as_str().unwrap_or_default() {
            "assistant" => {
                if let Some(text) = message["content"].as_str().filter(|text| !text.trim().is_empty()) {
                    lines.push(format!("Nova: {text}"));
                }
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    let args = match &call["function"]["arguments"] {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    let args: String = args.chars().take(200).collect();
                    lines.push(format!("called {}({args})", call["function"]["name"].as_str().unwrap_or("?")));
                }
            }
            "tool" => {
                let result: String = message["content"].as_str().unwrap_or_default().chars().take(600).collect();
                lines.push(format!("result: {result}"));
            }
            _ => {}
        }
    }
    lines.join("\n")
}

/// Compacts `messages` in place when they are too big and old enough rounds exist. Returns how
/// many messages were replaced and the index of the handoff message.
pub fn compact(messages: &mut Value, summarize: &dyn Fn(&str) -> Result<String, String>) -> Option<(usize, usize)> {
    let list = messages.as_array_mut()?;
    if serde_json::to_string(&*list).ok()?.len() <= COMPACT_CHARS {
        return None;
    }
    let rounds: Vec<usize> = (0..list.len()).filter(|&i| is_round(&list[i])).collect();
    if rounds.len() <= KEEP_ROUNDS {
        return None;
    }
    let (first, start) = (rounds[0], rounds[rounds.len() - KEEP_ROUNDS]);
    let transcript = tail(&render(&list[first..start]), TRANSCRIPT_CHARS);
    let handoff = match summarize(&transcript) {
        Ok(text) if !text.trim().is_empty() => text,
        _ => tail(&transcript, FALLBACK_CHARS),
    };
    let note = json!({ "role": "user", "content": format!(
        "Handoff from your earlier work on this request (the details were dropped to save space):\n{handoff}\n\nContinue from here."
    ) });
    list.splice(first..start, [note]);
    Some((start - first, first))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(n: usize, size: usize) -> Vec<Value> {
        vec![
            json!({ "role": "assistant", "content": "", "tool_calls": [{ "function": { "name": "read_file", "arguments": { "path": format!("f{n}") } } }] }),
            json!({ "role": "tool", "content": "x".repeat(size) }),
        ]
    }

    #[test]
    fn old_rounds_become_one_handoff_and_the_request_and_newest_rounds_stay() {
        let mut list = vec![json!({ "role": "system", "content": "sys" }), json!({ "role": "user", "content": "the request" })];
        for n in 0..4 {
            list.extend(round(n, 20_000));
        }
        let mut messages = Value::Array(list);
        let (dropped, at) = compact(&mut messages, &|t| { assert!(t.contains("f0") && t.contains("f1")); Ok("found things".into()) }).unwrap();
        let list = messages.as_array().unwrap();
        assert_eq!((dropped, at), (4, 2));
        assert_eq!(list.len(), 2 + 1 + 4, "system, request, handoff, last two rounds");
        assert_eq!(list[1]["content"], "the request");
        assert!(list[2]["content"].as_str().unwrap().contains("found things"));
        assert!(list[3]["tool_calls"][0]["function"]["arguments"]["path"] == "f2");
        assert!(compact(&mut messages, &|_| unreachable!()).is_none(), "now small enough");
    }

    #[test]
    fn small_or_young_conversations_are_left_alone_and_a_failed_summary_still_compacts() {
        let mut small = Value::Array([round(0, 10), round(1, 10), round(2, 10)].concat());
        assert!(compact(&mut small, &|_| unreachable!()).is_none());
        let mut young = Value::Array([round(0, 70_000), round(1, 10)].concat());
        assert!(compact(&mut young, &|_| unreachable!()).is_none(), "only the rounds worth keeping exist");
        let mut big = Value::Array([round(0, 30_000), round(1, 30_000), round(2, 30_000)].concat());
        assert_eq!(compact(&mut big, &|_| Err("down".into())).unwrap().0, 2);
        assert!(big[0]["content"].as_str().unwrap().contains("result: xxx"));
    }
}
