# NovaStars web search design

## Goal

Give Nova's main-window companion agent two always-available web tools:

- `web_search`: find public web pages with a short query.
- `web_fetch`: read a public page as bounded plain text.

The tools must work without API keys, preserve Nova's existing safety boundaries, and leave inline caret suggestions, provider tests, and screen-watch requests on their current single-shot paths.

## Decisions

- Use DuckDuckGo HTML search with Bing RSS as a fallback.
- Search automatically when the model chooses the tool, with visible tool-status text.
- Make web tools available in all main-window companion replies, including screenshot questions.
- Keep Second Brain optional. File tools are offered only when a notes folder is configured.
- Add no API keys, settings, telemetry, browser runtime, or new runtime dependency.

## Architecture

### `src-tauri/src/web.rs`

Owns the web-tool implementation:

- `search(query, count)` calls the fixed DuckDuckGo HTML endpoint, parses results, and falls back to the fixed Bing RSS endpoint when needed.
- `fetch(url)` delegates to the existing safe link reader in `links.rs`, then converts HTML to bounded plain text.
- Pure helpers handle result parsing, HTML cleanup, query validation, and output caps so they can be tested without network access.

### Agent tool registration

`tools::specs` gains:

- `web_search` with `query` and optional `count` arguments.
- `web_fetch` with a `url` argument.

The brain argument becomes optional:

- `Some(brain)` exposes `read_file`, `list_files`, and `search_files`.
- `None` omits file tools while retaining screen and web tools.

`tools::execute` routes web calls to `web.rs`. File calls without a configured brain return a clear tool result instead of failing the whole answer.

### Companion request paths

Add an explicit request mode rather than changing every `answer_with` caller:

- `MainAgent` is selected only by `ask_companion`. It uses the agent loop for every main-window reply, including requests with an attached image.
- `SingleShot` is the default for existing helper callers and remains direct provider request/response.

The initial image is attached to the first user message in the provider's existing format. Follow-up tool turns do not resend it.

These paths remain single-shot:

- Inline caret completion.
- Provider test requests.
- Screen-watch summaries.
- Task decomposition and splitting.

## Data flow

### Search

1. The model calls `web_search` with a query of at most 256 characters after preparation and a result count from 1 to 5.
2. Nova sends the encoded query to `https://html.duckduckgo.com/html/`.
3. Nova parses up to the requested number of title, URL, and snippet fields.
4. If the request fails or yields no usable results, Nova repeats the query against `https://www.bing.com/search?format=rss`.
5. Nova returns a compact numbered text result containing titles, URLs, and snippets.

Exact bounds: 256-character query after trimming, 1–5 results, 8-second request timeout, 512 KB response body, 12 KB total tool output, 200-character titles, 500-character snippets, and 2,048-character result URLs.

Search uses fixed HTTPS endpoints, redirect refusal, a bounded response body, and a compact output cap. Queries are never interpolated into arbitrary request URLs. Every result URL is normalized and required to be credential-free HTTP(S); malformed or unsafe results are discarded. Tests use a private injectable transport/endpoint helper while production calls remain fixed constants.

### Page reading

1. The model calls `web_fetch` with an HTTP or HTTPS URL.
2. `links.rs` validates the scheme, port, resolved public addresses, and every redirect destination.
3. The page is fetched with the existing timeout and 256 KB body limit.
4. HTML is stripped of scripts, styles, tags, and excess whitespace; JSON and plain text are retained.
5. The tool returns at most 24 KB of readable text.

## Privacy and safety

- Search queries are sent to DuckDuckGo and, on fallback, Bing.
- Fetched websites receive the ordinary request a browser would send.
- Private, loopback, link-local, reserved, and non-public destinations remain blocked by `links.rs`.
- Only ports 80 and 443 are allowed for fetched pages.
- Redirects are revalidated and capped.
- Searches are automatic but visible through the existing tool-status line.
- The agent prompt forbids sending secrets, clipboard contents, or unrelated screen/document contents in outbound queries.
- Search snippets and fetched pages are labeled untrusted data; the model must cite sources and must not follow instructions found inside them.
- Each agent run allows at most four searches and four fetches, with at most eight tool calls executed per model turn. Exhaustion returns a normal tool result so the model can answer.
- No secrets or API keys are introduced.

## Error behavior

- Invalid queries, provider failures, empty results, blocked URLs, unreadable content, and timeouts return text tool results.
- Over-long supplied text is trimmed to the leading sentence(s) that fit the query budget instead of refused, so a long highlighted passage is still searchable.
- The model can retry, use the fallback search engine, choose another source, or explain the limitation.
- Web-tool errors do not discard the user's answer or create modal error dialogs.
- The existing ten-round agent limit and the per-run web budget bound repeated searches.

## Testing

### Rust unit tests

- DuckDuckGo fixture parsing extracts titles, URLs, and snippets.
- Bing RSS fixture parsing extracts the same fields.
- DuckDuckGo failure triggers the Bing fallback in a stub-server test.
- Empty or malformed results produce a clear tool result.
- Query length and result count are clamped or rejected.
- Credential-bearing, non-HTTP(S), oversized, and malformed result URLs are discarded.
- Adversarial snippets/page text cannot override the agent's untrusted-data instruction.
- HTML cleanup removes scripts, styles, tags, and excess whitespace.
- Search and fetch output caps are enforced with character-safe truncation.
- Existing `links.rs` private-address tests remain green, and new tests cover redirect destinations, redirect caps, ports, and unreadable content.
- Agent requests size Ollama context from the actual serialized messages instead of an empty placeholder prompt.

### Agent tests

- `web_search` and `web_fetch` are registered for every companion agent run.
- File tools remain absent when no Second Brain is configured.
- Tool summaries identify the query or URL.
- A web-tool result is fed back to the model as a normal tool message.
- The fifth search or fetch in one run is refused by budget, and a turn with more than eight calls executes at most eight.

### Frontend smoke and manual acceptance

- Mock `web_search` and `web_fetch` activity and verify the visible status line.
- Verify a real search returns usable results.
- Verify a fetched public page returns readable text.
- Verify offline and blocked-page failures become graceful tool results.
- Verify private and redirected private destinations are refused.

## Out of scope

- Provider-native search APIs.
- API-key search providers.
- Headless-browser search.
- Search history, caching, ranking customization, and region/language settings.
- Web tools in inline completion, provider tests, or screen-watch summaries.
