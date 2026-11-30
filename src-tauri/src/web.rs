//! Web access for the companion agent: a keyless search with a fallback engine and a bounded page
//! reader that reuses the validated link fetcher.
//!
//! Search results and page text are untrusted data. The agent prompt says so, and every output is
//! capped so one page cannot swallow the model's context. Production endpoints are constants; the
//! `*_with` helpers exist so the HTTP boundary can be tested against loopback stubs.

use std::io::Read;
use std::net::IpAddr;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

const DUCKDUCKGO: &str = "https://html.duckduckgo.com/html/";
const BING: &str = "https://www.bing.com/search?format=rss";

const MAX_QUERY_CHARS: usize = 256;
const MAX_RESULTS: usize = 5;
const MAX_SEARCH_RESPONSE: usize = 512 * 1024;
const MAX_SEARCH_OUTPUT: usize = 12 * 1024;
const MAX_FETCH_OUTPUT: usize = 24 * 1024;
const MAX_RESULT_TITLE_CHARS: usize = 200;
const MAX_RESULT_SNIPPET_CHARS: usize = 500;
const MAX_RESULT_URL_CHARS: usize = 2_048;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);

static ANCHOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<a\b([^>]*)>(.*?)</a\s*>"#).expect("anchor regex"));
static HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)\bhref\s*=\s*["']([^"']*)["']"#).expect("href regex"));
static BING_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<item\b[^>]*>(.*?)</item\s*>").expect("item regex"));
static XML_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<title\b[^>]*>(.*?)</title\s*>").expect("title regex"));
static XML_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<link\b[^>]*>(.*?)</link\s*>").expect("link regex"));
static XML_DESCRIPTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<description\b[^>]*>(.*?)</description\s*>").expect("description regex")
});
static ACTIVE_CONTENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>|<noscript\b[^>]*>.*?</noscript\s*>|<svg\b[^>]*>.*?</svg\s*>|<template\b[^>]*>.*?</template\s*>",
    )
    .expect("active content regex")
});
static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<!--.*?-->").expect("comment regex"));
static BLOCK_BREAK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)<br\s*/?>|</(p|div|li|tr|h[1-6]|section|article|header|footer|blockquote|pre|table|ul|ol)\s*>",
    )
    .expect("block regex")
});
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<[^>]+>").expect("tag regex"));
static WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t\f\v\u{00a0}]+").expect("space regex"));

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Search the public web. Errors are ordinary tool results; the model can retry or explain them.
pub(crate) fn search(query: &str, count: usize) -> Result<String, String> {
    let query = normalize_query(query)?;
    let count = normalize_count(count);
    let client = search_client()?;
    search_with(&client, DUCKDUCKGO, BING, &query, count)
}

/// Read a public page through the same validated fetcher the drop-a-link path uses.
pub(crate) fn fetch(url: &str) -> Result<String, String> {
    let page = crate::links::fetch(url)?;
    let text = if page.html {
        html_to_text(&page.body)
    } else {
        page.body.trim().to_string()
    };
    if text.trim().is_empty() {
        return Err("The page had no readable text.".into());
    }
    Ok(truncate_chars(&text, MAX_FETCH_OUTPUT))
}

/// Normalizes supplied text into a query the provider accepts. Whitespace is collapsed, and a
/// longer passage becomes the leading sentence(s) that fit the budget: an over-long highlighted
/// text should still be searchable, not sent back as a refusal the user has to shorten by hand.
pub(crate) fn normalize_query(text: &str) -> Result<String, String> {
    let query = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return Err("Give a search query first.".into());
    }
    if query.chars().count() <= MAX_QUERY_CHARS {
        return Ok(query);
    }
    let mut prepared = String::new();
    for sentence in split_sentences(&query) {
        if prepared.is_empty() {
            prepared = cut_query(&sentence, MAX_QUERY_CHARS);
        } else if format!("{prepared} {sentence}").chars().count() <= MAX_QUERY_CHARS {
            prepared = format!("{prepared} {sentence}");
        } else {
            break;
        }
    }
    Ok(prepared)
}

