//! A persistent shell for the agent: one PowerShell that lives across tool calls, so a `cd`, a
//! variable or a virtualenv set by one command is still there for the next. Policy (what may run,
//! what asks first) stays with the caller; this module only runs text and reads the reply.
//!
//! Each command is dot-sourced as a script block with stderr merged in, followed by a one-off
//! sentinel line so the reader knows where the output ends.
//!
//! ponytail: one shell for the whole app, so a background agent shares it with the foreground.

use std::io::{BufRead, BufReader, Write};

use base64::Engine;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTPUT: usize = 8 * 1024;

struct Session {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static COUNTER: AtomicU64 = AtomicU64::new(1);

fn start(dir: &Path) -> Result<Session, String> {
    let mut child = Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "-"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| format!("Couldn't start PowerShell: {e}"))?;
    let stdin = child.stdin.take().ok_or("The shell has no input.")?;
    let (tx, rx) = mpsc::channel();
    // Parse errors arrive on stderr; both streams feed the one channel.
    let mut pipes: Vec<Box<dyn std::io::Read + Send>> = Vec::new();
    pipes.push(Box::new(child.stdout.take().ok_or("The shell has no output.")?));
    pipes.push(Box::new(child.stderr.take().ok_or("The shell has no error output.")?));
    for pipe in pipes {
        let tx = tx.clone();
        std::thread::spawn(move || {
            // Raw bytes, lossy: one bad byte must not end the reader.
            for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
                if tx.send(String::from_utf8_lossy(&line).trim_end_matches('\r').to_string()).is_err() {
                    break;
                }
            }
        });
    }
    let mut session = Session { child, stdin, rx };
    writeln!(session.stdin, "[Console]::OutputEncoding = [Text.Encoding]::UTF8; $ProgressPreference = 'SilentlyContinue'")
        .and_then(|_| session.stdin.flush())
        .map_err(|e| e.to_string())?;
    Ok(session)
}

/// Forgets the shell, and with it its folder and variables.
pub fn reset() {
    if let Some(mut session) = SESSION.lock().unwrap_or_else(|p| p.into_inner()).take() {
        let _ = session.child.kill();
    }
}

/// Runs `command` in the shared shell (started in `dir` the first time) and returns its output.
pub fn exec(dir: &Path, command: &str) -> Result<String, String> {
    let mut guard = SESSION.lock().unwrap_or_else(|p| p.into_inner());
    if guard.as_mut().is_none_or(|s| s.child.try_wait().ok().flatten().is_some()) {
        *guard = Some(start(dir)?);
    }
    let session = guard.as_mut().expect("just started");
    while session.rx.try_recv().is_ok() {} // leftovers from a command that timed out
    let token = format!("NOVA-DONE-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    // One line, command base64-encoded: a syntax error in the command can't swallow the sentinel.
    let encoded = base64::engine::general_purpose::STANDARD.encode(command);
    writeln!(
        session.stdin,
        "try {{ . ([scriptblock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded}')))) 2>&1 }} catch {{ $_.Exception.Message }}; Write-Output '{token}'"
    )
        .and_then(|_| session.stdin.flush())
        .map_err(|e| format!("The shell stopped: {e}"))?;
    let deadline = Instant::now() + TIMEOUT;
    let mut output = String::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match session.rx.recv_timeout(left) {
            Ok(line) if line.trim() == token => break,
            Ok(line) => {
                if output.len() < MAX_OUTPUT {
                    output.push_str(&line);
                    output.push('\n');
                }
            }
            Err(_) => {
                let _ = session.child.kill();
                *guard = None;
                return Err(format!(
                    "The command ran past {} seconds, so the shell was restarted (its folder and variables are gone).{}",
                    TIMEOUT.as_secs(),
                    if output.trim().is_empty() { String::new() } else { format!(" Output so far:\n{output}") }
                ));
            }
        }
    }
    let mut output = output.trim_end().to_string();
    if output.len() >= MAX_OUTPUT {
        output = output.chars().take(MAX_OUTPUT).collect::<String>() + "\n…(output cut)";
    }
    Ok(if output.is_empty() { "(no output)".into() } else { output })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_keeps_its_folder_and_variables_between_commands() {
        let dir = std::env::temp_dir();
        assert_eq!(exec(&dir, "$x = 'kept'; New-Item -ItemType Directory -Force nova-term-test | Out-Null; Set-Location nova-term-test").unwrap(), "(no output)");
        assert_eq!(exec(&dir, "$x").unwrap(), "kept");
        assert!(exec(&dir, "(Get-Location).Path").unwrap().ends_with("nova-term-test"));
        assert!(exec(&dir, "Write-Error 'boom'; 'after'").unwrap().contains("after"));
        assert!(exec(&dir, "if (").is_ok(), "a parse error returns instead of hanging");
        exec(&dir, "Set-Location ..; Remove-Item nova-term-test").unwrap();
        reset();
        assert_eq!(exec(&dir, "$x").unwrap(), "(no output)", "reset forgets variables");
        reset();
    }
}
