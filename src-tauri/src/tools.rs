//! The agent's hands: file reads, searches, listing, writes, and commands, all resolved against
//! the notes folder and filtered through the safety verdicts before anything happens.
//!
//! Tool results are text that goes back to the model, so a refusal is itself the result: the
//! model sees *why* something was blocked and can adjust instead of the whole answer failing.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::brain::Brain;
use crate::safety::{self, Level, Verdict};

/// What a read may return: keeps one tool call from eating the whole context window.
const MAX_READ: usize = 24 * 1024;
const MAX_LIST: usize = 200;
const MAX_MATCHES: usize = 40;
const MAX_SEARCH_DEPTH: usize = 6;
const MAX_COMMAND_OUTPUT: usize = 4 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// One capability the model can call. `parameters` is a JSON Schema object.
pub struct Spec {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: serde_json::Value,
}

/// Reads are always offered; writes and commands exist only when the user allowed actions, so an
/// actions-off agent literally cannot call them rather than being refused at run time.
pub fn specs(_brain: &Brain, allow_actions: bool) -> Vec<Spec> {
    let mut specs = vec![
        Spec {
            name: "read_file",
            description: "Read a text file from the notes folder. Paths resolve against the notes root.",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path, relative to the notes folder" }
                },
                "required": ["path"]
            }),
        },
        Spec {
            name: "list_files",
            description: "List a folder's files and subfolders from the notes folder.",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Folder path, relative to the notes folder (default: the notes root)" }
                }
            }),
        },
        Spec {
            name: "search_files",
            description: "Search note files for a phrase. Returns the matching lines with their files.",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text to look for, case-insensitive" },
                    "path": { "type": "string", "description": "Folder to search (default: the notes root)" }
                },
                "required": ["query"]
            }),
        },
    ];
    // Seeing the screen is a read: the screenshot and the drawing marks are always offered.
    // Acting on it — real clicks and typing — is an action like any other.
    specs.push(Spec {
        name: "screenshot",
        description: "Capture the display under the cursor so you can see it. Afterwards, positions for `draw` and `act_in_app` are 0-10000 inside that image.",
        parameters: serde_json::json!({ "type": "object", "properties": {} }),
    });
    specs.push(Spec {
        name: "draw",
        description: "Draw attention marks on the screen: point, ring, frame, underline, a numbered step, or a short label. Each mark sits at 0-10000 inside your last screenshot, or is placed by `find`: text visible on screen.",
        parameters: serde_json::json!({
            "type": "object",
            "properties": {
                "marks": {
                    "type": "array",
                    "maxItems": 12,
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": { "type": "string", "enum": ["point", "ring", "frame", "underline", "num", "label", "write"] },
                            "x": { "type": "integer", "description": "0-10000, left to right" },
                            "y": { "type": "integer", "description": "0-10000, top to bottom" },
                            "x2": { "type": "integer", "description": "underline: end x" },
                            "y2": { "type": "integer", "description": "underline: end y" },
                            "w": { "type": "integer", "description": "frame: width, 0-10000" },
                            "h": { "type": "integer", "description": "frame: height, 0-10000" },
                            "find": { "type": "string", "description": "place the mark on the first screen text containing this" },
                            "text": { "type": "string", "description": "label/write: up to 80 characters" },
                            "n": { "type": "integer", "description": "num: step number 1-9" }
                        },
                        "required": ["kind"]
                    }
                }
            },
            "required": ["marks"]
        }),
    });
    if allow_actions {
        specs.push(Spec {
            name: "write_file",
            description: "Create or overwrite a text file inside the notes folder (never the raw-evidence folder).",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path, relative to the notes folder" },
                    "content": { "type": "string", "description": "The full file contents" }
                },
                "required": ["path", "content"]
            }),
        });
        specs.push(Spec {
            name: "run_command",
            description: "Run one shell command in the notes folder. Read-only commands run at once; anything else asks the user first; destructive ones are refused.",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The command line to run" }
                },
                "required": ["command"]
            }),
        });
        specs.push(Spec {
            name: "act_in_app",
            description: "Act in the app in front: click once at a position from your last screenshot (destructive-looking targets always ask), or type text at its caret.",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "click": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "integer", "description": "0-10000 in your last screenshot" },
                            "y": { "type": "integer", "description": "0-10000 in your last screenshot" },
                            "label": { "type": "string", "description": "what the click targets, e.g. \"Save\"" }
                        },
                        "required": ["x", "y", "label"]
                    },
                    "type": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string", "description": "text to type at the caret" }
                        },
                        "required": ["text"]
                    }
                }
            }),
        });
    }
    specs
}