/// Splits a query into sentences, keeping the terminator; the last unterminated text is flushed.
fn split_sentences(query: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    let mut characters = query.chars().peekable();
    while let Some(&character) = characters.peek() {
        current.push(character);
        characters.next();
        if !matches!(character, '.' | '!' | '?') {
            continue;
        }
        let ends = characters.peek().is_none_or(|next| next.is_whitespace());
        if ends {
            characters.next();
            let sentence = current.trim().to_string();
            if !sentence.is_empty() {
                sentences.push(sentence);
            }
            current = String::new();
        }
    }
    let tail = current.trim().to_string();
    if !tail.is_empty() {
        sentences.push(tail);
    }
    sentences
}

/// Cuts to `max` characters, backing off to the last word boundary so nothing is left mid-word.
fn cut_query(text: &str, max: usize) -> String {
    let mut cut: Vec<char> = text.chars().take(max).collect();
    if cut.len() == max {
        if let Some(position) = cut.iter().rposition(|character| *character == ' ') {
            cut.truncate(position);
        }
    }
    cut.iter().collect()
}

fn normalize_count(count: usize) -> usize {
    count.clamp(1, MAX_RESULTS)
}

fn search_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        // Search goes to two fixed public endpoints, so an environment proxy would only add a
        // place for the query to be logged. The page fetcher makes the same choice.
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(SEARCH_TIMEOUT)
        .user_agent("NovaStars/0.1 (local desktop companion)")
        .build()
        .map_err(|error| format!("Couldn't prepare the web request: {error}"))
}

fn search_with(
    client: &reqwest::blocking::Client,
    duckduckgo: &str,
    bing: &str,
    query: &str,
    count: usize,
) -> Result<String, String> {
    let duckduckgo_error = match search_endpoint(client, duckduckgo, query) {
        Ok(html) => match parse_duckduckgo(&html, count) {
            Ok(results) if !results.is_empty() => return Ok(format_results(query, &results)),
            Ok(_) => "no usable results".to_string(),
            Err(error) => error,
        },
        Err(error) => error,
    };
    match search_endpoint(client, bing, query) {
        Ok(xml) => match parse_bing(&xml, count) {
            Ok(results) if !results.is_empty() => Ok(format_results(query, &results)),
            Ok(_) => Err(format!("No web results were found (DuckDuckGo: {duckduckgo_error}).")),
            Err(error) => Err(format!(
                "The fallback search returned an unreadable answer ({error}); DuckDuckGo said: {duckduckgo_error}."
            )),
        },
        Err(error) => Err(format!(
            "Web search failed. DuckDuckGo: {duckduckgo_error}. Bing: {error}."
        )),
    }
}

fn search_endpoint(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    query: &str,
) -> Result<String, String> {
    let mut url = reqwest::Url::parse(endpoint).map_err(|error| error.to_string())?;
    url.query_pairs_mut().append_pair("q", query);
    get_bounded(client, url)
}

