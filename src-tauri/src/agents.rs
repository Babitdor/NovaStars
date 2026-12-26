//! Background agents ("send an agent to …"): the same agent loop, on its own thread, with no
//! conversation and nobody waiting. Risky steps still ask through the ordinary Allow prompt.
//! When one finishes, its report opens as a note card and the panel's Home lists it.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

const MAX_RUNNING: usize = 3;
const KEEP: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    pub id: String,
    pub title: String,
    pub task: String,
    pub state: &'static str,
    pub result: String,
}

static RUNS: Mutex<Vec<Run>> = Mutex::new(Vec::new());
static CONTROLS: Mutex<Option<HashMap<String, Arc<crate::agent::Control>>>> = Mutex::new(None);
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

thread_local! {
    /// Set on an agent's own thread: an agent may not send agents of its own.
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// For worker threads of an agent's parallel steps: they are inside it too.
pub fn mark_inside() {
    INSIDE.with(|inside| inside.set(true));
}

pub fn inside() -> bool {
    INSIDE.with(std::cell::Cell::get)
}

pub fn list() -> Vec<Run> {
    RUNS.lock().unwrap().iter().rev().cloned().collect()
}

/// Pause, resume or stop one running agent; the loop honors it between rounds.
pub fn control(app: &AppHandle, id: &str, action: &str) -> Result<(), String> {
    let control = CONTROLS.lock().unwrap().as_ref().and_then(|map| map.get(id).cloned())
        .ok_or("That agent is not running.")?;
    let state = match action {
        "pause" => { control.pause.store(true, Ordering::Release); "paused" }
        "resume" => { control.pause.store(false, Ordering::Release); "running" }
        // Releasing the pause lets a paused loop see the stop; it reports through `finish`.
        "stop" => { control.stop.store(true, Ordering::Release); control.pause.store(false, Ordering::Release); return Ok(()) }
        _ => return Err("Unknown agent action.".into()),
    };
    let run = {
        let mut runs = RUNS.lock().unwrap();
        let run = runs.iter_mut().find(|r| r.id == id).ok_or("That agent is gone.")?;
        run.state = state;
        run.clone()
    };
    let _ = app.emit("nova-agent", &run);
    Ok(())
}

fn finish(app: &AppHandle, id: &str, state: &'static str, result: String) {
    if let Some(map) = CONTROLS.lock().unwrap().as_mut() {
        map.remove(id);
    }
    let run = {
        let mut runs = RUNS.lock().unwrap();
        let Some(run) = runs.iter_mut().find(|r| r.id == id) else { return };
        run.state = state;
        run.result = result;
        run.clone()
    };
    let _ = app.emit("nova-agent", &run);
    let body = if state == "done" { run.result.clone() } else { format!("**The agent stopped.** {}", run.result) };
    let _ = crate::cards::show(app, "note", &run.title, serde_json::json!({ "markdown": body }));
}

pub fn spawn(app: &AppHandle, title: &str, task: &str, role: &str) -> Result<String, String> {
    if inside() {
        return Err("A background agent can't send agents of its own.".into());
    }
    let task = task.trim();
    if task.is_empty() {
        return Err("Say what the agent should do; it sees none of this conversation.".into());
    }
    let id = format!("a{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    {
        let mut runs = RUNS.lock().unwrap();
        if runs.iter().filter(|r| matches!(r.state, "running" | "paused")).count() >= MAX_RUNNING {
            return Err(format!("{MAX_RUNNING} agents are already working. Wait for one to finish."));
        }
        runs.push(Run {
            id: id.clone(),
            title: if title.trim().is_empty() { "Agent".into() } else { title.trim().chars().take(60).collect() },
            task: task.chars().take(4000).collect(),
            state: "running",
            result: String::new(),
        });
        let keep = runs.len().saturating_sub(KEEP);
        runs.drain(..keep);
    }
    let control = Arc::new(crate::agent::Control::default());
    CONTROLS.lock().unwrap().get_or_insert_with(HashMap::new).insert(id.clone(), control.clone());
    let _ = app.emit("nova-agent", list().into_iter().find(|r| r.id == id));
    let app = app.clone();
    let (task, role, run_id) = (task.to_string(), role.trim().to_string(), id.clone());
    std::thread::spawn(move || {
        INSIDE.with(|inside| inside.set(true));
        crate::agent::bind(control);
        let settings = crate::current_settings(&app);
        // Background work goes to the cloud when one is set up; otherwise it stays local.
        let action = if settings.cloud().api_key.trim().is_empty() && settings.cloud_model.trim().is_empty() {
            crate::companion::Action::Ask
        } else {
            crate::companion::Action::Reason
        };
        let role = if role.is_empty() { String::new() } else { format!(" Your role: {role}.") };
        let framing = format!(
            "You are a background agent Nova sent.{role} Nobody is watching the screen: do the work with your tools, then report what you found or made as a short Markdown summary, naming any files you wrote."
        );
        let on_tool = |_: &str, summary: &str| {
            let _ = app.emit("nova-agent-tool", serde_json::json!({ "id": run_id, "summary": summary }));
        };
        let confirm = |summary: &str, detail: &str| crate::confirm_with_user(&app, &format!("Agent: {summary}"), detail);
        let result = crate::orchestrator::run(&settings, action, &framing, &task, &app, &on_tool, &confirm);
        match result {
            Ok(text) => finish(&app, &run_id, "done", text),
            Err(error) => finish(&app, &run_id, "failed", error),
        }
    });
    Ok(id)
}
