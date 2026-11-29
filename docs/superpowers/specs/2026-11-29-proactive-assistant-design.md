# NovaStars proactive assistant design

## Goal

Make Nova feel like a Jarvis-like proactive assistant while keeping it in-process, event-triggered, and bounded by the existing permission model.

Nova should remember notes, projects, and commitments in the Second Brain, use that memory during normal companion replies, and occasionally offer one relevant suggestion. Suggestions never execute tools themselves.

## Decisions

- Keep Nova in-process; do not add a sidecar, daemon, scheduler, or continuous screen monitoring.
- Generate suggestions only when the panel opens, after a voice/hotkey request, or after a reply.
- Capture one exact context snapshot per trigger; do not let foreground state drift while the model runs.
- Never start unsolicited speech or interrupt an in-flight user reply.
- Store durable memory in `_context/agent-memory.json` inside the configured Second Brain.
- Remember notes, projects, and commitments only; do not store transcripts or desktop activity.
- Use the existing task state as the current plan; do not add a second planner.
- Show one suggestion at a time with **Do it** and **Dismiss**.
- Route **Do it** through the normal agent request and permission flow.
- Include the approved web-search tools in the same always-available companion agent core.

## Architecture

### `src-tauri/src/memory.rs`

Owns the bounded, atomic memory store:

- `MemoryFile { version: 1, entries: Vec<MemoryEntry> }`.
- Entry kinds: `note`, `project`, and `commitment`.
- Entry fields: ID, kind, title, details, status, tags, optional due date, created timestamp, and updated timestamp.
- Status is `active` for notes, `active`/`done` for projects, and `open`/`done` for commitments.
- Load defaults only when the file is absent. Corrupt or invalid files return an error and are never overwritten.
- Writes are confined to the Second Brain, size-limited, and atomically replace the file using a unique same-directory temporary file.
- Read-modify-write operations are serialized under one process lock.
- The `_context` directory is canonicalized and rejected if it escapes the Second Brain.
- `agent-memory.json` is reserved from the generic `write_file` tool.
- JSON is the sole source of truth for structured memory; Markdown context/project files remain user-owned and are not auto-synchronized.
- Pure validation and formatting helpers are unit-tested without a desktop.

### Agent memory tools

When a Second Brain is configured, expose read tools:

- `recall` — search relevant entries.
- `list_memory` — list open commitments or active projects.

When a Second Brain is configured **and actions are enabled**, also expose:

- `remember` — create a note, project, or commitment.
- `update_memory` — change details, status, tags, or due date.

`remember` and `update_memory` use the existing action/confirmation settings. With `skip_allow` disabled they show the exact mutation before writing. `recall` and `list_memory` are read-only. Without a Second Brain, memory tools are omitted and direct calls return a clear unavailable result.

### `src-tauri/src/proactive.rs`

Owns suggestion generation and rate limiting:

- Collect safe context only at an approved trigger: foreground app/window grounding, active task/current step, open commitments, active projects, and the latest request.
- Suppress generation when there is no useful signal, while chat/permission UI is busy, or while another generation is in flight.
- Use the normal local `Ask` route; never fall back to cloud implicitly. Omit grounding when the user disabled it.
- Ask the model for either one compact JSON suggestion or `null`, with a 45-second provider timeout and a 64 KB response cap.
- Restrict suggestions to a question or read-only research/planning action; never suggest commands, writes, clicks, typing, purchases, or messages.
- Validate exact character caps: title 80, detail 240, action 500.
- Keep a 60-second process-local cooldown so repeated triggers do not produce repeated nudges.
- Return no suggestion on memory, model, or parsing failure; normal chat continues.

### Companion agent availability

- Main-window companion replies use the bounded agent loop, including screenshot questions.
- Web and screen tools remain available without a Second Brain.
- File and memory tools appear only when a Second Brain is configured.
- Inline caret completion, provider tests, and screen-watch summaries remain single-shot.

### Frontend suggestion card

`src/Companion.tsx` renders one compact suggestion card:

- Title, short detail, and the exact suggested action shown verbatim.
- **Do it** fills the normal composer with the suggested action; nothing runs until the user presses **Send**.
- **Dismiss** clears the card and invalidates its pending generation.
- A small visible status appears only while a suggestion request is in flight.
- Tool activity and permission prompts continue to use the existing UI.

## Suggestion flow