/// What the model receives as the tool's result. `image` rides along only for providers that can
/// show it (a screenshot a vision model should aim at); the loop shapes it per provider.
pub struct Outcome {
    pub image: Option<crate::companion::Image>,
    pub content: String,
}

fn blocked(verdict: &Verdict) -> Outcome {
    Outcome { image: None, content: format!("Blocked: {}", verdict.reason) }
}

fn denied(what: &str) -> Outcome {
    Outcome { image: None, content: format!("The user said no, so {what} did not happen.") }
}

/// Runs one tool call. `confirm` is the user's voice for Ask verdicts; `skip_allow` lets safe
/// verdicts run without asking, but a `Block` never asks and never runs. `app` is what the
/// screen tools need; without it they decline rather than guess.
pub fn execute(
    app: Option<&tauri::AppHandle>,
    brain: &Brain,
    name: &str,
    args: &serde_json::Value,
    allow_actions: bool,
    skip_allow: bool,
    confirm: &dyn Fn(&str, &str) -> bool,
) -> Outcome {
    match name {
        "read_file" => read(brain, &arg(args, "path")),
        "list_files" => list(brain, &arg(args, "path")),
        "search_files" => search(brain, &arg(args, "query"), &arg(args, "path")),
        "write_file" => write(brain, &arg(args, "path"), &arg(args, "content"), allow_actions, skip_allow, confirm),
        "run_command" => run(brain, &arg(args, "command"), allow_actions, skip_allow, confirm),
        "screenshot" | "draw" | "act_in_app" => screen(app, name, args, allow_actions, skip_allow, confirm),
        other => Outcome { image: None, content: format!("There is no tool named {other}.") },
    }
}

/// The screen tools run against the real display, so they live behind the Windows cfg.
#[cfg(windows)]
fn screen(
    app: Option<&tauri::AppHandle>,
    name: &str,
    args: &serde_json::Value,
    allow_actions: bool,
    skip_allow: bool,
    confirm: &dyn Fn(&str, &str) -> bool,
) -> Outcome {
    let Some(app) = app else {
        return Outcome { image: None, content: "Screen tools need the running app.".into() };
    };
    let result = match name {
        "screenshot" => crate::screen_tools::screenshot(app),
        "draw" => crate::screen_tools::draw(app, args),
        _ => crate::screen_tools::act(app, args, allow_actions, skip_allow, confirm),
    };
    result.unwrap_or_else(|error| Outcome { image: None, content: error })
}

#[cfg(not(windows))]
fn screen(
    _app: Option<&tauri::AppHandle>,
    _name: &str,
    _args: &serde_json::Value,
    _allow_actions: bool,
    _skip_allow: bool,
    _confirm: &dyn Fn(&str, &str) -> bool,
) -> Outcome {
    Outcome { image: None, content: "Screen actions are Windows-only.".into() }
}

fn arg(args: &serde_json::Value, key: &str) -> String {
    args.get(key)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string()
}

fn resolve_input(brain: &Brain, raw: &str) -> PathBuf {
    let raw = raw.trim().trim_matches('"').trim_matches('\'');
    if raw.is_empty() {
        return brain.root.clone();
    }
    if let Some(rest) = raw.strip_prefix('~') {
        if let Some(home) = std::env::home_dir() {
            return home.join(rest.trim_start_matches(['/', '\\']));
        }
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        brain.root.join(path)
    }
}

