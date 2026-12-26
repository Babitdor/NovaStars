//! Background agents ("send an agent to …"): the same agent loop, on its own thread, with no
//! conversation and nobody waiting. Risky steps still ask through the ordinary Allow prompt.
//! When one finishes, its report opens as a note card and the panel's Home lists it.
//!
//! Runs are saved to `<app data>/agents.json` with their progress after every stage. A run that
//! was working when Nova closed comes back as `interrupted`; resuming it replans from what was
//! finished, and the steps that were cut off are flagged so the planner checks them before
//! redoing anything (NOCA's unattended recovery).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::orchestrator::Progress;

const MAX_RUNNING: usize = 3;
const KEEP: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    pub id: String,
    pub title: String,
    pub task: String,
    pub state: &'static str,
    pub result: String,
    #[serde(skip)]
    role: String,
    #[serde(skip)]
    progress: Progress,
}

/// A run as it is kept on disk.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    id: String,
    title: String,
    task: String,
    state: String,
    result: String,
    role: String,
    progress: Progress,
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

fn file(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join("agents.json"))
}

/// Writes every run to disk, through a temporary file so a crash mid-write keeps the old copy.
/// Best-effort: a failed save must never fail the run itself.
fn persist(app: &AppHandle) {
    let Some(path) = file(app) else { return };
    let saved: Vec<Saved> = RUNS
        .lock()
        .unwrap()
        .iter()
        .map(|run| Saved {
            id: run.id.clone(),
            title: run.title.clone(),
            task: run.task.clone(),
            state: run.state.to_string(),
            result: run.result.clone(),
            role: run.role.clone(),
            progress: run.progress.clone(),
        })
        .collect();
    let Ok(bytes) = serde_json::to_vec_pretty(&saved) else { return };
    let tmp = path.with_extension("tmp");
    if path.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok()) && std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// A saved run back in memory. Anything that was working or paused when Nova closed has no
/// thread anymore: it is interrupted until the user resumes or stops it.
fn revive(saved: Saved) -> Run {
    let state = match saved.state.as_str() {
        "done" => "done",
        "failed" => "failed",
        "stopped" => "stopped",
        _ => "interrupted",
    };
    Run { id: saved.id, title: saved.title, task: saved.task, state, result: saved.result, role: saved.role, progress: saved.progress }
}

/// Loads saved runs at startup.
pub fn restore(app: &AppHandle) {
    let Some(saved) = file(app).and_then(|path| std::fs::read(path).ok()).and_then(|bytes| serde_json::from_slice::<Vec<Saved>>(&bytes).ok()) else {
        return;
    };
    let runs: Vec<Run> = saved.into_iter().map(revive).collect();
    let next = runs.iter().filter_map(|run| run.id.strip_prefix('a')?.parse::<u64>().ok()).max().unwrap_or(0) + 1;
    NEXT.store(next, Ordering::Relaxed);
    *RUNS.lock().unwrap() = runs;
    persist(app);
}

fn set_state(app: &AppHandle, id: &str, state: &'static str) -> Result<Run, String> {
    let run = {
        let mut runs = RUNS.lock().unwrap();
        let run = runs.iter_mut().find(|r| r.id == id).ok_or("That agent is gone.")?;
        run.state = state;
        run.clone()
    };
    persist(app);
    let _ = app.emit("nova-agent", &run);
    Ok(run)
}

fn working() -> usize {
    RUNS.lock().unwrap().iter().filter(|r| matches!(r.state, "running" | "paused")).count()
}

/// Pause, resume or stop one agent; a running loop honors it between rounds. An interrupted run
/// has no loop: resuming starts it again from its saved progress, stopping just ends it.
pub fn control(app: &AppHandle, id: &str, action: &str) -> Result<(), String> {
    let control = CONTROLS.lock().unwrap().as_ref().and_then(|map| map.get(id).cloned());
    let Some(control) = control else {
        let run = list().into_iter().find(|r| r.id == id).ok_or("That agent is gone.")?;
        if run.state != "interrupted" {
            return Err("That agent is not running.".into());
        }
        return match action {
            "resume" => {
                if working() >= MAX_RUNNING {
                    return Err(format!("{MAX_RUNNING} agents are already working. Wait for one to finish."));
                }
                set_state(app, id, "running")?;
                start(app, run.id, run.task, run.role, run.progress);
                Ok(())
            }
            "stop" => set_state(app, id, "stopped").map(|_| ()),
            _ => Err("Unknown agent action.".into()),
        };
    };
    let state = match action {
        "pause" => { control.pause.store(true, Ordering::Release); "paused" }
        "resume" => { control.pause.store(false, Ordering::Release); "running" }
        // Releasing the pause lets a paused loop see the stop; it reports through `finish`.
        "stop" => { control.stop.store(true, Ordering::Release); control.pause.store(false, Ordering::Release); return Ok(()) }
        _ => return Err("Unknown agent action.".into()),
    };
    set_state(app, id, state).map(|_| ())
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
    persist(app);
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
    if working() >= MAX_RUNNING {
        return Err(format!("{MAX_RUNNING} agents are already working. Wait for one to finish."));
    }
    let id = format!("a{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let run = Run {
        id: id.clone(),
        title: if title.trim().is_empty() { "Agent".into() } else { title.trim().chars().take(60).collect() },
        task: task.chars().take(4000).collect(),
        state: "running",
        result: String::new(),
        role: role.trim().to_string(),
        progress: Progress::default(),
    };
    {
        let mut runs = RUNS.lock().unwrap();
        runs.push(run.clone());
        let keep = runs.len().saturating_sub(KEEP);
        runs.drain(..keep);
    }
    persist(app);
    let _ = app.emit("nova-agent", &run);
    start(app, run.id, run.task, run.role, Progress::default());
    Ok(id)
}

/// Runs (or continues) one agent on its own thread.
fn start(app: &AppHandle, run_id: String, task: String, role: String, resume: Progress) {
    let control = Arc::new(crate::agent::Control::default());
    CONTROLS.lock().unwrap().get_or_insert_with(HashMap::new).insert(run_id.clone(), control.clone());
    let app = app.clone();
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
        let save = |progress: &Progress| {
            if let Some(run) = RUNS.lock().unwrap().iter_mut().find(|r| r.id == run_id) {
                run.progress = progress.clone();
            }
            persist(&app);
        };
        let result = crate::orchestrator::run(&settings, action, &framing, &task, resume, &app, &on_tool, &confirm, &save);
        match result {
            Ok(text) => finish(&app, &run_id, "done", text),
            Err(error) => finish(&app, &run_id, "failed", error),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_runs_come_back_and_unfinished_ones_are_interrupted() {
        let saved = |state: &str| Saved { id: "a7".into(), state: state.into(), ..Default::default() };
        for (was, now) in [("done", "done"), ("failed", "failed"), ("stopped", "stopped"), ("running", "interrupted"), ("paused", "interrupted"), ("junk", "interrupted")] {
            assert_eq!(revive(saved(was)).state, now, "{was}");
        }
        let progress = Progress { done: vec![("a".into(), "ok".into())], cut_off: vec!["b".into()] };
        let text = serde_json::to_string(&Saved { progress: progress.clone(), role: "r".into(), ..saved("running") }).unwrap();
        let back = revive(serde_json::from_str(&text).unwrap());
        assert_eq!((&back.progress, back.role.as_str()), (&progress, "r"));
        // What the panel sees never carries the saved progress.
        assert!(!serde_json::to_string(&back).unwrap().contains("cut_off"));
    }
}
