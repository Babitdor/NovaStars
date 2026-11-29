//! The second brain: a notes folder whose layout and rules are injected into every prompt, so
//! the model can read and cite the user's own files instead of guessing.
//!
//! The contract mirrors the reference design: discovery by folder convention (`_raw`, `_context`,
//! `projects`, …), user-typed paths are never replaced, everything must live inside the user's
//! profile, and the prompt block is capped so small local models still fit.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// One notes location: where it lives and the one-line role the model is told about.
#[derive(Clone, Debug, PartialEq)]
pub struct Brain {
    pub root: PathBuf,
    pub raw: Option<PathBuf>,
    pub context: Option<PathBuf>,
    pub research: Option<PathBuf>,
    pub projects: Option<PathBuf>,
}

/// Folder-name aliases, tried case-insensitively against the root's entries.
const RAW: [&str; 2] = ["_raw", "raw"];
const CONTEXT: [&str; 3] = ["_context", "context", "wiki"];
const RESEARCH: [&str; 2] = ["_research", "research"];
const PROJECTS: [&str; 1] = ["projects"];

/// The prompt block is capped so a 0.8B local model still fits in its context window; over-cap
/// rules are truncated with a pointer to the file instead.
const MAX_BLOCK: usize = 6000;

/// Resolves the notes folder for a saved root path. Blank means the feature is off, so `Ok(None)`
/// is the ordinary "not configured" answer, not an error.
pub fn resolve(saved: &str) -> Result<Option<Brain>, String> {
    let saved = saved.trim();
    if saved.is_empty() {
        return Ok(None);
    }
    let root = expand_home(saved)?;
    if !root.is_dir() {
        return Err(format!(
            "The notes folder {} does not exist. Check the path or create it.",
            root.display()
        ));
    }
    let root = canonical(&root)?;
    let home = canonical(&home_dir()?)?;
    if same_dir(&root, &home) || !starts_with_dir(&root, &home) {
        return Err("The notes folder must be inside your user folder, not the folder itself.".into());
    }
    let find = |names: &[&str]| find_dir(&root, names);
    Ok(Some(Brain {
        raw: find(&RAW),
        context: find(&CONTEXT),
        research: find(&RESEARCH),
        projects: find(&PROJECTS),
        root,
    }))
}

/// Creates a starter notes folder without ever overwriting: every file is written with `wx`, so a
/// second click (or an existing folder) costs nothing. A `CLAUDE.md` already carrying the user's
/// rules means no `AGENTS.md` is added on top of it.
pub fn create(saved: &str) -> Result<Brain, String> {
    let root = expand_home(saved)?;
    for dir in [
        Path::new("_raw"),
        Path::new("_context"),
        Path::new("_research"),
        Path::new("projects"),
    ] {
        fs::create_dir_all(root.join(dir))
            .map_err(|e| format!("Couldn't create {}: {e}", root.join(dir).display()))?;
    }
    write_new(&root.join("AGENTS.md"), RULES)?;
    write_new(&root.join("_context").join("index.md"), INDEX)?;
    write_new(&root.join("projects").join("index.md"), PROJECTS_INDEX)?;
    resolve(saved)?.ok_or_else(|| "The notes folder could not be resolved after creating it.".into())
}

/// The rules text: `AGENTS.md`, or `CLAUDE.md` for people who already keep one, cached by
/// modification time so every ask does not re-read the file.
pub fn rules(root: &Path) -> String {
    static CACHE: Mutex<Option<(PathBuf, SystemTime, u64, String)>> = Mutex::new(None);
    let Some(path) = pick_rules(root) else {
        return String::new();
    };
    let Ok(meta) = fs::metadata(&path) else {
        return String::new();
    };
    let Ok(modified) = meta.modified() else {
        return String::new();
    };
    let mut cache = CACHE.lock().expect("the rules cache never poisons");
    if let Some((cached, at, len, text)) = cache.as_ref() {
        if cached == &path && *at == modified && *len == meta.len() {
            return text.clone();
        }
    }
    let text = fs::read_to_string(&path).unwrap_or_default();
    *cache = Some((path, modified, meta.len(), text.clone()));
    text
}