/// A gate shared by every tool: refuse before doing any work.
fn gate(verdict: Verdict, skip_allow: bool, confirm: &dyn Fn(&str, &str) -> bool) -> Result<(), Outcome> {
    match verdict.level {
        Level::Safe => Ok(()),
        Level::Block => Err(blocked(&verdict)),
        Level::Ask => {
            if skip_allow || confirm(&verdict.reason, &verdict.reason) {
                Ok(())
            } else {
                Err(denied("it"))
            }
        }
    }
}

fn read(brain: &Brain, raw: &str) -> Outcome {
    let path = resolve_input(brain, raw);
    if let Err(outcome) = gate(safety::check_read(&path, &home()), false, &|_, _| false) {
        return outcome;
    }
    match std::fs::read(&path) {
        Ok(bytes) => {
            if bytes.contains(&0) {
                return Outcome { image: None, content: "That file is binary, so it is not shown.".into() };
            }
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            if text.len() > MAX_READ {
                text.truncate(MAX_READ);
                text.push_str("\n…(cut here; read a narrower file for the rest)");
            }
            Outcome { image: None, content: text }
        }
        Err(error) => Outcome { image: None, content: format!("Could not read {}: {error}", path.display()) },
    }
}

fn list(brain: &Brain, raw: &str) -> Outcome {
    let path = resolve_input(brain, raw);
    if let Err(outcome) = gate(safety::check_read(&path, &home()), false, &|_, _| false) {
        return outcome;
    }
    let Ok(entries) = std::fs::read_dir(&path) else {
        return Outcome { image: None, content: format!("{} is not a readable folder.", path.display()) };
    };
    let mut lines = Vec::new();
    for entry in entries.flatten() {
        if lines.len() >= MAX_LIST {
            lines.push(format!("… ({} more not shown)", MAX_LIST));
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let mark = if entry.path().is_dir() { "/" } else { "" };
        lines.push(format!("{name}{mark}"));
    }
    if lines.is_empty() {
        return Outcome { image: None, content: format!("{} is empty.", path.display()) };
    }
    Outcome { image: None, content: lines.join("\n") }
}

fn search(brain: &Brain, query: &str, raw: &str) -> Outcome {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return Outcome { image: None, content: "Give a phrase to search for.".into() };
    }
    let root = resolve_input(brain, raw);
    if let Err(outcome) = gate(safety::check_read(&root, &home()), false, &|_, _| false) {
        return outcome;
    }
    let mut matches = Vec::new();
    walk(&root, 0, &mut |path| {
        if matches.len() >= MAX_MATCHES {
            return;
        }
        let Ok(content) = std::fs::read_to_string(path) else {
            return;
        };
        for (number, line) in content.lines().enumerate() {
            if line.to_ascii_lowercase().contains(&query) {
                let trimmed: String = line.trim().chars().take(200).collect();
                matches.push(format!("{}:{}: {}", path.display(), number + 1, trimmed));
                if matches.len() >= MAX_MATCHES {
                    break;
                }
            }
        }
    });
    if matches.is_empty() {
        return Outcome { image: None, content: format!("No note file mentions {query}.") };
    }
    let mut content = matches.join("\n");
    if matches.len() >= MAX_MATCHES {
        content.push_str("\n…(more matches not shown)");
    }
    Outcome { image: None, content }
}

fn walk(dir: &Path, depth: usize, visit: &mut dyn FnMut(&Path)) {
    if depth > MAX_SEARCH_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if path.is_dir() {
            if name != "node_modules" && name != ".git" && name != "target" {
                walk(&path, depth + 1, visit);
            }
        } else if std::fs::metadata(&path).map(|meta| meta.len() < 1024 * 1024).unwrap_or(false) {
            visit(&path);
        }
    }
}

