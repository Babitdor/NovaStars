//! The agent loop: model turns, tool calls, safety verdicts, and the user's Allow/Don't-allow
//! voice, bounded so a confused model cannot spin forever.
//!
//! Turn text streams through the same delta callback as a plain reply; tool activity is reported
//! through hooks so the UI can show "reading notes…" while the model works. A turn with no tool
//! calls is the answer; anything else is fed back as `role:"tool"` messages and the loop turns.

use serde_json::json;

use crate::brain::Brain;
use crate::llm::{self, Settings};
use crate::tools;

/// A confused model must not spin on the same failing call forever; the reference stops at 24,
/// but ten rounds of notes work is more than a concise companion needs.
pub const MAX_TURNS: usize = 10;

/// What the loop needs from the outside world: a progress line per tool call, the user's answer
/// to a confirmation, and the app handle the screen tools need. `None` hooks fail closed — a
/// context with no UI never confirms, and screen tools decline without a running app.
pub struct Hooks<'a> {
    pub app: Option<&'a tauri::AppHandle>,
    pub on_tool: Option<ToolObserver<'a>>,
    pub confirm: Option<Confirmer<'a>>,
}

/// One line per tool call: the tool's name and a short summary of what it touched.
pub type ToolObserver<'a> = &'a dyn Fn(&str, &str);

/// The user's voice on an Ask verdict: true allows the step, false is a polite no.
pub type Confirmer<'a> = &'a dyn Fn(&str, &str) -> bool;

impl Hooks<'_> {
    pub fn none() -> Self {
        Self { app: None, on_tool: None, confirm: None }
    }
}

/// Runs the notes-grounded agent loop to completion and returns the final text.
pub fn run(
    settings: &Settings,
    system: &str,
    user: &str,
    brain: &Brain,
    hooks: &Hooks,
    delta: &dyn Fn(&str),
) -> Result<String, String> {
    let allow_actions = settings.allow_actions;
    let skip_allow = allow_actions && settings.skip_allow;
    let specs = tools::specs(brain, allow_actions);
    let on_tool = hooks.on_tool.unwrap_or(&|_, _| {});
    let confirm = hooks.confirm.unwrap_or(&|_, _| false);

    // The tool list goes over the wire in the provider's own shape; the fields beyond
    // name/description/parameters are identical for both families.
    let tools = json!(specs
        .iter()
        .map(|spec| json!({
            "type": "function",
            "function": {
                "name": spec.name,
                "description": spec.description,
                "parameters": spec.parameters,
            }
        }))
        .collect::<Vec<_>>());

    let cloud = settings.provider == crate::llm::Provider::Openai;
    let mut messages = json!([
        { "role": "system", "content": system },
        { "role": "user", "content": user },
    ]);

    for round in 0..MAX_TURNS {
        if round > 0 {
            delta("\n\n");
        }
        let request = llm::request_with(settings, messages.clone(), Some(tools.clone()));
        let turn = llm::stream_turn(request, delta)?;
        if turn.calls.is_empty() {
            if turn.text.trim().is_empty() {
                return Err("The model returned an empty answer. Try again.".into());
            }
            return Ok(turn.text);
        }

        // The assistant turn that asked for tools, in the provider's own history shape: OpenAI
        // wants argument strings plus ids, Ollama wants argument objects.
        let assistant_calls: Vec<serde_json::Value> = turn
            .calls
            .iter()
            .map(|call| {
                if cloud {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.arguments.to_string(),
                        }
                    })
                } else {
                    json!({ "function": { "name": call.name, "arguments": call.arguments } })
                }
            })
            .collect();
        let mut assistant = json!({ "role": "assistant", "content": turn.text, "tool_calls": assistant_calls });
        if cloud && turn.text.is_empty() {
            assistant["content"] = serde_json::Value::Null;
        }
        messages.as_array_mut().expect("messages start as an array").push(assistant);

        for call in &turn.calls {
            let summary = summarize(&call.name, &call.arguments);
            on_tool(&call.name, &summary);
            let outcome = tools::execute(
                hooks.app,
                brain,
                &call.name,
                &call.arguments,
                allow_actions,
                skip_allow,
                &|ask_summary: &str, detail: &str| confirm(ask_summary, detail),
            );
            // A screenshot rides on the tool result for cloud models, which accept image parts;
            // a local model is told plainly that it cannot see it, so it aims with `find` text.
            let result = match (&outcome.image, cloud) {
                (Some(image), true) => json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": [
                        { "type": "text", "text": outcome.content },
                        { "type": "image_url", "image_url": {
                            "url": format!("data:{};base64,{}", image.mime, image.data) } }
                    ]
                }),
                (Some(_), false) => {
                    let mut content = outcome.content.clone();
                    content.push_str(" (This model cannot see the captured image. Place marks with \
\"find\" text that is visible on screen, or ask the user to attach a screenshot.)");
                    json!({ "role": "tool", "content": content, "name": call.name })
                }
                (_, _) => {
                    let mut result = json!({ "role": "tool", "content": outcome.content });
                    if cloud {
                        result["tool_call_id"] = json!(call.id);
                    } else {
                        result["name"] = json!(call.name);
                    }
                    result
                }
            };
            messages
                .as_array_mut()
                .expect("messages start as an array")
                .push(result);
        }
    }
    Err(format!(
        "Nova stopped after {MAX_TURNS} tool rounds without a final answer. Ask a narrower question."
    ))
}

