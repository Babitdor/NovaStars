# NovaStars roadmap

Direction notes from the user, kept so they are not lost. Each row says what exists today
(verified in this repo) and what is still missing. Nothing here is committed work: the shipped
scope is snip-to-insight, the selection pill and the bounded watch session.

## Help you write

| Feature | Today | Missing |
| --- | --- | --- |
| Rewrite in place ("shorter", "friendlier", "fix grammar") | `Ctrl+Alt+G` already rewrites a selection or continues at the caret and types the result back with `type_text` (`src-tauri/src/desktop.rs`). | Pill buttons that re-enter the same path, a "shorter"/"friendlier" instruction pair, and an undo guard. |
| Voice typing at the cursor | Shipped: hold `Ctrl+Alt+V` or click the panel mic, Canary 180M Flash transcribes in-process, and the answer stays in the compact cloud. | Insertion at the caret of another app instead of into the panel. |
| Reply helper | Nothing. | Read the on-screen message, draft an answer for approval. |

## Help you learn and do

| Feature | Today | Missing |
| --- | --- | --- |
| Point and ask ("what does this do?") | Alt-hover attaches a window-clipped, point-marked crop and auto-describes it once per hold; **Ctrl+Alt+A** attaches the same crop for a typed question. The vision model reads it, with no OCR in the loop. | A second hotkey that describes without typing while keeping Alt free for menus. |
| Show me where | `propose_mouse` previews and performs one approved click at a time, with a named-control fast path. | Multi-step sequences, and a "next step" that survives a changed screen. |
| Error helper | `watch_process` and the `nova-process` / `nova-desktop-error` channels already deliver messages to the panel. | Recognising a new error window and explaining it on its own. |

## Remembers for you

| Feature | Today | Missing |
| --- | --- | --- |
| Smart clipboard | `clipboard_history` (last 8) plus Alt-scroll browsing ships. | Persistence across restarts and recall by description ("that link from this morning") without a model call. |
| Quick save | Drag and drop attaches text, files and links as context. | Keeping them as notes on disk. |
| Reminders from the screen | Nothing. | Selection to reminder, and a scheduler. |

## Saves clicks

| Feature | Today | Missing |
| --- | --- | --- |
| Custom buttons | Fixed quick actions: Explain, Translate, Fix grammar, Summarize. | User-defined actions with their own prompt. |
| Copy from pictures | **Copy text** is the one explicit OCR utility: it OCRs the display under the pointer and writes the clipboard without a model call. | Region-limited copy when the whole monitor is too much. |

## Stays out of your way

| Feature | Today | Missing |
| --- | --- | --- |
| Hide mode | Fullscreen windows are detected (`follow::fullscreen_on`); the dot is click-through except on hover. | Fading during fast typing, and a rule for games. |
| Privacy switch | Password fields are skipped in every UI Automation path; the watch session is explicit, local-only, capped and shows a badge. | One switch that covers watching, listening and capture, a visible on/off light, and an app deny-list (banking). |

## Shipped: agent, web, and memory

- The companion is an agent: a bounded Rust loop (`src-tauri/src/agent.rs`) with streaming turns,
  tool schemas, per-run web budgets, and the existing **Allow / Don't allow** consent screen.
- `web_search` and `web_fetch` work without keys (`src-tauri/src/web.rs`); DuckDuckGo is primary
  and Bing RSS is the fallback. Fetched pages go through the validated link reader.
- The Second Brain now has durable notes, projects, and commitments (`src-tauri/src/memory.rs`)
  exposed as recall/remember/update tools.
- Recent conversation survives restarts (`src-tauri/src/conversation.rs`), is visible in the
  panel, and can be forgotten in one click.

## Later

- Proactive suggestions built from open commitments and recent work, shown only when the panel is
  opened and never auto-executed.
- Recall by description across older conversation beyond the bounded recent window.

## Ported from the Jarvis reference (2026-11-29)

Re-implemented in Rust/React from the ideas in `reference/jarvis` (AGPL-3.0); no Jarvis code was
copied, so NovaStars keeps its own license.

- **Welcome tour** (`src/Onboarding.tsx`): name → what Nova can do → model → voice → Second Brain
  ("<Name> OS" on the Desktop) → safety → shortcuts → getting to know you → find me. Runs once
  (`settings.onboarded`); General → "Run the welcome tour again".
- **Paged Setup** (`src/Settings.tsx`): Home, Memory, Abilities, Model, Speaking, Listening,
  Shortcuts, General, Second brain, What's new (`src/whatsnew.ts`).
- **Reminders, repeats, snooze, scheduled jobs, morning briefing** (`src-tauri/src/reminders.rs`).
- **Focus mode** with a distraction list (`src-tauri/src/focus.rs`).
- **Skills** from app data and `<brain>/.agents/skills` (`src-tauri/src/skills.rs`).
- **Lite mode**, **cloud → local backup model**, **mic picker**, **Save diagnostics**.

### Ported in the second pass (2026-11-29)

| Jarvis feature | Where it lives |
| --- | --- |
| Wake word ("Hey Nova") | `src/voice.ts` (`listenSegments`) cuts speech segments; `src-tauri/src/wake.rs` transcribes with Canary and matches. Local only, off by default. |
| Live calls (Gemini Live, barge-in) | `src/live.ts`; tool work goes to the full agent through one `nova_agent` function. Ctrl+Alt+L, Esc hangs up. |
| Custom shortcuts | `src-tauri/src/shortcuts.rs`; the hotkey thread re-registers when they change. Shortcuts page records key presses. |
| Keep listening after a reply | `is_speaking` (streamed voice + Windows voice status) gates a hands-free take that closes quietly on silence. |
| Cards: checklists, mind maps, charts, quizzes, tables, notes, 3D; pin, resize, full screen, save as picture | `src-tauri/src/cards.rs` + `src/Card.tsx` (three.js loads only for 3D). Open checklists ride in the prompt. |
| Connections (MCP) | `src-tauri/src/mcp.rs`: stdio and streamable HTTP; read-only tools run freely, others need actions and ask. |
| Subagents / send an agent | `src-tauri/src/agents.rs`: up to 3 background runs, no nesting; report opens as a note card. |
| Skill install from a link | `skills::candidates` / `fetch_skill` through the validated public fetcher; the agent path always asks. |
| Looks and personalities, face follows voice | `LOOKS` / `PERSONALITIES` in `src/Settings.tsx`, `PERSONAS` in `companion.rs`. |
| Sync between computers | `src-tauri/src/sync.rs`: per-PC files in a shared folder, PBKDF2 + AES-256-GCM; reminders (not jobs) and skills. |

### Known ceilings

- Wake word is energy-gated, so a noisy room transcribes more segments (CPU). A VAD model would fix it.
- MCP servers share one lock; a slow tool call delays other servers' calls.
- Sync does not carry edits to an existing reminder's time, or skill deletions — only adds and removals.
- Live calls need a Gemini key and a Live-capable model name (default `gemini-3.8-live`).
