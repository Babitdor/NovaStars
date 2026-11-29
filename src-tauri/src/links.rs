use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

use serde::Serialize;

#[derive(Serialize)]
pub struct Page {
    pub(crate) body: String,
    pub(crate) html: bool,
}

pub(crate) fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !ip.is_multicast()
                && a != 0
                && a < 240
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
                && a != 0x2002
                && a != 0x3fff
        }
    }
}

#[tauri::command]
pub async fn read_link(url: String) -> Result<Page, String> {
    tauri::async_runtime::spawn_blocking(move || fetch(&url))
        .await
        .map_err(|error| error.to_string())?
}

/// The validated fetch shared by the drop-a-link path and the agent's `web_fetch` tool. Scheme,
/// port, DNS, redirect, timeout, and body limits are enforced here, once.
pub(crate) fn fetch(url: &str) -> Result<Page, String> {
    if url.len() > 8192 {
        return Err("The link is too long.".into());
    }
    let url = crate::companion::web_link(url).ok_or("Use an HTTP or HTTPS link.")?;
    let mut url = reqwest::Url::parse(&url).map_err(|error| error.to_string())?;
    let mut loop_count = 0;
    loop {
        let host = url
            .host_str()
            .ok_or("The link has no host.")?
            .trim_matches(['[', ']']);
        let port = url.port_or_known_default().ok_or("Unknown link port.")?;
        if !matches!(port, 80 | 443) {
            return Err("Link previews support ports 80 and 443.".into());
        }
        let addresses: Vec<_> = (host, port)
            .to_socket_addrs()
            .map_err(|_| "Couldn't resolve the link.")?
            .collect();
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|address| !public_address(address.ip()))
        {
            return Err("Link previews require a public destination.".into());
        }
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &addresses)
            .timeout(Duration::from_secs(7))
            .build()
            .map_err(|error| error.to_string())?;
        let response = client
            .get(url.clone())
            .send()
            .map_err(|error| error.to_string())?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) && loop_count < 3 {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|location| location.to_str().ok())
                .ok_or("The link redirected without a destination.")?;
            let next = url.join(location).map_err(|error| error.to_string())?;
            url = reqwest::Url::parse(
                &crate::companion::web_link(next.as_str())
                    .ok_or("The link redirected to an unsupported destination.")?,
            )
            .map_err(|error| error.to_string())?;
            loop_count += 1;
            continue;
        }
        if !response.status().is_success() {
            return Err(format!(
                "The page returned HTTP {}.",
                response.status().as_u16()
            ));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        if !content_type.starts_with("text/") && !content_type.starts_with("application/json") {
            return Err("The link doesn't return readable text.".into());
        }
        let html = content_type.starts_with("text/html");
        let mut bytes = Vec::new();
        response
            .take(256 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        return Ok(Page {
            body: String::from_utf8_lossy(&bytes).into_owned(),
            html,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previews_cannot_connect_to_local_or_reserved_targets() {
        for blocked in [
            "127.0.0.1",
            "10.2.3.4",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fd00::1",
            "2002:7f00:1::",
        ] {
            assert!(!public_address(blocked.parse().unwrap()), "{blocked}");
        }
        assert!(public_address("8.8.8.8".parse().unwrap()));
        assert!(fetch("http://127.0.0.1").is_err());
    }
}