fn pick_rules(root: &Path) -> Option<PathBuf> {
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let path = root.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// The prompt block: where the notes are, what each folder is for, and the user's own rules.
pub fn layout_block(brain: &Brain) -> String {
    let mut block = String::new();
    block.push_str(&format!(
        "\n\nThe user's notes folder is {}. Relative paths in your file tools resolve against it.\n\nLayout:\n",
        brain.root.display()
    ));
    let mut line = |path: &Path, role: &str| {
        block.push_str(&format!("- {}: {}\n", path.display(), role));
    };
    line(&brain.root, "the second brain root");
    if let Some(context) = &brain.context {
        line(context, "memory and the wiki. Start at index.md inside it.");
    }
    if let Some(raw) = &brain.raw {
        line(raw, "raw evidence, unedited: the proof. Read and cite it; never change it.");
    }
    if let Some(research) = &brain.research {
        line(research, "research write-ups built from the context.");
    }
    if let Some(projects) = &brain.projects {
        line(projects, "one line per project.");
    }
    let rules = rules(&brain.root);
    if !rules.trim().is_empty() {
        block.push_str("\nThe user's rules for working in the notes:\n<second-brain-rules>\n");
        block.push_str(rules.trim());
        block.push_str("\n</second-brain-rules>\n");
    }
    block.push_str(
        "\nStart at index.md, then read what it points to with your file tools. Never write, \
move or delete anything in the raw evidence folder; the tools refuse it. Cite the file you used.\n",
    );
    if block.len() > MAX_BLOCK {
        block.truncate(MAX_BLOCK);
        block.push_str("\n…(cut here; read AGENTS.md for the rest)\n");
    }
    block
}

/// Where the brain lives in the settings UI: one line per found location, for `brain_check`.
pub fn describe(brain: &Brain) -> Vec<String> {
    let mut lines = vec![format!("Root: {}", brain.root.display())];
    for (path, label) in [
        (brain.context.as_ref(), "Context (memory)"),
        (brain.raw.as_ref(), "Raw evidence"),
        (brain.research.as_ref(), "Research"),
        (brain.projects.as_ref(), "Projects"),
    ] {
        if let Some(path) = path {
            lines.push(format!("{label}: {}", path.display()));
        }
    }
    if rules(&brain.root).trim().is_empty() {
        lines.push("No AGENTS.md rules found.".into());
    } else {
        lines.push("Rules: AGENTS.md loaded with every reply.".into());
    }
    lines
}

fn find_dir(root: &Path, names: &[&str]) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if entry.path().is_dir() && names.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            return canonical(&entry.path()).ok();
        }
    }
    None
}

fn write_new(path: &Path, content: &str) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    match fs::File::options().write(true).create_new(true).open(path) {
        Ok(mut file) => std::io::Write::write_all(&mut file, content.as_bytes())
            .map_err(|e| format!("Couldn't write {}: {e}", path.display())),
        // An existing file wins: the folder is the user's, not ours.
        Err(_) if path.exists() => Ok(()),
        Err(e) => Err(format!("Couldn't create {}: {e}", path.display())),
    }
}

fn expand_home(saved: &str) -> Result<PathBuf, String> {
    let trimmed = saved.trim();
    if let Some(rest) = trimmed.strip_prefix('~') {
        let home = home_dir()?;
        let rest = rest.trim_start_matches(['/', '\\']);
        return Ok(if rest.is_empty() {
            home
        } else {
            home.join(rest)
        });
    }
    let path = PathBuf::from(trimmed);
    if path.is_relative() {
        return Err("Use an absolute path for the notes folder.".into());
    }
    Ok(path)
}

fn home_dir() -> Result<PathBuf, String> {
    std::env::home_dir()
        .filter(|home| !home.as_os_str().is_empty())
        .ok_or_else(|| "Could not find your user folder.".into())
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    // A missing tail is fine (create makes it next); canonicalize what exists and join the rest.
    match path.canonicalize() {
        Ok(canonical) => Ok(unverbatim(&canonical)),
        Err(_) => {
            let (existing, tail) = split_existing(path);
            let base = existing.canonicalize().map_err(|e| {
                format!("Couldn't resolve {}: {e}", path.display())
            })?;
            Ok(tail.into_iter().fold(unverbatim(&base), |base, part| base.join(part)))
        }
    }
}

/// Windows' `canonicalize` answers with `\\?\C:\…` verbatim paths, which never prefix-match the
/// plain `C:\…` form of `home_dir`. Every path that crosses a comparison goes through here.
pub(crate) fn unverbatim(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();
    let stripped = text.strip_prefix(r"\\?\").unwrap_or(&text);
    PathBuf::from(stripped.to_owned())
}

/// Prefix containment, case-insensitively where the filesystem is case-insensitive. A path is
/// "inside" a folder even when the user typed different casing.
pub(crate) fn starts_with_dir(path: &Path, base: &Path) -> bool {
    #[cfg(windows)]
    {
        let parts = |p: &Path| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
                .collect::<Vec<_>>()
        };
        let (parts, base_parts) = (parts(path), parts(base));
        parts.len() >= base_parts.len() && parts[..base_parts.len()] == base_parts[..]
    }
    #[cfg(not(windows))]
    {
        path.starts_with(base)
    }
}

/// Equality of two folders, with the same casing rules as `starts_with_dir`.
pub(crate) fn same_dir(path: &Path, base: &Path) -> bool {
    starts_with_dir(path, base)
        && path.components().count() == base.components().count()
}

