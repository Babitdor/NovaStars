//! Audit trace: one JSON line per agent event (start, each tool call, end) in
//! `<app data>/audit/<timestamp>.jsonl`, so a run can be inspected after the fact. Unlike receipts
//! (a bounded, user-facing timeline with undo) this records every call, with timing, and never
//! stores screenshots. Writing is best-effort: a trace failure must never fail the run.
//! Every event passes through `scrub` first, so keys, tokens and passwords never reach the file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

const KEEP: usize = 50;

pub struct Trace(Option<PathBuf>);

impl Trace {
    /// No app (tests, headless callers) means no trace.
    pub fn start(app: Option<&AppHandle>, request: &str) -> Self {
        match app.and_then(|app| app.path().app_data_dir().ok()) {
            Some(data) => Self::in_dir(&data.join("audit"), request),
            None => Self(None),
        }
    }

    pub fn in_dir(dir: &Path, request: &str) -> Self {
        if std::fs::create_dir_all(dir).is_err() {
            return Self(None);
        }
        prune(dir);
        let name = format!("{}.jsonl", chrono::Local::now().format("%Y%m%dT%H%M%S%3f"));
        let trace = Self(Some(dir.join(name)));
        trace.event("start", json!({ "request": request.chars().take(400).collect::<String>() }));
        trace
    }

    pub fn event(&self, kind: &str, data: Value) {
        let Some(path) = &self.0 else { return };
        let mut line = json!({ "at": chrono::Local::now().to_rfc3339(), "kind": kind });
        if let (Some(line), Some(data)) = (line.as_object_mut(), data.as_object()) {
            line.extend(data.clone());
        }
        scrub(&mut line);
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{line}");
        }
    }
}

const REDACTED: &str = "[redacted]";

/// Field names whose values are secrets wherever they appear.
static SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(api[_-]?key|access[_-]?token|refresh[_-]?token|id[_-]?token|token|secret|client[_-]?secret|password|passwd|authorization|cookie)$").unwrap()
});

/// Secrets inside free text: `Bearer ...`, `key=value` pairs, and well-known token shapes.
static SECRET_TEXT: LazyLock<[(Regex, &'static str); 3]> = LazyLock::new(|| {
    [
        (Regex::new(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}").unwrap(), "$1 [redacted]"),
        (
            Regex::new(r#"(?i)\b(api[_-]?key|access[_-]?token|refresh[_-]?token|token|secret|client[_-]?secret|password|passwd)(\\?["']?\s*[:=]\s*\\?["']?)[^\s"'\\,;&}]+"#).unwrap(),
            "$1$2[redacted]",
        ),
        (
            Regex::new(r"\b(sk-[A-Za-z0-9_-]{16,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[abprs]-[A-Za-z0-9-]{10,}|AIza[A-Za-z0-9_-]{30,}|AKIA[0-9A-Z]{16}|hf_[A-Za-z0-9]{30,})").unwrap(),
            "[redacted]",
        ),
    ]
});

fn redact(text: &str) -> String {
    SECRET_TEXT.iter().fold(text.to_string(), |text, (pattern, with)| pattern.replace_all(&text, *with).into_owned())
}

/// Replaces secrets throughout an event: values under secret-named fields, and secrets in text.
// ponytail: pattern list, not a guarantee; add a shape here when a new provider's keys show up.
fn scrub(value: &mut Value) {
    match value {
        Value::String(text) => *text = redact(text),
        Value::Array(items) => items.iter_mut().for_each(scrub),
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                if SECRET_KEY.is_match(key) && !field.is_null() {
                    *field = json!(REDACTED);
                } else {
                    scrub(field);
                }
            }
        }
        _ => {}
    }
}

/// Keeps the newest `KEEP - 1` traces so the new one makes `KEEP`.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    files.sort();
    let excess = files.len().saturating_sub(KEEP - 1);
    for old in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_append_as_json_lines_and_old_traces_are_pruned() {
        let dir = std::env::temp_dir().join(format!("nova-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in 0..KEEP + 5 {
            std::fs::write(dir.join(format!("{n:04}.jsonl")), "").unwrap();
        }
        let trace = Trace::in_dir(&dir, "find my notes");
        trace.event("tool", json!({ "tool": "read_file", "ms": 3 }));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), KEEP);
        let text = std::fs::read_to_string(trace.0.as_ref().unwrap()).unwrap();
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["kind"], "start");
        assert_eq!(lines[0]["request"], "find my notes");
        assert_eq!(lines[1]["tool"], "read_file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_are_scrubbed_from_every_event() {
        let mut event = json!({
            "tool": "mcp",
            "api_key": "abc123",
            "nested": [{ "Authorization": "Bearer x" }],
            "summary": "curl -H \"Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload\" --data password=hunter22 ok",
            "result": "{\"token\":\"t0ps3cret\",\"name\":\"kept\"} key sk-ant-REDACTMEREDACTMEREDACTME and ghp_abcdefghijklmnopqrstuvwxyz0123",
            "ms": 3,
        });
        scrub(&mut event);
        let text = event.to_string();
        for leaked in ["abc123", "Bearer x", "eyJhbGci", "hunter22", "t0ps3cret", "REDACTME", "ghp_abc"] {
            assert!(!text.contains(leaked), "{leaked} leaked: {text}");
        }
        assert_eq!(event["tool"], "mcp");
        assert_eq!(event["ms"], 3);
        assert!(text.contains("kept") && text.contains("curl"), "{text}");
    }
}