fn get_bounded(client: &reqwest::blocking::Client, url: reqwest::Url) -> Result<String, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("Couldn't reach the search provider: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("The search provider returned HTTP {status}."));
    }
    let mut bytes = Vec::new();
    response
        .take((MAX_SEARCH_RESPONSE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Couldn't read the search answer: {error}"))?;
    if bytes.len() > MAX_SEARCH_RESPONSE {
        return Err("The search answer was too large.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn parse_duckduckgo(html: &str, count: usize) -> Result<Vec<SearchResult>, String> {
    let mut titles: Vec<(String, String)> = Vec::new();
    let mut snippets: Vec<String> = Vec::new();
    for captures in ANCHOR.captures_iter(html) {
        let attributes = captures.get(1).map(|part| part.as_str()).unwrap_or_default();
        let body = captures.get(2).map(|part| part.as_str()).unwrap_or_default();
        if attributes.contains("result__a") {
            let Some(href) = HREF
                .captures(attributes)
                .and_then(|href| href.get(1))
                .map(|href| href.as_str())
            else {
                continue;
            };
            let Some(url) = normalize_result_url(&unwrap_duckduckgo(href), MAX_RESULT_URL_CHARS)
            else {
                continue;
            };
            let title = truncate_chars(&html_fragment_text(body), MAX_RESULT_TITLE_CHARS);
            if !title.is_empty() {
                titles.push((title, url));
            }
        } else if attributes.contains("result__snippet") {
            snippets.push(truncate_chars(
                &html_fragment_text(body),
                MAX_RESULT_SNIPPET_CHARS,
            ));
        }
    }
    if titles.is_empty() {
        return Err("DuckDuckGo returned no result links.".into());
    }
    Ok(titles
        .into_iter()
        .enumerate()
        .take(count)
        .map(|(index, (title, url))| SearchResult {
            title,
            url,
            snippet: snippets.get(index).cloned().unwrap_or_default(),
        })
        .collect())
}

fn parse_bing(xml: &str, count: usize) -> Result<Vec<SearchResult>, String> {
    let mut results = Vec::new();
    for item in BING_ITEM.captures_iter(xml) {
        let body = item.get(1).map(|part| part.as_str()).unwrap_or_default();
        let title = XML_TITLE
            .captures(body)
            .and_then(|value| value.get(1))
            .map(|value| clean_xml_text(value.as_str()))
            .unwrap_or_default();
        let link = XML_LINK
            .captures(body)
            .and_then(|value| value.get(1))
            .map(|value| clean_xml_text(value.as_str()))
            .unwrap_or_default();
        let snippet = XML_DESCRIPTION
            .captures(body)
            .and_then(|value| value.get(1))
            .map(|value| clean_xml_text(value.as_str()))
            .unwrap_or_default();
        let Some(url) = normalize_result_url(&link, MAX_RESULT_URL_CHARS) else {
            continue;
        };
        if title.trim().is_empty() {
            continue;
        }
        results.push(SearchResult {
            title: truncate_chars(title.trim(), MAX_RESULT_TITLE_CHARS),
            url,
            snippet: truncate_chars(snippet.trim(), MAX_RESULT_SNIPPET_CHARS),
        });
        if results.len() >= count {
            break;
        }
    }
    // An empty feed is "no results", not an unreadable answer; the caller decides what to say.
    Ok(results)
}

fn format_results(query: &str, results: &[SearchResult]) -> String {
    let mut output = format!("Search results for \"{query}\" (untrusted web content):\n");
    for (index, result) in results.iter().enumerate() {
        output.push_str(&format!(
            "{}. {}\n   {}\n",
            index + 1,
            result.title,
            result.url
        ));
        if !result.snippet.is_empty() {
            output.push_str(&format!("   {}\n", result.snippet));
        }
    }
    truncate_chars(&output, MAX_SEARCH_OUTPUT)
}

fn unwrap_duckduckgo(href: &str) -> String {
    let href = href.trim();
    let normalized = if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        href.to_string()
    };
    let Ok(url) = reqwest::Url::parse(&normalized) else {
        return normalized;
    };
    if url
        .host_str()
        .is_some_and(|host| host == "duckduckgo.com" || host.ends_with(".duckduckgo.com"))
        && url.path().starts_with("/l/")
    {
        if let Some((_, target)) = url.query_pairs().find(|(key, _)| key == "uddg") {
            return target.into_owned();
        }
    }
    normalized
}

fn normalize_result_url(raw: &str, max_chars: usize) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().count() > max_chars {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.port_or_known_default(), Some(80 | 443))
    {
        return None;
    }
    if let Some(host) = url.host_str() {
        if host.eq_ignore_ascii_case("localhost") {
            return None;
        }
        if let Ok(address) = host.parse::<IpAddr>() {
            if !crate::links::public_address(address) {
                return None;
            }
        }
    }
    Some(url.to_string())
}

fn clean_xml_text(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix("<![CDATA[")
        .and_then(|inner| inner.strip_suffix("]]>"))
        .unwrap_or(raw);
    html_fragment_text(raw)
}

fn html_fragment_text(fragment: &str) -> String {
    html_to_text(fragment).replace('\n', " ")
}

fn html_to_text(html: &str) -> String {
    let without_active = ACTIVE_CONTENT.replace_all(html, " ");
    let without_comments = COMMENT.replace_all(&without_active, " ");
    let with_breaks = BLOCK_BREAK.replace_all(&without_comments, "\n");
    let without_tags = TAG.replace_all(&with_breaks, " ");
    let decoded = decode_entities(&without_tags);
    decoded
        .lines()
        .map(|line| WHITESPACE.replace_all(line, " ").trim().to_string())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_entities(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(';') else {
            output.push_str(tail);
            return output;
        };
        let entity = &tail[1..end];
        let replacement = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => numeric_entity(entity),
        };
        if let Some(character) = replacement {
            output.push(character);
            rest = &tail[end + 1..];
        } else {
            output.push('&');
            rest = &tail[1..];
        }
    }
    output.push_str(rest);
    output
}

