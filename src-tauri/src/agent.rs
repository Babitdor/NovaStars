//! The agent loop: model turns, tool calls, safety verdicts, and the user's Allow/Don't-allow
//! voice, bounded so a confused model cannot spin forever.
//!
//! Turn text streams through the same delta callback as a plain reply; tool activity is reported
//! through hooks so the UI can show "reading notes…" while the model works. A turn with no tool
//! calls is the answer; anything else is fed back as `role:"tool"` messages and the loop turns.
//! This is Nova's Rust agent framework: the provider adapters stay thin, while tools, budgets,
//! confirmations, streaming, and message shaping live here.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::audit::Trace;
use crate::brain::Brain;
use crate::companion::Image;
use crate::llm::{self, Provider, Settings};
use crate::tools;

/// A confused model must not spin on the same failing call forever; the reference stops at 24,
/// but ten rounds of notes work is more than a concise companion needs.
/// Computer use takes a round per batch of steps, so the bound leaves room for a real task.
pub const MAX_TURNS: usize = 20;

/// One round can ask for a pile of calls. Eight covers a search, a few page reads, and notes
/// without letting a malformed turn fan out into dozens of network requests.
pub const MAX_CALLS_PER_TURN: usize = 8;

/// Outbound web work is budgeted per answer. Exhaustion is an ordinary tool result, so the model
/// can answer from what it already has instead of the whole request failing.
pub const MAX_SEARCHES: usize = 4;
pub const MAX_FETCHES: usize = 4;

/// Whole-run limits beside the round limit: wall-clock time (paused time excluded) and total tool
/// calls. Time ends the run; calls are an ordinary tool result so the model can still answer.
pub const MAX_SECONDS: u64 = 15 * 60;
pub const MAX_TOOL_CALLS: usize = 60;

/// Pause/stop switches for one run, bound to the thread that runs it (a background agent). The
/// loop checks them between rounds, so a stop lands after the call in flight, never mid-click.
#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub pause: AtomicBool,
}

thread_local! {
    static CONTROL: RefCell<Option<Arc<Control>>> = const { RefCell::new(None) };
}

pub fn bind(control: Arc<Control>) {
    CONTROL.with(|slot| *slot.borrow_mut() = Some(control));
}

pub fn current_control() -> Option<Arc<Control>> {
    CONTROL.with(|slot| slot.borrow().clone())
}

/// Tools that act on the one shared screen, mouse, keyboard, browser window or shell. A step
/// running beside others on this thread must not touch them.
const SERIAL_ONLY: &[&str] = &["computer", "type_into_field", "browser", "terminal", "draw"];

thread_local! {
    static RESTRICTED: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as one of several parallel steps: the serial-only tools are withheld.
pub fn restrict() {
    RESTRICTED.with(|flag| flag.set(true));
}

/// Runs between rounds: waits out a pause, then fails the run on stop or on the time limit.
fn gate(control: Option<&Control>, started: &mut Instant, interrupted: bool) -> Result<(), String> {
    if let Some(control) = control {
        let paused_at = Instant::now();
        while control.pause.load(Ordering::Acquire) && !control.stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(200));
        }
        *started += paused_at.elapsed();
        if control.stop.load(Ordering::Acquire) {
            return Err("Stopped by you.".into());
        }
    }
    if interrupted {
        return Err("Stopped by Esc.".into());
    }
    if started.elapsed() > Duration::from_secs(MAX_SECONDS) {
        return Err(format!("Nova stopped after {} minutes. Ask for a smaller piece.", MAX_SECONDS / 60));
    }
    Ok(())
}

/// What the loop needs from the outside world: a progress line per tool call, the user's answer
/// to a confirmation, and the app handle the screen tools need. `None` hooks fail closed — a
/// context with no UI never confirms, and screen tools decline without a running app.
pub struct Hooks<'a> {
    pub app: Option<&'a tauri::AppHandle>,
    pub on_tool: Option<ToolObserver<'a>>,
    pub confirm: Option<Confirmer<'a>>,
    /// A background agent: no morning briefing, and it may not send agents of its own.
    pub background: bool,
}

/// One line per tool call: the tool's name and a short summary of what it touched.
pub type ToolObserver<'a> = &'a dyn Fn(&str, &str);

