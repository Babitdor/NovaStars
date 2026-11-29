//! Background agents ("send an agent to …"): the same agent loop, on its own thread, with no
//! conversation and nobody waiting. Risky steps still ask through the ordinary Allow prompt.
//! When one finishes, its report opens as a note card and the panel's Home lists it.

use std::sync::Mutex;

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
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

thread_local! {
    /// Set on an agent's own thread: an agent may not send agents of its own.
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn inside() -> bool {
    INSIDE.with(std::cell::Cell::get)
}

pub fn list() -> Vec<Run> {
    RUNS.lock().unwrap().iter().rev().cloned().collect()
}

fn finish(app: &AppHandle, id: &str, state: &'static str, result: String) {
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
        if runs.iter().filter(|r| r.state == "running").count() >= MAX_RUNNING {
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
    let _ = app.emit("nova-agent", list().into_iter().find(|r| r.id == id));
    let app = app.clone();
    let (task, role, run_id) = (task.to_string(), role.trim().to_string(), id.clone());
    std::thread::spawn(move || {
        INSIDE.with(|inside| inside.set(true));
        let settings = crate::current_settings(&app);
        // Background work goes to the cloud when one is set up; otherwise it stays local.
        let action = if settings.cloud().api_key.trim().is_empty() && settings.cloud_model.trim().is_empty() {
            crate::companion::Action::Ask
        } else {
            crate::companion::Action::Reason
        };
        let role = if role.is_empty() { String::new() } else { format!(" Your role: {role}.") };
        let prompt = format!(
            "You are a background agent Nova sent.{role} Nobody is watching the screen: do the work with your tools, then report what you found or made as a short Markdown summary, naming any files you wrote.\n\nTask: {task}"
        );
        let on_tool = |_: &str, summary: &str| {
            let _ = app.emit("nova-agent-tool", serde_json::json!({ "id": run_id, "summary": summary }));
        };
        let confirm = |summary: &str, detail: &str| crate::confirm_with_user(&app, &format!("Agent: {summary}"), detail);
        let hooks = crate::agent::Hooks { app: Some(&app), on_tool: Some(&on_tool), confirm: Some(&confirm), background: true };
        let ground = String::new();
        let result = crate::companion::answer_with_mode(
            crate::companion::RequestMode::MainAgent,
            &settings,
            action,
            &prompt,
            "",
            &ground,
            None,
            &[],
            None,
            &hooks,
        );
        match result {
            Ok(reply) => finish(&app, &run_id, "done", reply.text),
            Err(error) => finish(&app, &run_id, "failed", error),
        }
    });
    Ok(id)
}