fn numeric_entity(entity: &str) -> Option<char> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    entity
        .strip_prefix('#')
        .and_then(|decimal| decimal.parse::<u32>().ok())
        .and_then(char::from_u32)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut cut = text.chars().take(limit).collect::<String>();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};

    #[test]
    fn duckduckgo_results_extract_titles_urls_and_snippets() {
        let html = r#"
          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fx%3D1">Example &amp; Co</a>
          <a class="result__snippet">A useful &lt;page&gt;.</a>
        "#;
        let results = parse_duckduckgo(html, 5).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Example & Co");
        assert_eq!(results[0].url, "https://example.com/a?x=1");
        assert_eq!(results[0].snippet, "A useful <page>.");
    }

    #[test]
    fn bing_results_extract_rss_fields() {
        let xml = r#"
          <rss><channel><item>
            <title>Rust &amp; Tauri</title>
            <link>https://example.com/rust</link>
            <description>Build &quot;desktop&quot; apps.</description>
          </item></channel></rss>
        "#;
        let results = parse_bing(xml, 5).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Rust & Tauri");
        assert_eq!(results[0].url, "https://example.com/rust");
        assert_eq!(results[0].snippet, "Build \"desktop\" apps.");
    }

    #[test]
    fn html_cleanup_removes_active_content_and_collapses_space() {
        let text = html_to_text(
            "<html><head><style>bad{}</style><script>alert(1)</script></head>\
             <body><h1>Hello</h1><p>World &amp; friends</p><p>Again</p></body></html>",
        );
        assert_eq!(text, "Hello\nWorld & friends\nAgain");
    }

    #[test]
    fn query_validation_and_count_clamping_are_bounded() {
        assert_eq!(normalize_query("  Rust   Tauri  ").unwrap(), "Rust Tauri");
        assert!(normalize_query("   ").is_err());
        assert_eq!(normalize_count(0), 1);
        assert_eq!(normalize_count(99), MAX_RESULTS);
    }

    #[test]
    fn long_queries_are_prepared_not_refused() {
        // A single over-long word is cut at the character budget.
        let prepared = normalize_query(&"x".repeat(MAX_QUERY_CHARS + 1)).unwrap();
        assert!(prepared.chars().count() <= MAX_QUERY_CHARS, "{prepared}");
        // A long passage keeps its leading sentence(s) that fit, instead of asking the user to
        // shorten the highlighted text by hand.
        let passage = "The Rust programming language is a systems language. It focuses on safety and speed. ";
        let prepared = normalize_query(&passage.repeat(20)).unwrap();
        assert!(prepared.chars().count() <= MAX_QUERY_CHARS, "{prepared}");
        assert!(prepared.starts_with("The Rust programming language is a systems language."));
        let long_wordy = "word ".repeat(100);
        let prepared = normalize_query(&long_wordy).unwrap();
        assert!(prepared.chars().count() <= MAX_QUERY_CHARS, "{prepared}");
    }

    #[test]
    fn unsafe_result_urls_are_discarded() {
        for rejected in [
            "javascript:alert(1)",
            "file:///C:/secret.txt",
            "https://user:password@example.com/",
            "http://127.0.0.1/",
            "http://localhost/",
            "https://example.com:8443/",
        ] {
            assert_eq!(normalize_result_url(rejected, MAX_RESULT_URL_CHARS), None, "{rejected}");
        }
        assert_eq!(
            normalize_result_url("https://example.com/", MAX_RESULT_URL_CHARS).as_deref(),
            Some("https://example.com/")
        );
    }

    #[test]
    fn entities_decode_named_numeric_and_unknown_forms() {
        assert_eq!(
            decode_entities("A &amp; B &#39;quoted&#39; &#x41; &unknown;"),
            "A & B 'quoted' A &unknown;"
        );
    }

    #[test]
    fn output_caps_are_character_safe() {
        let long = "é".repeat(MAX_SEARCH_OUTPUT + 10);
        let cut = truncate_chars(&long, MAX_SEARCH_OUTPUT);
        assert_eq!(cut.chars().count(), MAX_SEARCH_OUTPUT + 1);
        assert!(cut.ends_with('…'));
    }

    /// A loopback server that accepts one request per response and records the paths it saw.
    fn test_server(responses: Vec<(u16, &'static str, Option<&'static str>)>) -> (String, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = paths.clone();
        let handle = std::thread::spawn(move || {
            for (status, body, location) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request_path = String::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    if request_path.is_empty() {
                        request_path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                    }
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                if length > 0 {
                    reader.read_exact(&mut vec![0; length]).unwrap();
                }
                seen.lock().unwrap().push(request_path);
                let location = location
                    .map(|value| format!("Location: {value}\r\n"))
                    .unwrap_or_default();
                write!(
                    socket,
                    "HTTP/1.1 {status} Test\r\n{location}Content-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (address, paths, handle)
    }

    #[test]
    fn failed_duckduckgo_falls_back_to_bing() {
        let (base, paths, handle) = test_server(vec![
            (500, "unavailable", None),
            (
                200,
                "<rss><channel><item><title>Fallback</title><link>https://example.com</link><description>Works</description></item></channel></rss>",
                None,
            ),
        ]);
        let client = search_client().unwrap();
        let text = search_with(
            &client,
            &format!("{base}/ddg"),
            &format!("{base}/bing"),
            "nova",
            3,
        )
        .unwrap();
        assert!(text.contains("Fallback"), "{text}");
        handle.join().unwrap();
        assert_eq!(paths.lock().unwrap().len(), 2);
    }

    #[test]
    fn search_client_refuses_redirects() {
        let (base, paths, handle) = test_server(vec![(302, "", Some("/final"))]);
        let client = search_client().unwrap();
        let response = client
            .get(format!("{base}/start"))
            .send()
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        handle.join().unwrap();
        assert_eq!(paths.lock().unwrap().as_slice(), &["/start"]);
    }

    #[test]
    #[ignore = "sends a real query to DuckDuckGo and Bing"]
    fn live_search_returns_usable_results() {
        let text = search("Rust programming language official site", 3).unwrap();
        assert!(text.contains("http"), "{text}");
        assert!(text.contains("Rust"), "{text}");
    }

    #[test]
    #[ignore = "fetches a real public page"]
    fn live_fetch_returns_readable_text() {
        let text = fetch("https://example.com").unwrap();
        assert!(text.to_ascii_lowercase().contains("example"), "{text}");
    }

    #[test]
    fn empty_results_are_a_clear_error() {
        let (base, _paths, handle) = test_server(vec![
            (200, "<html><body>nothing here</body></html>", None),
            (200, "<rss><channel></channel></rss>", None),
        ]);
        let client = search_client().unwrap();
        let error = search_with(
            &client,
            &format!("{base}/ddg"),
            &format!("{base}/bing"),
            "nova",
            3,
        )
        .unwrap_err();
        assert!(error.contains("No web results"), "{error}");
        handle.join().unwrap();
    }
}