/// The user's voice on an Ask verdict: true allows the step, false is a polite no.
pub type Confirmer<'a> = &'a dyn Fn(&str, &str) -> bool;

impl Hooks<'_> {
    pub fn none() -> Self {
        Self { app: None, on_tool: None, confirm: None, background: false }
    }
}

/// The first user turn, plus the bounded conversation history that precedes it. Keeping this a
/// struct means images, memory, and tools all travel the same path without an argument list that
/// grows every time the companion learns something new.
pub struct TurnRequest<'a> {
    pub system: &'a str,
    pub user: &'a str,
    pub history: &'a [(String, String)],
    pub image: Option<&'a Image>,
}

/// Runs the agent loop to completion and returns the final text, leaving an audit trace.
pub fn run(
    settings: &Settings,
    input: TurnRequest<'_>,
    brain: Option<&Brain>,
    hooks: &Hooks,
    delta: &dyn Fn(&str),
) -> Result<String, String> {
    let trace = Trace::start(hooks.app, input.user);
    let result = run_traced(settings, input, brain, hooks, delta, &trace);
    match &result {
        Ok(text) => trace.event("end", json!({ "ok": true, "chars": text.chars().count() })),
        Err(error) => trace.event("end", json!({ "ok": false, "error": error })),
    }
    result
}