fn write(
    brain: &Brain,
    raw: &str,
    content: &str,
    allow_actions: bool,
    skip_allow: bool,
    confirm: &dyn Fn(&str, &str) -> bool,
) -> Outcome {
    if !allow_actions {
        return Outcome {
            image: None,
            content: "File edits are switched off. The user can allow actions in Setup.".into(),
        };
    }
    let path = resolve_input(brain, raw);
    if let Err(outcome) = gate(safety::check_write(&path, &home(), brain), skip_allow, confirm) {
        return outcome;
    }
    let Some(parent) = path.parent() else {
        return Outcome { image: None, content: "That path has no folder to write into.".into() };
    };
    if let Err(error) = std::fs::create_dir_all(parent) {
        return Outcome { image: None, content: format!("Could not prepare {}: {error}", parent.display()) };
    }
    match std::fs::write(&path, content) {
        Ok(()) => Outcome { image: None, content: format!("Wrote {} ({} bytes).", path.display(), content.len()) },
        Err(error) => Outcome { image: None, content: format!("Could not write {}: {error}", path.display()) },
    }
}

fn run(
    brain: &Brain,
    command: &str,
    allow_actions: bool,
    skip_allow: bool,
    confirm: &dyn Fn(&str, &str) -> bool,
) -> Outcome {
    if !allow_actions {
        return Outcome {
            image: None,
            content: "Commands are switched off. The user can allow actions in Setup.".into(),
        };
    }
    let trimmed = command.trim();
    if let Err(outcome) = gate(safety::check_command(trimmed), skip_allow, confirm) {
        return outcome;
    }
    let mut child = match command_process(trimmed, brain) {
        Ok(child) => child,
        Err(error) => return Outcome { image: None, content: format!("Could not start the command: {error}") },
    };
    // The pipes are drained on threads: a chatty child must never block on a full pipe while
    // this thread is only polling for exit.
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let stderr = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < COMMAND_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Outcome { image: None, content: "The command ran past 30 seconds and was stopped.".into() };
            }
            Err(error) => return Outcome { image: None, content: format!("The command failed: {error}") },
        }
    };
    let output = format!("{}{}", stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    let mut output = output;
    if output.trim().is_empty() {
        output = if status.success() { "(no output)".into() } else { "(no error output)".into() };
    }
    if output.len() > MAX_COMMAND_OUTPUT {
        output.truncate(MAX_COMMAND_OUTPUT);
        output.push_str("\n…(cut here)");
    }
    Outcome {
        image: None,
        content: format!("exit {}\n{output}", if status.success() { "0" } else { "non-zero" }),
    }
}

#[cfg(windows)]
fn command_process(command: &str, brain: &Brain) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    Command::new("cmd.exe")
        .args(["/C", command])
        .current_dir(&brain.root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
}