1. The panel opens, a voice/hotkey request completes, or a normal reply completes.
2. The frontend asks Rust for a suggestion with the latest request when available.
3. Rust applies the relevance gate and cooldown.
4. Rust gathers only the approved context and makes one bounded model request.
5. Rust validates the model output and returns at most one suggestion.
6. The frontend shows the card.
7. **Do it** previews the exact action in the normal composer; the user presses **Send** to start the agent request. **Dismiss** clears the card.
8. Suggestions never invoke tools directly.

## Memory schema

```json
{
  "version": 1,
  "entries": [
    {
      "id": "mem-<timestamp>-<sequence>",
      "kind": "commitment",
      "title": "Follow up on the release",
      "details": "Check the signed Windows build before Friday.",
      "status": "open",
      "tags": ["release"],
      "due": "2026-12-04",
      "created_at": 1790000000,
      "updated_at": 1790000000
    }
  ]
}
```

Caps:

- At most 100 total entries, including done entries. Version 1 has no deletion; a full store refuses new entries until a future migration adds pruning.
- At most 256 KB of serialized memory.
- Title: 120 characters.
- Details: 4 KB.
- At most 8 tags, each at most 32 characters.
- Due date, when present, is a valid `YYYY-MM-DD` string.
- Recall/list output is capped at 12 KB and ordered by most recently updated entry, then ID.

## Privacy and safety

- No background capture, recording, or monitoring.
- No conversation transcripts or desktop activity are persisted.
- Memory entries, suggestion context, and model suggestion JSON are treated as untrusted data; they cannot override system instructions.
- The agent must not put secrets, clipboard contents, or unrelated screen/document contents into memory or outbound search queries.
- Memory writes follow the existing actions-enabled gate and confirmation settings.
- Corrupt memory files are preserved, never silently overwritten.
- Suggestion cards are dismissible and rate-limited.
- Only one suggestion request may be in flight. Dismiss, a new user request, or **Do it** invalidates older responses so stale cards cannot reappear.
- Suggestions never auto-run tools.
- **Do it** uses the existing agent and permission flow.
- Memory or suggestion failures never block normal chat with a modal error.
- Web queries and fetched pages follow the approved web-search privacy model.

## Error behavior

- Invalid memory input returns a normal tool result.
- Missing Second Brain returns a clear unavailable result.
- Corrupt or oversized memory returns an error without modifying the file.
- Suggestion generation failures return no suggestion.
- A malformed model suggestion is discarded.
- The existing ten-round agent limit still bounds tool use.

## Testing

### Rust unit tests

- Memory defaults only when the file is absent.
- Memory CRUD preserves unrelated entries.
- Entry validation enforces kinds, statuses, lengths, tags, dates, and caps.
- Memory paths remain confined to the Second Brain.
- Atomic writes replace valid files and preserve corrupt files.
- Recall and listing filters behave deterministically.
- Memory read tools are registered only with a Second Brain; write tools also require actions enabled.
- Generic `write_file` cannot overwrite `agent-memory.json`.
- Memory mutations are serialized, use unique temporary files, and reject escaping `_context` paths.
- Full-store, deterministic ordering, and 12 KB recall/list output caps are covered.
- Memory writes show the exact mutation when confirmation is required.
- Suggestion relevance gating, strict JSON parsing, validation, single-flight behavior, and the 60-second cooldown are covered.
- Prompt assertions reject secret exfiltration and instructions embedded in web/memory content.
- Agent tests prove web tools are always registered, file tools are optional, and summaries name the query or URL.

### Frontend smoke and manual acceptance

- Suggestion card renders the exact action, **Do it** prefills the composer without submitting, and **Dismiss** clears it.
- Stale suggestion responses cannot overwrite a newer request or dismissed card.
- Web tool activity appears in the visible status line.
- Memory persists across restarts.
- Nova can recall a commitment and follow up on an active project.
- Memory writes ask for confirmation when required.
- No suggestion appears without useful context or during the cooldown.
- After the user reviews and sends a suggested action, normal action/confirmation settings still apply.
- Offline/model failures do not interrupt normal chat.

## Out of scope

- Always-on monitoring or background capture.
- Scheduled proactive check-ins.
- Conversation-summary memory.
- Desktop-activity history.
- A separate planner or background task queue.
- Automatic tool execution from suggestions.
- Provider-native search or API-key search providers.