fn run_traced(
    settings: &Settings,
    input: TurnRequest<'_>,
    brain: Option<&Brain>,
    hooks: &Hooks,
    delta: &dyn Fn(&str),
    trace: &Trace,
) -> Result<String, String> {
    let allow_actions = settings.allow_actions;
    let skip_allow = allow_actions && settings.skip_allow;
    // Each request asks for the mouse and keyboard afresh, and an old Esc doesn't stop it.
    #[cfg(windows)]
    crate::computer::begin_run();
    // Lite mode trims tools for small local models only; the cloud always gets the full set.
    let lite = settings.lite_mode && settings.provider == Provider::Ollama;
    let restricted = RESTRICTED.with(Cell::get);
    let specs: Vec<_> = tools::specs(brain, allow_actions, lite)
        .into_iter()
        .filter(|spec| !(restricted && SERIAL_ONLY.contains(&spec.name)))
        .collect();
    let on_tool = hooks.on_tool.unwrap_or(&|_, _| {});
    let confirm = hooks.confirm.unwrap_or(&|_, _| false);

    // The tool list goes over the wire in the provider's own shape; the fields beyond
    // name/description/parameters are identical for both families.
    let mut tools = specs
        .iter()
        .map(|spec| json!({
            "type": "function",
            "function": {
                "name": spec.name,
                "description": spec.description,
                "parameters": spec.parameters,
            }
        }))
        .collect::<Vec<_>>();
    // Connected MCP servers add their own tools; lite mode keeps the list short.
    if !lite {
        tools.extend(crate::mcp::specs(&settings.connections));
    }
    let tools = json!(tools);

    let cloud = settings.provider == Provider::Openai;
    let mut messages = build_messages(settings, &input);
    let mut web_budget = WebBudget::default();
    // Screenshots go to the model as a user message after the tool replies (tool messages may only
    // carry text). If the model turns images away, they are dropped and it works from the
    // on-screen text the screenshot tool also returns.
    let mut vision = true;
    let mut image_messages: Vec<usize> = Vec::new();
    let control = CONTROL.with(|slot| slot.borrow().clone());
    let mut started = Instant::now();
    let mut total_calls = 0usize;

    for round in 0..MAX_TURNS {
        // Esc stops the foreground loop; a background agent is stopped from its own button.
        #[cfg(windows)]
        let interrupted = !hooks.background && crate::computer::interrupted();
        #[cfg(not(windows))]
        let interrupted = false;
        gate(control.as_deref(), &mut started, interrupted)?;
        trace.event("round", json!({ "round": round }));
        let handoff = |transcript: &str| {
            llm::extract_content(&llm::send(llm::build_request(settings, crate::compaction::SYSTEM, transcript))?)
        };
        if let Some((dropped, at)) = crate::compaction::compact(&mut messages, &handoff) {
            // Only screenshots after the handoff are still ours to strip if the model refuses images.
            image_messages = (at + 1..messages.as_array().map_or(0, Vec::len))
                .filter(|&i| crate::compaction::has_image(&messages[i]))
                .collect();
            trace.event("compact", json!({ "dropped": dropped }));
        }
        if round > 0 {
            delta("\n\n");
        }
        let turn = if round == 0 {
            first_turn(settings, &mut messages, &tools, &input, delta)?
        } else {
            let attempt = llm::stream_turn(llm::request_with(settings, messages.clone(), Some(tools.clone())), delta);
            match attempt {
                Err(error) if !image_messages.is_empty() && image_unsupported(&error) => {
                    vision = false;
                    strip_images(&mut messages, &mut image_messages);
                    llm::stream_turn(llm::request_with(settings, messages.clone(), Some(tools.clone())), delta)?
                }
                other => other?,
            }
        };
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
        messages
            .as_array_mut()
            .expect("messages start as an array")
            .push(assistant);

        let mut pending_images: Vec<crate::companion::Image> = Vec::new();
        for (position, call) in turn.calls.iter().enumerate() {
            let summary = summarize(&call.name, &call.arguments);
            on_tool(&call.name, &summary);
            let call_started = Instant::now();
            total_calls += 1;
            let outcome = if total_calls > MAX_TOOL_CALLS {
                tools::Outcome {
                    image: None,
                    content: format!(
                        "Tool budget reached for this run ({MAX_TOOL_CALLS} calls). Answer from what you already have, or tell the user what is left."
                    ),
                }
            } else if restricted && SERIAL_ONLY.contains(&call.name.as_str()) {
                tools::Outcome {
                    image: None,
                    content: format!("{} can't be used while steps run in parallel. Say what you would need and finish what you can without it.", call.name),
                }
            } else if position >= MAX_CALLS_PER_TURN {
                tools::Outcome {
                    image: None,
                    content: format!(
                        "Nova can run at most {MAX_CALLS_PER_TURN} tool calls in one turn; this one was skipped."
                    ),
                }
            } else if !web_budget.take(&call.name) {
                tools::Outcome {
                    image: None,
                    content: format!(
                        "Web tool budget reached for this answer ({MAX_SEARCHES} searches and {MAX_FETCHES} page reads). Answer from what you already have, or tell the user what is missing."
                    ),
                }
            } else if call.name.starts_with("mcp_") {
                tools::mcp_tool(&settings.connections, &call.name, &call.arguments, allow_actions, skip_allow,
                    &|ask_summary: &str, detail: &str| confirm(ask_summary, detail))
            } else {
                tools::execute(
                    hooks.app,
                    brain,
                    &call.name,
                    &call.arguments,
                    allow_actions,
                    skip_allow,
                    &|ask_summary: &str, detail: &str| confirm(ask_summary, detail),
                )
            };
            trace.event("tool", json!({
                "tool": call.name,
                "summary": summary,
                "ms": call_started.elapsed().as_millis() as u64,
                "image": outcome.image.is_some(),
                "result": outcome.content.chars().take(400).collect::<String>(),
            }));
            #[cfg(windows)]
            crate::receipts::record(hooks.app, &call.name, &summary, &outcome.content,
                outcome.image.as_ref().map(|image| image.data.as_str()), hooks.background);
            let mut content = outcome.content.clone();
            if outcome.image.is_some() && !vision {
                content.push_str("\n(This model can't see images: work from the on-screen text above.)");
            }
            let mut result = json!({ "role": "tool", "content": content });
            if cloud {
                result["tool_call_id"] = json!(call.id);
            } else {
                result["name"] = json!(call.name);
            }
            messages.as_array_mut().expect("messages start as an array").push(result);
            if let (Some(image), true) = (&outcome.image, vision) {
                pending_images.push(image.clone());
            }
        }
        // After every tool reply of the turn (they must follow the assistant turn directly).
        if !pending_images.is_empty() {
            let note = "The screen right after that tool call. Read it before deciding what to do next.";
            let message = if cloud {
                let mut parts = vec![json!({ "type": "text", "text": note })];
                parts.extend(pending_images.iter().map(|image| json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{};base64,{}", image.mime, image.data) }
                })));
                json!({ "role": "user", "content": parts })
            } else {
                json!({ "role": "user", "content": note, "images": pending_images.iter().map(|image| image.data.clone()).collect::<Vec<_>>() })
            };
            let list = messages.as_array_mut().expect("messages start as an array");
            list.push(message);
            image_messages.push(list.len() - 1);
        }
    }
    Err(format!(
        "Nova stopped after {MAX_TURNS} tool rounds without a final answer. Ask a narrower question."
    ))
}

