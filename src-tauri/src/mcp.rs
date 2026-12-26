//! Connections: Model Context Protocol servers the user added (Linear, Notion, a filesystem…).
//! A server is either a program Nova starts (stdio, one JSON-RPC message per line) or an HTTP
//! endpoint (streamable HTTP: JSON or an SSE reply). Its tools join the agent's list as
//! `mcp__<server>__<tool>`. Tools a server marks read-only run freely; everything else is an
//! action — it needs actions allowed and asks first.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TOOLS_PER_SERVER: usize = 40;
const MAX_RESULT: usize = 16 * 1024;
const PROTOCOL: &str = "2025-06-18";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    pub name: String,
    /// Program to start for a stdio server (e.g. `npx`), with its arguments.
    pub command: String,
    pub args: Vec<String>,
    /// `KEY=value` lines for the program's environment (tokens the server needs).
    pub env: Vec<String>,
    /// URL of an HTTP server; used when `command` is blank.
    pub url: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    pub read_only: bool,
}

enum Transport {
    Stdio { child: Child, stdin: ChildStdin, rx: Receiver<Value> },
    Http { url: String, session: Option<String>, client: reqwest::blocking::Client },
}

struct Client {
    config: Connection,
    transport: Transport,
    next: u64,
    tools: Vec<Tool>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Transport::Stdio { child, .. } = &mut self.transport {
            let _ = child.kill();
        }
    }
}

// ponytail: one lock for all servers; a slow tool call blocks other servers' calls meanwhile.
// Per-server locks if several connections are used at once.
static CLIENTS: Mutex<Option<HashMap<String, Client>>> = Mutex::new(None);

/// The values of every connection's `KEY=value` environment lines, `${NAME}` expanded: the
/// tokens MCP servers are given, so the audit trace can remove them word for word.
pub(crate) fn secret_values(connections: &[Connection]) -> Vec<String> {
    connections
        .iter()
        .flat_map(|connection| &connection.env)
        .filter_map(|line| line.split_once('='))
        .map(|(_, value)| expand(value.trim()))
        .collect()
}

/// `${NAME}` reads the secret from Nova's own environment, so settings.json never has to hold it.
fn expand(value: &str) -> String {
    match value.strip_prefix("${").and_then(|rest| rest.strip_suffix('}')) {
        Some(name) => std::env::var(name).unwrap_or_default(),
        None => value.to_string(),
    }
}

/// Adds the signed-in token, if this connection has one.
fn authed(request: reqwest::blocking::RequestBuilder, name: &str) -> reqwest::blocking::RequestBuilder {
    match crate::mcp_oauth::bearer(name) {
        Some(token) => request.bearer_auth(token),
        None => request,
    }
}

/// `Linear Issues!` → `linear_issues`: the part of a tool name OpenAI-style APIs accept.
pub fn slug(name: &str) -> String {
    let mut out: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    out.truncate(24);
    out.trim_matches('_').to_string()
}

pub fn tool_name(server: &str, tool: &str) -> String {
    let mut name = format!("mcp__{}__{}", slug(server), tool.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect::<String>());
    name.truncate(64);
    name
}