#[cfg(not(windows))]
fn command_process(command: &str, brain: &Brain) -> std::io::Result<std::process::Child> {
    Command::new("sh")
        .args(["-c", command])
        .current_dir(&brain.root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn brain(name: &str) -> Brain {
        // Unique per test: these run in parallel, and one test's reset must never delete
        // another's tree out from under it.
        let root = std::env::home_dir()
            .unwrap()
            .join(".nova-test")
            .join(format!("tools-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("_raw")).unwrap();
        std::fs::create_dir_all(root.join("_context")).unwrap();
        std::fs::write(root.join("_context").join("index.md"), "# Index\n\n- kettle: descale it with vinegar, see raw steps\n").unwrap();
        std::fs::write(root.join("_raw").join("steps.txt"), "1. fill the kettle\n2. descale\n").unwrap();
        Brain {
            raw: Some(root.join("_raw")),
            context: Some(root.join("_context")),
            research: None,
            projects: None,
            root: root.clone(),
        }
    }

    fn always(allowed: bool) -> impl Fn(&str, &str) -> bool {
        move |_, _| allowed
    }

    #[test]
    fn actions_off_hides_write_and_command_tools() {
        let brain = brain("specs");
        let names: Vec<&str> = specs(&brain, false).iter().map(|spec| spec.name).collect();
        // Seeing the screen is a read; writing notes and running commands are not.
        assert_eq!(names, ["read_file", "list_files", "search_files", "screenshot", "draw"]);
        let names: Vec<&str> = specs(&brain, true).iter().map(|spec| spec.name).collect();
        assert_eq!(
            names,
            ["read_file", "list_files", "search_files", "screenshot", "draw", "write_file", "run_command", "act_in_app"]
        );
    }

    #[test]
    fn reads_resolve_against_the_brain_and_refuse_secrets() {
        let brain = brain("reads");
        let outcome = execute(None, &brain, "read_file", &json!({"path": "_context/index.md"}), false, false, &always(true));
        assert!(outcome.content.contains("descale it with vinegar"), "{:?}", outcome.content);
        let outcome = execute(None, &brain, "read_file", &json!({"path": "~/.ssh/id_rsa"}), false, false, &always(true));
        assert!(outcome.content.starts_with("Blocked:"), "{:?}", outcome.content);
    }

    #[test]
    fn search_finds_lines_across_the_brain() {
        let brain = brain("search");
        // "kettle" appears in both the context index and the raw steps, under different casings.
        let outcome = execute(None, &brain, "search_files", &json!({"query": "KETTLE"}), false, false, &always(true));
        assert!(outcome.content.contains("index.md"), "{:?}", outcome.content);
        assert!(outcome.content.contains("steps.txt"), "{:?}", outcome.content);
    }

    #[test]
    fn raw_evidence_is_never_written_even_when_actions_are_allowed() {
        let brain = brain("raw");
        let outcome = execute(
            None,
            &brain,
            "write_file",
            &json!({"path": "_raw/edit.txt", "content": "no"}),
            true,
            true,
            &always(true),
        );
        assert!(outcome.content.starts_with("Blocked:"), "{:?}", outcome.content);
        assert!(!brain.root.join("_raw").join("edit.txt").exists());
    }

    #[test]
    fn writes_ask_the_user_and_a_no_is_respected() {
        let brain = brain("write");
        let path = brain.root.join("_research").join("summary.md");
        // An overwrite is what asks: the file has to exist first.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "old").unwrap();
        let outcome = execute(
            None,
            &brain,
            "write_file",
            &json!({"path": "_research/summary.md", "content": "done"}),
            true,
            false,
            &always(false),
        );
        assert!(outcome.content.contains("said no"), "{:?}", outcome.content);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        let outcome = execute(
            None,
            &brain,
            "write_file",
            &json!({"path": "_research/summary.md", "content": "done"}),
            true,
            false,
            &always(true),
        );
        assert!(outcome.content.starts_with("Wrote "), "{:?}", outcome.content);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "done");
    }

    #[test]
    fn actions_off_refuses_writes_without_even_asking() {
        let brain = brain("actions-off");
        let outcome = execute(
            None,
            &brain,
            "write_file",
            &json!({"path": "_research/x.md", "content": "x"}),
            false,
            false,
            &always(true),
        );
        assert!(outcome.content.contains("switched off"), "{:?}", outcome.content);
    }

    #[test]
    fn read_only_commands_run_and_destructive_ones_are_refused() {
        let brain = brain("commands");
        let outcome = execute(None, &brain, "run_command", &json!({"command": "echo hello"}), true, false, &always(true));
        // `echo` is not on the read-only allowlist, so it asks: an allowed confirm runs it.
        assert!(outcome.content.contains("hello"), "{:?}", outcome.content);
        let outcome = execute(None, &brain, "run_command", &json!({"command": "format Q:"}), true, true, &always(true));
        assert!(outcome.content.starts_with("Blocked:"), "{:?}", outcome.content);
        let outcome = execute(None, &brain, "run_command", &json!({"command": "git status"}), true, false, &always(false));
        // Read-only commands never need to ask, so a deny-happy user still sees output.
        assert!(!outcome.content.contains("said no"), "{:?}", outcome.content);
    }
}