/// One short line per tool call for the UI: what it touched, not the whole payload.
fn summarize(name: &str, arguments: &serde_json::Value) -> String {
    let path = arguments
        .get("path")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    match name {
        "read_file" => format!("reading {path}"),
        "list_files" => format!("listing {path}"),
        "search_files" => format!(
            "searching for “{}”",
            arguments.get("query").and_then(|v| v.as_str()).unwrap_or_default()
        ),
        "write_file" => format!("writing {path}"),
        "run_command" => arguments
            .get("command")
            .and_then(|value| value.as_str())
            .map(|command| {
                let head: Vec<&str> = command.split_whitespace().take(4).collect();
                format!("running {}", head.join(" "))
            })
            .unwrap_or_else(|| "running a command".into()),
        other => format!("calling {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    fn brain(name: &str) -> Brain {
        // Unique per test: these run in parallel, and one test's reset must never delete
        // another's tree out from under it.
        let root = std::env::home_dir()
            .unwrap()
            .join(".nova-test")
            .join(format!("agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("_context")).unwrap();
        std::fs::write(
            root.join("_context").join("index.md"),
            "# Index\n\n- kettle: descale with vinegar, see steps\n",
        )
        .unwrap();
        Brain {
            raw: None,
            context: Some(root.join("_context")),
            research: None,
            projects: None,
            root,
        }
    }

    fn settings(base: &str, provider: crate::llm::Provider) -> Settings {
        Settings {
            provider,
            base_url: base.into(),
            local_base_url: base.into(),
            ..Settings::default()
        }
    }

    /// Serves one OpenAI-shaped exchange: the first response asks for `read_file`, the second
    /// answers. Asserts the request carried the tools array and the tool result message.
    #[test]
    fn the_loop_runs_tools_and_stops_on_a_plain_answer() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for expected_tool_result in [false, true] {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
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
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert!(body["tools"].is_array(), "the request carries the tool list");
                if expected_tool_result {
                    assert_eq!(body["messages"].as_array().unwrap().len(), 4, "system, user, assistant, tool");
                    assert_eq!(body["messages"][3]["role"], "tool");
                }
                let reply = if expected_tool_result {
                    r#"data: {"choices":[{"delta":{"content":"Descale with vinegar."},"finish_reason":"stop"}]}

data: [DONE]

"#
                } else {
                    r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{\"path\": \"_context/index.md\"}"}}]}}]}

data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}

data: [DONE]

"#
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        let brain = brain("tools-and-stop");
        let seen = std::cell::RefCell::new(Vec::new());
        let text = run(
            &settings(&address, crate::llm::Provider::Openai),
            "system",
            "how do I descale?",
            &brain,
            &Hooks {
                app: None,
                on_tool: Some(&|name, summary| seen.borrow_mut().push((name.to_string(), summary.to_string()))),
                confirm: None,
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(text, "Descale with vinegar.");
        assert_eq!(*seen.borrow(), [("read_file".to_string(), "reading _context/index.md".to_string())]);
        server.join().unwrap();
    }

    #[test]
    fn the_loop_is_bounded_when_the_model_never_stops_calling_tools() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for _ in 0..MAX_TURNS {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                // Read the whole request before answering: responding to a half-sent request
                // makes the client reset the connection instead of reusing the pattern.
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
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let reply = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_x","function":{"name":"read_file","arguments":"{\"path\": \"index.md\"}"}}]},"finish_reason":"tool_calls"}]}

data: [DONE]

"#;
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        let error = run(
            &settings(&address, crate::llm::Provider::Openai),
            "system",
            "loop",
            &brain("bounded"),
            &Hooks::none(),
            &|_| {},
        )
        .unwrap_err();
        assert!(error.contains("10 tool rounds"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn summaries_name_what_the_tool_touches() {
        assert_eq!(summarize("read_file", &json!({"path": "notes.md"})), "reading notes.md");
        assert_eq!(summarize("search_files", &json!({"query": "kettle"})), "searching for \u{201c}kettle\u{201d}");
        assert_eq!(summarize("run_command", &json!({"command": "git status --short"})), "running git status --short");
    }
}
