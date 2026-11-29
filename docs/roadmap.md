# NovaStars roadmap

Direction notes from the user, kept so they are not lost. Each row says what exists today
(verified in this repo) and what is still missing. Nothing here is committed work: the shipped
scope is snip-to-insight, the selection pill and the bounded watch session.

## Help you write

| Feature | Today | Missing |
| --- | --- | --- |
| Rewrite in place ("shorter", "friendlier", "fix grammar") | `Ctrl+Alt+G` already rewrites a selection or continues at the caret and types the result back with `type_text` (`src-tauri/src/desktop.rs`). | Pill buttons that re-enter the same path, a "shorter"/"friendlier" instruction pair, and an undo guard. |
| Voice typing at the cursor | Shipped: hold `Ctrl+Alt+V`, whisper.cpp transcribes, `transcribe_voice` returns clean text. | Insertion at the caret of another app instead of into the panel. |
| Reply helper | Nothing. | Read the on-screen message, draft an answer for approval. |

## Help you learn and do

| Feature | Today | Missing |
| --- | --- | --- |
| Point and ask ("what does this do?") | Alt-hover inspection (`inspect` + Windows OCR) ships. | A hotkey form of the same question answered in the panel. |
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
| Copy from pictures | Windows OCR runs for Alt-hover inspection. | A "copy text from this image" command that writes the clipboard. |

## Stays out of your way

| Feature | Today | Missing |
| --- | --- | --- |
| Hide mode | Fullscreen windows are detected (`follow::fullscreen_on`); the dot is click-through except on hover. | Fading during fast typing, and a rule for games. |
| Privacy switch | Password fields are skipped in every UI Automation path; the watch session is explicit, local-only, capped and shows a badge. | One switch that covers watching, listening and capture, a visible on/off light, and an app deny-list (banking). |

## Later

- Turn the companion into an agent with search tools on a lightweight agent framework, local model
  first and an OpenAI-compatible endpoint as the alternative. That is a separate design: tool
  permissions, a budget counter and a consent screen come before any tool runs.