/// System prompt, recent conversation, then the current request. History is already bounded by
/// `conversation::recent`; this function only decides the wire shape.
fn build_messages(settings: &Settings, request: &TurnRequest<'_>) -> serde_json::Value {
    let mut messages = Vec::new();
    messages.push(json!({ "role": "system", "content": request.system }));
    for (user, assistant) in request.history {
        if user.trim().is_empty() || assistant.trim().is_empty() {
            continue;
        }
        messages.push(json!({ "role": "user", "content": user }));
        messages.push(json!({ "role": "assistant", "content": assistant }));
    }
    let mut current = json!({ "role": "user", "content": request.user });
    if let Some(image) = request.image {
        if settings.provider == Provider::Openai {
            current["content"] = json!([
                { "type": "text", "text": request.user },
                { "type": "image_url", "image_url": {
                    "url": format!("data:{};base64,{}", image.mime, image.data)
                } }
            ]);
        } else {
            current["images"] = json!([image.data]);
        }
    }
    messages.push(current);
    serde_json::Value::Array(messages)
}

/// The first turn is where capability failures surface. Retry without the image, then without
/// tools, instead of losing the answer because a local model is text-only. Each retry is one-way;
/// a run can never loop between the two modes.
fn first_turn(
    settings: &Settings,
    messages: &mut serde_json::Value,
    tools: &serde_json::Value,
    input: &TurnRequest<'_>,
    delta: &dyn Fn(&str),
) -> Result<llm::Turn, String> {
    let mut current = messages.clone();
    let mut include_image = input.image.is_some();
    let mut include_tools = true;
    loop {
        let request = llm::request_with(
            settings,
            current.clone(),
            include_tools.then(|| tools.clone()),
        );
        match llm::stream_turn(request, delta) {
            Ok(turn) => {
                *messages = current;
                return Ok(turn);
            }
            Err(error) if include_image && image_unsupported(&error) => {
                include_image = false;
                let system = format!(
                    "{}\n\nThe screen image could not be read by this model. Answer from the attached text.",
                    input.system
                );
                current = build_messages(
                    settings,
                    &TurnRequest {
                        system: &system,
                        user: input.user,
                        history: input.history,
                        image: None,
                    },
                );
            }
            Err(error) if include_tools && tools_unsupported(&error) => {
                include_tools = false;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Provider errors that mean "this model has no function calling", not "the request was wrong".
/// Removes the screenshot messages after a model refused images (newest first, so indices hold).
fn strip_images(messages: &mut serde_json::Value, image_messages: &mut Vec<usize>) {
    let list = messages.as_array_mut().expect("messages start as an array");
    for index in image_messages.drain(..).rev() {
        if index < list.len() {
            list.remove(index);
        }
    }
}

fn tools_unsupported(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("tool")
        && (error.contains("support")
            || error.contains("function calling")
            || error.contains("function_calling")
            || error.contains("not available"))
}

pub(crate) fn image_unsupported(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    (error.contains("image") || error.contains("vision") || error.contains("multimodal"))
        && (error.contains("support")
            || error.contains("invalid")
            || error.contains("not")
            || error.contains("unknown")
            || error.contains("expected"))
}

/// Per-answer web budget. Only the two network tools are limited; notes and screen reads are not.
#[derive(Default)]
struct WebBudget {
    searches: usize,
    fetches: usize,
}

impl WebBudget {
    fn take(&mut self, name: &str) -> bool {
        match name {
            "web_search" if self.searches < MAX_SEARCHES => {
                self.searches += 1;
                true
            }
            "web_fetch" if self.fetches < MAX_FETCHES => {
                self.fetches += 1;
                true
            }
            "web_search" | "web_fetch" => false,
            _ => true,
        }
    }
}

/// One short line per tool call for the UI: what it touched, not the whole payload.
fn summarize(name: &str, arguments: &serde_json::Value) -> String {
    let path = arguments
        .get("path")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    let query = arguments
        .get("query")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    match name {
        "read_file" => format!("reading {path}"),
        "list_files" => format!("listing {path}"),
        "search_files" => format!("searching for “{query}”"),
        "write_file" => format!("writing {path}"),
        "run_command" => arguments
            .get("command")
            .and_then(|value| value.as_str())
            .map(|command| {
                let head: Vec<&str> = command.split_whitespace().take(4).collect();
                format!("running {}", head.join(" "))
            })
            .unwrap_or_else(|| "running a command".into()),
        "web_search" => format!("searching the web for “{query}”"),
        "web_fetch" => format!(
            "reading {}",
            arguments
                .get("url")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
        ),
        "recall_memory" if query.trim().is_empty() => "recalling your memory".into(),
        "recall_memory" => format!("recalling “{query}”"),
        "remember" => format!(
            "remembering “{}”",
            arguments
                .get("title")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
        ),
        "update_memory" => format!(
            "updating memory {}",
            arguments
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
        ),
        "terminal" => arguments
            .get("command")
            .and_then(|value| value.as_str())
            .map(|command| format!("in the shell: {}", command.split_whitespace().take(4).collect::<Vec<_>>().join(" ")))
            .unwrap_or_else(|| "restarting the shell".into()),
        "browser" => format!(
            "browser {}",
            arguments.get("action").and_then(|value| value.as_str()).unwrap_or("action")
        ),
        "screenshot" => "looking at the screen".into(),
        "draw" => "marking the screen".into(),
        "act_in_app" => "acting in the app".into(),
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

    fn request<'a>(system: &'a str, user: &'a str) -> TurnRequest<'a> {
        TurnRequest {
            system,
            user,
            history: &[],
            image: None,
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
                assert_eq!(body["stream"], true);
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
            request("system", "how do I descale?"),
            Some(&brain),
            &Hooks {
                app: None,
                on_tool: Some(&|name, summary| seen.borrow_mut().push((name.to_string(), summary.to_string()))),
                confirm: None,
                background: false,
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
            request("system", "loop"),
            Some(&brain("bounded")),
            &Hooks::none(),
            &|_| {},
        )
        .unwrap_err();
        assert!(error.contains(&format!("{MAX_TURNS} tool rounds")), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn a_model_without_tool_support_still_answers_plainly() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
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
                if attempt == 0 {
                    assert!(body["tools"].is_array(), "the first attempt offers tools");
                    let reply = "this model does not support tools";
                    write!(
                        socket,
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                } else {
                    assert!(body.get("tools").is_none(), "the retry is tool-free");
                    let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"Plain answer.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                }
            }
        });
        let text = run(
            &settings(&address, crate::llm::Provider::Openai),
            request("system", "question"),
            None,
            &Hooks::none(),
            &|_| {},
        )
        .unwrap();
        assert_eq!(text, "Plain answer.");
        server.join().unwrap();
        assert!(tools_unsupported(
            "Model endpoint returned 400: this model does not support tools"
        ));
        assert!(!tools_unsupported("Model endpoint returned 500"));
    }

    #[test]
    fn a_model_without_vision_still_answers_from_the_text() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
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
                if attempt == 0 {
                    assert_eq!(
                        body["messages"][1]["content"][1]["type"], "image_url",
                        "the first attempt carries the crop"
                    );
                    let reply = "this model does not support images";
                    write!(
                        socket,
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                } else {
                    assert_eq!(
                        body["messages"][1]["content"], "question",
                        "the retry keeps the text and drops the pixels"
                    );
                    let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"Text answer.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                }
            }
        });
        let image = Image {
            mime: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        };
        let text = run(
            &settings(&address, crate::llm::Provider::Openai),
            TurnRequest {
                system: "system",
                user: "question",
                history: &[],
                image: Some(&image),
            },
            None,
            &Hooks::none(),
            &|_| {},
        )
        .unwrap();
        assert_eq!(text, "Text answer.");
        server.join().unwrap();
        assert!(image_unsupported("this model does not support images"));
        assert!(image_unsupported("vision is not supported"));
        assert!(!image_unsupported("model endpoint returned 500"));
        // A text-only model's wording: the screenshot gets dropped, not the whole answer.
        assert!(image_unsupported("400: unknown variant `image_url`, expected `text`"));
    }

    #[test]
    fn screenshots_are_removed_cleanly_when_a_model_refuses_images() {
        let mut messages = serde_json::json!([
            { "role": "system", "content": "s" },
            { "role": "tool", "content": "Captured the screen." },
            { "role": "user", "content": [{ "type": "image_url" }] },
            { "role": "tool", "content": "Clicked." },
            { "role": "user", "content": [{ "type": "image_url" }] },
        ]);
        let mut images = vec![2, 4];
        strip_images(&mut messages, &mut images);
        assert!(images.is_empty());
        let roles: Vec<&str> = messages.as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "tool", "tool"]);
    }

    #[test]
    fn history_is_oldest_first_and_the_image_rides_only_on_the_current_turn() {
        let settings = Settings::default();
        let history = [
            ("earlier question".to_string(), "earlier answer".to_string()),
            ("".to_string(), "ignored".to_string()),
        ];
        let image = Image {
            mime: "image/png".into(),
            data: "iVBORw0KGgo=".into(),
        };
        let messages = build_messages(
            &settings,
            &TurnRequest {
                system: "system",
                user: "now",
                history: &history,
                image: Some(&image),
            },
        );
        let messages = messages.as_array().unwrap();
        assert_eq!(messages.len(), 4, "system, one valid exchange, current user");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "earlier question");
        assert_eq!(messages[2]["role"], "assistant");
        assert_eq!(messages[3]["content"][0]["text"], "now");
        assert_eq!(messages[3]["content"][1]["type"], "image_url");

        let local = Settings::for_provider(crate::llm::Provider::Ollama);
        let messages = build_messages(
            &local,
            &TurnRequest {
                system: "system",
                user: "now",
                history: &[],
                image: Some(&image),
            },
        );
        assert_eq!(messages[1]["images"][0], image.data);
    }

    #[test]
    fn the_gate_stops_on_stop_esc_and_time_but_waits_out_a_pause() {
        let control = Arc::new(Control::default());
        let mut started = Instant::now();
        assert!(gate(Some(&control), &mut started, false).is_ok());
        assert_eq!(gate(Some(&control), &mut started, true).unwrap_err(), "Stopped by Esc.");
        let mut late = Instant::now() - Duration::from_secs(MAX_SECONDS + 1);
        assert!(gate(None, &mut late, false).unwrap_err().contains("minutes"));
        control.pause.store(true, Ordering::Release);
        let waiter = control.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            waiter.pause.store(false, Ordering::Release);
        });
        let before = Instant::now();
        assert!(gate(Some(&control), &mut started, false).is_ok());
        assert!(before.elapsed() >= Duration::from_millis(250));
        handle.join().unwrap();
        control.stop.store(true, Ordering::Release);
        assert_eq!(gate(Some(&control), &mut started, false).unwrap_err(), "Stopped by you.");
    }

    #[test]
    fn the_web_budget_covers_searches_and_fetches_separately() {
        let mut budget = WebBudget::default();
        for _ in 0..MAX_SEARCHES {
            assert!(budget.take("web_search"));
        }
        assert!(!budget.take("web_search"), "the fifth search is refused");
        for _ in 0..MAX_FETCHES {
            assert!(budget.take("web_fetch"));
        }
        assert!(!budget.take("web_fetch"), "the fifth fetch is refused");
        assert!(budget.take("read_file"), "notes are not web-budgeted");
    }

    #[test]
    fn summaries_name_what_the_tool_touches() {
        assert_eq!(summarize("read_file", &json!({"path": "notes.md"})), "reading notes.md");
        assert_eq!(summarize("search_files", &json!({"query": "kettle"})), "searching for \u{201c}kettle\u{201d}");
        assert_eq!(summarize("run_command", &json!({"command": "git status --short"})), "running git status --short");
        assert_eq!(
            summarize("web_search", &json!({"query": "Rust Tauri"})),
            "searching the web for \u{201c}Rust Tauri\u{201d}"
        );
        assert_eq!(
            summarize("web_fetch", &json!({"url": "https://example.com"})),
            "reading https://example.com"
        );
        assert_eq!(summarize("recall_memory", &json!({})), "recalling your memory");
        assert_eq!(
            summarize("remember", &json!({"title": "Send report"})),
            "remembering \u{201c}Send report\u{201d}"
        );
    }
}