impl Client {
    fn start(config: &Connection) -> Result<Client, String> {
        let transport = if !config.command.trim().is_empty() {
            let mut command = Command::new(config.command.trim());
            command.args(&config.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
            for line in &config.env {
                if let Some((key, value)) = line.split_once('=') {
                    command.env(key.trim(), expand(value.trim()));
                }
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let mut child = command.spawn().map_err(|e| format!("Couldn't start {}: {e}", config.command))?;
            let stdin = child.stdin.take().ok_or("The server has no input.")?;
            let stdout = child.stdout.take().ok_or("The server has no output.")?;
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(message) = serde_json::from_str::<Value>(&line) {
                        if tx.send(message).is_err() {
                            break;
                        }
                    }
                }
            });
            Transport::Stdio { child, stdin, rx }
        } else {
            let url = reqwest::Url::parse(config.url.trim()).map_err(|_| "Give the server a program to run or an http(s) URL.")?;
            if !matches!(url.scheme(), "http" | "https") {
                return Err("Connection URLs must be http or https.".into());
            }
            Transport::Http {
                url: url.to_string(),
                session: None,
                client: reqwest::blocking::Client::builder().timeout(TIMEOUT).build().map_err(|e| e.to_string())?,
            }
        };
        let mut client = Client { config: config.clone(), transport, next: 1, tools: Vec::new() };
        client.request("initialize", json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": { "name": "NovaStars", "version": env!("CARGO_PKG_VERSION") }
        }))?;
        client.notify("notifications/initialized")?;
        let mut cursor: Option<String> = None;
        for _ in 0..5 {
            let page = client.request("tools/list", cursor.as_ref().map_or(json!({}), |c| json!({ "cursor": c })))?;
            for tool in page["tools"].as_array().into_iter().flatten() {
                if client.tools.len() >= MAX_TOOLS_PER_SERVER {
                    break;
                }
                client.tools.push(Tool {
                    name: tool["name"].as_str().unwrap_or_default().to_string(),
                    description: tool["description"].as_str().unwrap_or_default().chars().take(400).collect(),
                    schema: tool.get("inputSchema").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                    read_only: tool["annotations"]["readOnlyHint"].as_bool().unwrap_or(false),
                });
            }
            cursor = page["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(client)
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        match &mut self.transport {
            Transport::Stdio { stdin, .. } => writeln!(stdin, "{message}").and_then(|_| stdin.flush()).map_err(|e| e.to_string()),
            Transport::Http { url, session, client } => {
                let mut request = authed(client.post(url.as_str()).header("Accept", "application/json, text/event-stream").json(&message), &self.config.name);
                if let Some(id) = session {
                    request = request.header("Mcp-Session-Id", id.as_str());
                }
                request.send().map(|_| ()).map_err(|e| e.to_string())
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let reply = match &mut self.transport {
            Transport::Stdio { stdin, rx, .. } => {
                writeln!(stdin, "{message}").and_then(|_| stdin.flush()).map_err(|e| format!("The server stopped: {e}"))?;
                let deadline = Instant::now() + TIMEOUT;
                loop {
                    let left = deadline.saturating_duration_since(Instant::now());
                    let reply = rx.recv_timeout(left).map_err(|_| format!("{} didn't answer {method} in time.", self.config.name))?;
                    // Notifications and the server's own requests are skipped: Nova offers no
                    // client capabilities, so it has nothing to answer them with.
                    if reply.get("id").and_then(Value::as_u64) == Some(id) && reply.get("method").is_none() {
                        break reply;
                    }
                }
            }
            Transport::Http { url, session, client } => {
                let mut request = authed(client.post(url.as_str()).header("Accept", "application/json, text/event-stream").json(&message), &self.config.name);
                if let Some(sid) = session.as_ref() {
                    request = request.header("Mcp-Session-Id", sid.as_str());
                }
                let response = request.send().map_err(|e| e.to_string())?;
                if let Some(sid) = response.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                    *session = Some(sid.to_string());
                }
                let status = response.status();
                let body = response.text().map_err(|e| e.to_string())?;
                if status == reqwest::StatusCode::UNAUTHORIZED {
                    return Err(format!("{} needs you to sign in (Setup → Connections → Sign in).", self.config.name));
                }
                if !status.is_success() {
                    return Err(format!("{} answered {status}.", self.config.name));
                }
                parse_http_reply(&body, id).ok_or_else(|| format!("{} sent no reply to {method}.", self.config.name))?
            }
        };
        if let Some(error) = reply.get("error") {
            return Err(format!("{}: {}", self.config.name, error["message"].as_str().unwrap_or("error")));
        }
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// A streamable-HTTP body is one JSON reply or an SSE stream holding it.
fn parse_http_reply(body: &str, id: u64) -> Option<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(body.trim()) {
        return Some(value);
    }
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
        .find(|message| message.get("id").and_then(Value::as_u64) == Some(id))
}

fn with_client<T>(config: &Connection, f: impl FnOnce(&mut Client) -> Result<T, String>) -> Result<T, String> {
    let mut guard = CLIENTS.lock().unwrap_or_else(|p| p.into_inner());
    let clients = guard.get_or_insert_with(HashMap::new);
    let key = slug(&config.name);
    if clients.get(&key).is_none_or(|client| client.config != *config) {
        clients.remove(&key);
        clients.insert(key.clone(), Client::start(config)?);
    }
    let client = clients.get_mut(&key).expect("just inserted");
    let result = f(client);
    if result.is_err() {
        // A broken pipe or a timeout: start fresh next time.
        if let Transport::Stdio { child, .. } = &mut client.transport {
            if child.try_wait().ok().flatten().is_some() {
                clients.remove(&key);
            }
        }
    }
    result
}

/// Past this many tools the list would crowd the model's context, so it gets two meta tools
/// (`mcp_search`, `mcp_call`) instead and finds the rest by keyword.
const LAZY_ABOVE: usize = 12;
const SEARCH_HITS: usize = 8;

/// Every enabled server's tools as (full name, description, schema). A server that fails to
/// start is skipped.
fn catalog(connections: &[Connection]) -> Vec<(String, String, Value)> {
    let mut out = Vec::new();
    for config in connections.iter().filter(|c| c.enabled && !c.name.trim().is_empty()) {
        let Ok(tools) = with_client(config, |client| Ok(client.tools.clone())) else { continue };
        for tool in tools {
            out.push((tool_name(&config.name, &tool.name), format!("[{}] {}", config.name, tool.description), tool.schema));
        }
    }
    out
}

fn function(name: &str, description: &str, parameters: Value) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": parameters } })
}

/// The tool list, in the agent's function shape.
pub fn specs(connections: &[Connection]) -> Vec<Value> {
    let all = catalog(connections);
    if all.len() <= LAZY_ABOVE {
        return all.into_iter().map(|(name, description, schema)| function(&name, &description, schema)).collect();
    }
    vec![
        function(
            "mcp_search",
            &format!("Search the {} tools of the connected servers by keyword. Returns tool names, descriptions and argument schemas; call one with mcp_call.", all.len()),
            json!({ "type": "object", "properties": { "query": { "type": "string" } }, "required": ["query"] }),
        ),
        function(
            "mcp_call",
            "Call a connected server's tool found with mcp_search. `name` is the full tool name (mcp__server__tool); `arguments` follows its schema.",
            json!({ "type": "object", "properties": { "name": { "type": "string" }, "arguments": { "type": "object" } }, "required": ["name"] }),
        ),
    ]
}

/// Lexical ranking: how many query words appear in the name or description, best first.
fn rank(entries: &[(String, String, Value)], query: &str, limit: usize) -> Vec<usize> {
    let words: Vec<String> = query.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(str::to_string).collect();
    let mut scored: Vec<(usize, usize)> = entries
        .iter()
        .enumerate()
        .map(|(i, (name, description, _))| {
            let haystack = format!("{name} {description}").to_lowercase();
            (i, words.iter().filter(|w| haystack.contains(w.as_str())).count())
        })
        .filter(|(_, score)| *score > 0)
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.into_iter().take(limit).map(|(i, _)| i).collect()
}

/// The `mcp_search` answer.
pub fn search(connections: &[Connection], query: &str) -> String {
    let all = catalog(connections);
    let hits = rank(&all, query, SEARCH_HITS);
    if hits.is_empty() {
        return "No connected tool matched. Try other or more concrete words.".into();
    }
    hits.into_iter()
        .map(|i| {
            let (name, description, schema) = &all[i];
            let schema: String = schema.to_string().chars().take(600).collect();
            format!("{name}: {description}\nschema: {schema}")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Which connection and tool an `mcp__…` name points at, and whether it is read-only.
pub fn find(connections: &[Connection], full: &str) -> Option<(Connection, Tool)> {
    for config in connections.iter().filter(|c| c.enabled) {
        let prefix = format!("mcp__{}__", slug(&config.name));
        if !full.starts_with(&prefix) {
            continue;
        }
        let tools = with_client(config, |client| Ok(client.tools.clone())).ok()?;
        return tools.into_iter().find(|tool| tool_name(&config.name, &tool.name) == full).map(|tool| (config.clone(), tool));
    }
    None
}

pub fn call(config: &Connection, tool: &str, args: &Value) -> Result<String, String> {
    let result = with_client(config, |client| client.request("tools/call", json!({ "name": tool, "arguments": args })))?;
    let mut text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|part| match part["type"].as_str() {
            Some("text") => part["text"].as_str().unwrap_or_default().to_string(),
            Some(kind) => format!("[{kind} omitted]"),
            None => String::new(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        text = result.get("structuredContent").map(Value::to_string).unwrap_or_default();
    }
    if result["isError"].as_bool() == Some(true) {
        text = format!("The tool reported an error: {text}");
    }
    Ok(text.chars().take(MAX_RESULT).collect())
}

/// For the Connections page: start (or reuse) the server and list its tools.
pub fn test(config: &Connection) -> Result<Vec<Tool>, String> {
    with_client(config, |client| Ok(client.tools.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ranks_by_matching_words_and_secrets_expand_from_the_environment() {
        let entry = |name: &str, description: &str| (name.to_string(), description.to_string(), json!({}));
        let all = [entry("mcp__a__create_issue", "[a] Create an issue"), entry("mcp__a__list_docs", "[a] List documents"), entry("mcp__b__create_doc", "[b] Create a document")];
        assert_eq!(rank(&all, "create document", 8), [2, 0, 1]);
        assert!(rank(&all, "weather", 8).is_empty());
        assert_eq!(rank(&all, "create document", 1), [2]);
        std::env::set_var("NOVA_TEST_SECRET", "s3");
        assert_eq!(expand("${NOVA_TEST_SECRET}"), "s3");
        assert_eq!(expand("plain"), "plain");
        assert_eq!(expand("${NOVA_TEST_MISSING_VAR}"), "");
    }

    #[test]
    fn names_are_safe_for_function_calling() {
        assert_eq!(tool_name("Linear Issues!", "list_issues"), "mcp__linear_issues__list_issues");
        assert!(tool_name(&"x".repeat(80), &"y".repeat(80)).len() <= 64);
    }

    #[test]
    fn http_replies_come_as_json_or_sse() {
        assert_eq!(parse_http_reply(r#"{"id":3,"result":{}}"#, 3).unwrap()["id"], 3);
        let sse = "event: message\ndata: {\"method\":\"notifications/progress\"}\n\ndata: {\"id\":4,\"result\":{\"ok\":true}}\n";
        assert_eq!(parse_http_reply(sse, 4).unwrap()["result"]["ok"], true);
    }

    #[test]
    fn a_stdio_server_lists_and_calls_tools() {
        // A tiny MCP server in a script: answers initialize, tools/list and tools/call.
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("server.py");
        std::fs::write(&script, r#"
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    r = {}
    if m["method"] == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Echo text", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True}}]}
    elif m["method"] == "tools/call":
        r = {"content": [{"type": "text", "text": "echo: " + m["params"]["arguments"]["text"]}]}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#).unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        if Command::new(python).arg("--version").output().is_err() {
            return; // no Python on this machine: nothing to talk to
        }
        let config = Connection { name: "Echo".into(), command: python.into(), args: vec![script.display().to_string()], enabled: true, ..Default::default() };
        let tools = test(&config).unwrap();
        assert!(tools[0].read_only);
        let connections = [config.clone()];
        assert_eq!(specs(&connections)[0]["function"]["name"], "mcp__echo__echo");
        let (found, tool) = find(&connections, "mcp__echo__echo").unwrap();
        assert_eq!(call(&found, &tool.name, &json!({ "text": "hi" })).unwrap(), "echo: hi");
    }
}