fn split_existing(path: &Path) -> (PathBuf, Vec<std::ffi::OsString>) {
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    while !existing.exists() {
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    tail.reverse();
    (existing, tail)
}

const RULES: &str = r#"# Second brain

- Knowledge flows one way: `_raw/` -> `_context/` -> `_research/`. Never write synthesis back into `_raw/`.
- Read `_context/index.md` first; it points at everything else.
- When answering from evidence, cite the file in `_raw/` you used.
- Put new research and summaries in `_research/`.
"#;

const INDEX: &str = r#"# Index

One line per topic, pointing at the file that holds it:

- (empty — add topics here as notes arrive)
"#;

const PROJECTS_INDEX: &str = r#"# Projects

One line per project.
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        // Under the user profile, because resolve refuses roots outside it.
        let dir = std::env::home_dir()
            .unwrap()
            .join(".nova-test")
            .join(format!("{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn blank_is_off_and_missing_roots_are_errors() {
        assert_eq!(resolve("").unwrap(), None);
        assert_eq!(resolve("   ").unwrap(), None);
        let missing = scratch("missing").join("nope");
        assert!(resolve(&missing.to_string_lossy()).is_err());
    }

    #[test]
    fn discovers_folders_by_convention_case_insensitively() {
        let root = scratch("discover");
        fs::create_dir_all(root.join("_RAW")).unwrap();
        fs::create_dir_all(root.join("Wiki")).unwrap();
        fs::create_dir_all(root.join("_research")).unwrap();
        let brain = resolve(&root.to_string_lossy()).unwrap().unwrap();
        assert_eq!(brain.raw.as_ref().unwrap().file_name().unwrap(), "_RAW");
        assert_eq!(brain.context.as_ref().unwrap().file_name().unwrap(), "Wiki");
        assert!(brain.research.is_some());
        assert!(brain.projects.is_none(), "a missing location is simply absent");
        assert!(brain.root.starts_with(canonical(&root).unwrap()));
    }

    #[test]
    fn rejects_roots_outside_the_user_profile() {
        let outside = if cfg!(windows) { PathBuf::from("C:\\Windows") } else { PathBuf::from("/etc") };
        if !outside.is_dir() {
            return;
        }
        let error = resolve(&outside.to_string_lossy()).unwrap_err();
        assert!(error.contains("user folder"), "{error}");
    }

    #[test]
    fn create_is_idempotent_and_writes_the_starter_rules() {
        let root = scratch("create");
        let saved = root.join("Notes");
        let brain = create(&saved.to_string_lossy()).unwrap();
        assert!(brain.raw.is_some() && brain.context.is_some());
        assert!(brain.root.join("AGENTS.md").is_file());
        let rules_before = rules(&brain.root);
        assert!(rules_before.contains("_raw/"));
        // A second create changes nothing, and the user's edits are never touched.
        fs::write(brain.root.join("AGENTS.md"), "# Mine\n").unwrap();
        create(&saved.to_string_lossy()).unwrap();
        assert_eq!(fs::read_to_string(brain.root.join("AGENTS.md")).unwrap(), "# Mine\n");
        assert_eq!(rules(&brain.root), "# Mine\n", "the cache tracks edits");
    }

    #[test]
    fn rules_fall_back_to_claude_md() {
        let root = scratch("claude");
        fs::create_dir_all(&root).unwrap();
        assert_eq!(rules(&root), "");
        fs::write(root.join("CLAUDE.md"), "claude rules").unwrap();
        assert_eq!(rules(&root), "claude rules");
        // AGENTS.md wins when both exist.
        fs::write(root.join("AGENTS.md"), "agents rules").unwrap();
        assert_eq!(rules(&root), "agents rules");
    }

    #[test]
    fn layout_block_names_every_found_location_and_the_rules() {
        let root = scratch("layout");
        let saved = root.join("Brain");
        let brain = create(&saved.to_string_lossy()).unwrap();
        let block = layout_block(&brain);
        assert!(block.contains("The user's notes folder is"), "{block}");
        assert!(block.contains("raw evidence, unedited"), "{block}");
        assert!(block.contains("<second-brain-rules>"), "{block}");
        assert!(block.contains("Never write, move or delete anything in the raw evidence folder"));
        assert!(block.len() <= MAX_BLOCK + 80, "the block stays bounded");
        // A huge rules file is cut with a pointer, never silently dropped.
        fs::write(brain.root.join("AGENTS.md"), "x".repeat(MAX_BLOCK * 3)).unwrap();
        let cut = layout_block(&resolve(&saved.to_string_lossy()).unwrap().unwrap());
        assert!(cut.contains("read AGENTS.md for the rest"));
        assert!(cut.len() < MAX_BLOCK * 2);
    }

    #[test]
    fn describe_lists_what_was_found() {
        let root = scratch("describe");
        let brain = create(&root.join("N").to_string_lossy()).unwrap();
        let lines = describe(&brain);
        assert!(lines.iter().any(|l| l.starts_with("Root: ")));
        assert!(lines.iter().any(|l| l.contains("Raw evidence")));
        assert!(lines.iter().any(|l| l.contains("AGENTS.md")));
    }
}
