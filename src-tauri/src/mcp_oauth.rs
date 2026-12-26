//! OAuth sign-in for remote (HTTP) MCP servers: metadata discovery, dynamic client registration,
//! authorization code + PKCE through a one-shot loopback redirect, and refresh. Grants live in
//! `<app data>/mcp-oauth.json`, never in settings.json, so exporting or syncing settings cannot
//! leak a token. The model never sees a token: `mcp.rs` adds the header itself.
//!
//! ponytail: public clients only (no client secret), one grant per connection name, no sign-out
//! button yet (delete the file entry or the file).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use base64::Engine;
use reqwest::blocking::Client;
use ring::digest;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const SIGN_IN_WAIT: Duration = Duration::from_secs(180);
static DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

#[derive(Clone, Serialize, Deserialize)]
struct Grant {
    client_id: String,
    token_endpoint: String,
    access: String,
    refresh: Option<String>,
    expires_at: i64,
}

fn file() -> Option<PathBuf> {
    DIR.get().map(|dir| dir.join("mcp-oauth.json"))
}

fn load() -> HashMap<String, Grant> {
    file().and_then(|path| std::fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn store(key: &str, grant: Grant) -> Result<(), String> {
    let path = file().ok_or("Nova's data folder isn't ready yet.")?;
    let mut all = load();
    all.insert(key.to_string(), grant);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn now() -> i64 {
    chrono::Local::now().timestamp()
}

fn random(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    SystemRandom::new().fill(&mut buf).map_err(|_| "No secure random source.".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()))
}

/// The code from the browser's redirect request line, after checking `state`.
fn parse_callback(request_line: &str, state: &str) -> Result<String, String> {
    let path = request_line.split_whitespace().nth(1).ok_or("Unreadable sign-in redirect.")?;
    let url = reqwest::Url::parse(&format!("http://127.0.0.1{path}")).map_err(|e| e.to_string())?;
    let get = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
    if let Some(error) = get("error") {
        return Err(format!("The server refused the sign-in: {error}"));
    }
    if get("state").as_deref() != Some(state) {
        return Err("The sign-in redirect didn't match this request.".into());
    }
    get("code").ok_or_else(|| "The sign-in redirect had no code.".into())
}

struct Meta {
    authorization: String,
    token: String,
    registration: String,
}

fn discover(http: &Client, mcp_url: &str) -> Result<Meta, String> {
    let url = reqwest::Url::parse(mcp_url).map_err(|_| "Sign-in needs the server's http(s) URL.")?;
    let origin = url.origin().ascii_serialization();
    // The protected-resource document names the authorization server; plain servers are their own.
    let issuer = http
        .get(format!("{origin}/.well-known/oauth-protected-resource"))
        .send()
        .ok()
        .and_then(|r| r.json::<Value>().ok())
        .and_then(|v| v["authorization_servers"][0].as_str().map(|s| s.trim_end_matches('/').to_string()))
        .unwrap_or(origin);
    let doc: Value = http
        .get(format!("{issuer}/.well-known/oauth-authorization-server"))
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Couldn't read the server's sign-in settings: {e}"))?
        .json()
        .map_err(|e| e.to_string())?;
    let field = |key: &str| doc[key].as_str().map(str::to_string);
    Ok(Meta {
        authorization: field("authorization_endpoint").ok_or("The server has no authorization endpoint.")?,
        token: field("token_endpoint").ok_or("The server has no token endpoint.")?,
        registration: field("registration_endpoint").ok_or("This server can't register Nova automatically.")?,
    })
}

fn token_request(http: &Client, endpoint: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    let reply: Value = http
        .post(endpoint)
        .header("Accept", "application/json")
        .form(form)
        .send()
        .map_err(|e| e.to_string())?
        .json()
        .map_err(|e| e.to_string())?;
    if reply["access_token"].as_str().is_none() {
        return Err(format!("The server gave no token: {}", reply["error"].as_str().unwrap_or("unknown error")));
    }
    Ok(reply)
}

fn grant_from(reply: &Value, client_id: &str, endpoint: &str, old_refresh: Option<String>) -> Grant {
    Grant {
        client_id: client_id.to_string(),
        token_endpoint: endpoint.to_string(),
        access: reply["access_token"].as_str().unwrap_or_default().to_string(),
        refresh: reply["refresh_token"].as_str().map(str::to_string).or(old_refresh),
        // A minute early, so a token never expires mid-request.
        expires_at: now() + reply["expires_in"].as_i64().unwrap_or(3600) - 60,
    }
}

fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + SIGN_IN_WAIT;
    while Instant::now() < deadline {
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let text = String::from_utf8_lossy(&buf[..n]);
        let line = text.lines().next().unwrap_or_default();
        // Browsers also ask for /favicon.ico; only the callback ends the wait.
        if !line.starts_with("GET /callback") {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        }
        let result = parse_callback(line, state);
        let body = if result.is_ok() { "Signed in. You can close this tab and go back to Nova." } else { "Sign-in failed. Go back to Nova." };
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        return result;
    }
    Err("Sign-in timed out. Try again.".into())
}

/// Signs `name` in at `mcp_url`, opening the browser through `open`. Blocks until done.
pub fn authorize(name: &str, mcp_url: &str, open: &dyn Fn(&str) -> Result<(), String>) -> Result<(), String> {
    let http = Client::builder().timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
    let meta = discover(&http, mcp_url)?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(|e| e.to_string())?.port());
    let registered: Value = http
        .post(&meta.registration)
        .json(&json!({
            "client_name": "NovaStars",
            "redirect_uris": [redirect],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("The server refused to register Nova: {e}"))?
        .json()
        .map_err(|e| e.to_string())?;
    let client_id = registered["client_id"].as_str().ok_or("The server gave Nova no client id.")?.to_string();
    let (verifier, state) = (random(32)?, random(16)?);
    let url = reqwest::Url::parse_with_params(
        &meta.authorization,
        [
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("code_challenge", challenge(&verifier).as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
            ("resource", mcp_url),
        ],
    )
    .map_err(|e| e.to_string())?;
    open(url.as_str())?;
    let code = wait_for_code(&listener, &state)?;
    let reply = token_request(
        &http,
        &meta.token,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", &client_id),
            ("code_verifier", &verifier),
        ],
    )?;
    store(&crate::mcp::slug(name), grant_from(&reply, &client_id, &meta.token, None))
}

/// A valid access token for `name`, refreshed if it expired; `None` when never signed in.
/// Every saved access and refresh token, for the audit trace to remove word for word.
pub(crate) fn secrets() -> Vec<String> {
    load().into_values().flat_map(|grant| std::iter::once(grant.access).chain(grant.refresh)).collect()
}

pub fn bearer(name: &str) -> Option<String> {
    let key = crate::mcp::slug(name);
    let grant = load().remove(&key)?;
    if now() < grant.expires_at {
        return Some(grant.access);
    }
    let refresh = grant.refresh.clone()?;
    let http = Client::builder().timeout(Duration::from_secs(30)).build().ok()?;
    let reply = token_request(
        &http,
        &grant.token_endpoint,
        &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &grant.client_id)],
    )
    .ok()?;
    let fresh = grant_from(&reply, &grant.client_id, &grant.token_endpoint, Some(refresh));
    let access = fresh.access.clone();
    store(&key, fresh).ok()?;
    Some(access)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_the_rfc_7636_example() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn the_redirect_must_carry_our_state_and_a_code() {
        let ok = "GET /callback?code=abc%20d&state=s1 HTTP/1.1";
        assert_eq!(parse_callback(ok, "s1").unwrap(), "abc d");
        assert!(parse_callback(ok, "other").unwrap_err().contains("didn't match"));
        assert!(parse_callback("GET /callback?error=access_denied&state=s1 HTTP/1.1", "s1").unwrap_err().contains("access_denied"));
        assert!(parse_callback("GET /callback?state=s1 HTTP/1.1", "s1").unwrap_err().contains("no code"));
    }

    /// A tiny OAuth server: metadata, registration, and a token endpoint that checks PKCE.
    fn fake_oauth_server(challenge_seen: std::sync::Arc<std::sync::Mutex<String>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let root = base.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (mut stream, root, seen) = (stream, root.clone(), challenge_seen.clone());
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let (head, mut body) = loop {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break (String::from_utf8_lossy(&buf[..at]).to_string(), buf[at + 4..].to_vec());
                        }
                        if n == 0 { return; }
                    };
                    let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                    while body.len() < length {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 { break; }
                        body.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(&body).to_string();
                    let line = head.lines().next().unwrap_or_default();
                    let (status, reply) = if line.contains("oauth-authorization-server") {
                        (200, json!({ "authorization_endpoint": format!("{root}/authorize"), "token_endpoint": format!("{root}/token"), "registration_endpoint": format!("{root}/register") }))
                    } else if line.starts_with("POST /register") {
                        let ok = serde_json::from_str::<Value>(&body).map(|v| v["token_endpoint_auth_method"] == "none").unwrap_or(false);
                        (if ok { 201 } else { 400 }, json!({ "client_id": "cid" }))
                    } else if line.starts_with("POST /token") {
                        let form: std::collections::HashMap<String, String> = reqwest::Url::parse(&format!("http://x/?{body}")).unwrap().query_pairs().into_owned().collect();
                        match form.get("grant_type").map(String::as_str) {
                            Some("authorization_code") if form.get("code").map(String::as_str) == Some("thecode")
                                && form.get("client_id").map(String::as_str) == Some("cid")
                                && form.get("code_verifier").is_some_and(|v| challenge(v) == *seen.lock().unwrap()) =>
                                (200, json!({ "access_token": "AT1", "refresh_token": "RT1", "expires_in": 3600 })),
                            Some("refresh_token") if form.get("refresh_token").map(String::as_str) == Some("RT1") => (200, json!({ "access_token": "AT2", "expires_in": 3600 })),
                            _ => (400, json!({ "error": "invalid_grant" })),
                        }
                    } else {
                        (404, json!({}))
                    };
                    let text = reply.to_string();
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
                });
            }
        });
        base
    }

    #[test]
    fn signing_in_and_refreshing_work_against_a_fake_server() {
        let dir = std::env::temp_dir().join(format!("nova-oauth-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        set_dir(dir.clone());
        assert_eq!(DIR.get(), Some(&dir), "no other test may set the data folder");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let base = fake_oauth_server(seen.clone());
        // The "browser": read the authorization URL, then hit the redirect with a code.
        let open = |url: &str| {
            let url = reqwest::Url::parse(url).unwrap();
            let q: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
            assert_eq!(q["code_challenge_method"], "S256");
            assert_eq!(q["client_id"], "cid");
            *seen.lock().unwrap() = q["code_challenge"].clone();
            let back = format!("{}?code=thecode&state={}", q["redirect_uri"], q["state"]);
            std::thread::spawn(move || {
                let _ = reqwest::blocking::get(back);
            });
            Ok(())
        };
        authorize("Fake Server", &format!("{base}/mcp"), &open).unwrap();
        assert_eq!(bearer("Fake Server").as_deref(), Some("AT1"));
        assert_eq!(bearer("Someone Else"), None);
        // Expire the token: the refresh grant must give a new one and keep the refresh token.
        let mut grant = load().remove("fake_server").unwrap();
        grant.expires_at = 0;
        store("fake_server", grant).unwrap();
        assert_eq!(bearer("Fake Server").as_deref(), Some("AT2"));
        assert_eq!(load()["fake_server"].refresh.as_deref(), Some("RT1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_browser_redirect_over_loopback_returns_the_code_and_ignores_favicon() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = std::thread::spawn(move || {
            for path in ["/favicon.ico", "/callback?code=xyz&state=s2"] {
                let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).unwrap();
            }
        });
        assert_eq!(wait_for_code(&listener, "s2").unwrap(), "xyz");
        browser.join().unwrap();
    }
}
