<p align="center">
  <img src="docs/nova.webp" width="88" alt="NovaStars icon" />
</p>

<h1 align="center">NovaStars</h1>

<p align="center">
  <strong>A local-first Windows companion that lives beside your cursor.</strong><br />
  Ask questions, break down tasks, capture screen context, control the mouse with approval,
  dictate locally, and act on selected text without leaving the app you are working in.
</p>

Built with React, TypeScript, Vite, Tauri 2, and Rust.

## Screenshots

| Companion | Task breakdown |
| --- | --- |
| ![NovaStars companion panel](docs/screenshots/companion.png) | ![NovaStars task panel](docs/screenshots/tasks.png) |

_UI captures use mocked model responses. Native desktop features require an interactive Windows session._

## Companion states

<table>
  <tr>
    <td align="center"><img src="docs/companion/idle.png" width="112" alt="Nova idle" /><br /><sub>Idle</sub></td>
    <td align="center"><img src="docs/companion/thinking.png" width="112" alt="Nova thinking" /><br /><sub>Thinking</sub></td>
    <td align="center"><img src="docs/companion/working.png" width="112" alt="Nova working" /><br /><sub>Working</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/companion/listening.png" width="112" alt="Nova listening" /><br /><sub>Listening</sub></td>
    <td align="center"><img src="docs/companion/happy.png" width="112" alt="Nova happy" /><br /><sub>Happy</sub></td>
    <td align="center"><img src="docs/companion/concerned.png" width="112" alt="Nova concerned" /><br /><sub>Concerned</sub></td>
  </tr>
</table>

## Features

- Local Ollama models with optional OpenAI-compatible cloud routing.
- A bounded Rust agent loop that can search the web, read pages, use your notes, and remember what matters.
- Recent-conversation memory that survives restarts, with one-click **Forget**.
- Screen snips, window and display sharing, OCR, and approval-gated mouse control.
- Selected-text actions, caret suggestions, clipboard history, and local Canary dictation.
- A task board that shows one step at a time, with planning, splitting, focus timers and nudges.

Click the character for the full panel, press **Ctrl+Alt+N** to summon the one-line command pill at the pointer, or press **Esc** to collapse it. The global chords share one pattern: **Ctrl+Alt** plus the action's first letter — **N**ova, **A**sk about the pointer, **S**nip, **V**oice, **G**enerate at the caret.

## Setup

### Requirements

- Windows 10 or 11 (x64)
- Node.js 20.19+ or 22.12+ and npm
- Rust stable toolchain and Visual Studio Build Tools with the **Desktop development with C++** workload
- Microsoft Edge WebView2 runtime
- Ollama for local models, or an OpenAI-compatible endpoint for cloud requests

Clone the repository and start the app:

```powershell
git clone https://github.com/Babitdor/NovaStars.git
cd NovaStars
npm install
npm run tauri dev
```

Start Ollama and download the models you plan to use:

```powershell
ollama pull qwen3.5:0.8b
```

New installations use the same 0.8B Ollama model for text and vision. Existing model choices remain in place. **Setup** lets you pick separate text and vision models, test Ollama, or independently configure and test an OpenAI-compatible cloud endpoint. A cloud model must support image inputs for screenshot questions and mouse previews. If you use environment variables, `NOVA_VISION_MODEL` overrides the local vision model and `NOVA_CLOUD_BASE_URL`, `NOVA_CLOUD_MODEL`, and `NOVA_CLOUD_API_KEY` override the cloud fields.

For push-to-talk, **Setup → Download voice** fetches the int8 [Canary 180M Flash](https://huggingface.co/istupakov/canary-180m-flash-onnx) ONNX export — encoder, decoder and vocabulary, about 203 MB — into the app's data folder and verifies each file against the published SHA-256. Canary runs in-process on CPU through ONNX Runtime, with no separate executable: the first dictation after launch spends a moment loading the model, and later ones reuse it. The export understands English, Spanish, French, German and Portuguese; Nova asks it for English. Point **Setup** at another model folder, or set `NOVA_CANARY_MODEL` in the PowerShell session you launch Nova from, to override the downloaded one:

```powershell
$env:NOVA_CANARY_MODEL = 'C:\models\canary-180m-flash'
npm run tauri dev
```

Nova records while you hold **Ctrl+Alt+V** or the second mouse side button, when Canary is configured. Allow WebView2 access to the microphone when prompted. Alt-hover screen inspection attaches a small crop of the window under the pointer, with the exact point marked, and asks the agent to describe it. It does not run OCR or describe the region as text: the vision model reads the image itself. The automatic description fires once per Alt hold; moving to another spot only replaces the attachment. The explicit **Copy text** and **Snip text** actions still use Windows OCR, with the recognition languages from your Windows language settings.

Read-aloud has three engines under **Setup → Read-aloud voice**: the **System** Windows voice (default), a **Cloud** voice (OpenAI, Gemini or OpenRouter), and a **Local** voice — [Kokoro 82M](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX) running entirely on the machine. The local engine ships as an optional download: the voice section's **Download** fetches the int8 ONNX model and three voice packs (about 94 MB) into the app's data folder, verifies them against the published SHA-256 digests, and fills in the paths. After that it works offline on CPU. Any engine that cannot speak — a missing model, a cloud outage — falls back to the Windows voice with one inline notice, never silence and never two voices. Building Nova from source with the local voice needs no extra tools; if you install CMake, enabling the `g2p-espeak` feature of `kokoro-en` improves pronunciation of unusual names (see `src-tauri/Cargo.toml`).

With **Read replies aloud** on, Nova speaks complete sentences while the answer is still streaming instead of waiting for the whole reply. Code fences, list items and bare URLs are not read aloud. Opening the microphone interrupts speech immediately, and finishing an interrupted answer never starts it again. A quick **Ctrl+Alt+V** tap starts hands-free listening; pause or tap again to send, while holding the chord remains push-to-talk. The transcript's answer appears in the compact cloud instead of opening the panel. Cloud TTS makes one request per spoken sentence, so it can cost more than a single full-reply request.

**Second brain.** Point **Setup → Second brain** at a notes folder (or press **Create starter notes**) and Nova grounds every answer in your own files: the folder layout and your `AGENTS.md` rules ride along with each request, and the model reads — and cites — your notes through file tools while it answers. Reads are always on; writing notes and running commands are opt-in, and every risky step asks first with **Allow / Don't allow**. Two rules are fixed: the `_raw/` evidence folder is never written, and credential files (`.ssh`, `.env`, browser logins, keychains) are never read. Nova never sends your notes anywhere except the model you picked for that request.

**Web search and durable memory.** Conversational main-window replies (Ask, Auto, and Cloud reasoning) run through the agent loop, so Nova can call `web_search` and `web_fetch` without an API key or a configured notes folder. Search is not a default step: Nova searches only when it is unsure or the answer genuinely needs current facts, and answers stable knowledge directly. It fetches a page only to check a source it intends to cite or to read a link you shared. Search uses DuckDuckGo's HTML endpoint with Bing RSS as a fallback; page reads reuse the same validated fetcher as dropped links, which refuses private, loopback, and non-HTTP destinations. Queries go to those search providers, and the visited site receives the ordinary request a browser would send; nothing else leaves the machine. Results and page text are treated as untrusted data, and Nova cites the URLs it used. Each answer is capped at four searches and four page reads.

With a notes folder configured, Nova also gets `recall_memory`, `remember`, and `update_memory`. Durable notes, projects, and commitments live in `_context/agent-memory.json` inside the Second Brain, with bounded fields and atomic writes. Saving or changing a memory is an action: it asks first unless you turned confirmations off, and a corrupt memory file is preserved rather than overwritten.

**Recent conversation.** Nova keeps the last 40 exchanges in its app data folder (not in your notes) and feeds the most recent ones back to the next conversational reply, so it can follow a thread across restarts. Only your request and Nova's final answer are stored — never screenshots, images, clipboard contents, or window titles. The panel shows how many exchanges it remembers with a **Forget** button, and **Setup → Remember recent conversations on this PC** turns the whole feature off. Grammar fixes, translations, summaries, inline caret suggestions, and provider tests stay single-shot and are never remembered.

**On-screen marks and actions.** The agent can also *see and point*: it screenshots the display under the cursor, then draws teal marks — rings, underlines, numbered steps, short labels — straight onto that monitor through an invisible, click-through overlay, and fades them out again. Positions are read from the screenshot as 0-10000 coordinates; there is no OCR interpretation between the image and the mark. With actions allowed, it can click once at a resolved position or type at the focused app's caret — destructive-looking targets always ask first, Nova never clicks into its own windows, and every click re-verifies the screen before the button goes down.

## Desktop controls

| Action | How to use it |
| --- | --- |
| Summon Nova | Press **Ctrl+Alt+N**. The one-line command pill opens at the pointer with its composer focused. |
| Ask about the pointer | Press **Ctrl+Alt+A**. Nova attaches a small crop of the region under the cursor with the exact point marked, opens the panel, and focuses the composer. Type the question and send. |
| Inspect the screen | Hold **Alt** and rest the pointer over the region for half a second. Nova attaches a small crop of that region with the exact point marked and automatically asks the agent to describe it. Moving the pointer while Alt stays down replaces the image without another automatic description; release and hold Alt again to describe a new spot. |
| Snip a screen region | Press **Ctrl+Alt+S**, or click **Snip image** or **Snip text**, then drag a rectangle over the display. **Snip text** transcribes the selection with Windows OCR and attaches that text, so it works with a text-only local model; if OCR finds nothing, it falls back to the pixels. **Snip image** always attaches the pixels. The Cloud tier sends an attached image to the configured provider. Press **Esc** to cancel the selection. |
| Share a window or display | **Share a window** opens the Windows screen picker. **Share this display** selects the monitor under Nova. Nova takes one frame per submitted question. Use **Stop sharing** to clear the source. The explicit **Cloud** tier sends frames to the configured remote provider. |
| Watch for changes | Share a display or window first; **Watch** stays disabled until a source is shared. Watching compares a 96×96 signature every two seconds, waits for the change to settle, then sends the vision model a before/after image pair: previous on the left, current on the right. It notes at most 20 changes, at least five seconds apart, and stops after ten quiet minutes. Collapsing Nova keeps watching; hiding it or **Stop watching** ends the session. |
| Use the mouse | In **Mouse control**, try an exact action such as `click "Save"` while working in the target app. Nova can resolve a unique Windows accessibility control locally. Other requests use vision. Check the target and approve one click or move. **Cancel** or **Esc** discards the preview. |
| Act on selected text | Select text in an app that exposes it through Windows UI Automation. Nova offers relevant actions around the character. Click Nova or press **Esc** to dismiss the menu. |
| Drop context | Drop a UTF-8 text file up to 64 KB, a PNG/JPEG/WebP up to 4 MB, or a public HTTP(S) link. Nova attaches a text excerpt where the page permits it and keeps the URL when a preview fails. |
| Dictate | Hold **Ctrl+Alt+V** or the second mouse side button, speak, and release. Nova transcribes locally and answers in the compact cloud. The panel also has a **mic button**: click it to listen hands-free and click again to send. It includes the marked crop under the pointer when available. |
| Suggest text at the caret | Press **Ctrl+Alt+G** in a supported editable field. Nova streams a continuation, or a rewrite if text is selected. Press **Tab** once the suggestion is ready, or **Esc** to dismiss. The field, caret, and text must still match before Nova inserts it. |
| Browse copied text | **Alt+scroll** over Nova to cycle through the last eight distinct text items copied while Nova was running. Format JSON or extract regex matches, then copy the result for pasting. Clipboard history lives in memory. |
| Watch a process or download | Under **Clipboard & watches**, enter a running process ID or the full path of an active `.crdownload` or `.part` file. Nova badges completion or failure and moves toward the pointer when collapsed. |
| Work through a task | Open **Tasks**. Describe what you are putting off and **Plan it with Nova**, or choose **I'll write the steps** and type them one per line. Nova shows one step at a time with **Done**, **Smaller** (splits that step into 2-3 tinier ones), and **Not now** (parks it at the end of the list); **Help me** hands the step to the companion, **Focus 25 min** starts a focus timer, and **Remind me in 1 h** schedules a nudge. **Show all steps** opens the whole list to tick, rename, add or delete, and **Undo** takes back the last **Done**. Each open task keeps a chip with its count, and finished ones move under **Finished**. Tasks are planned with the same Local / Auto / Cloud model tier as your questions. |
| Choose a model tier | **Local** keeps the request on Ollama. **Cloud** sends the prompt and context to the configured provider. **Auto** can send complex text requests to the cloud. Image requests stay local in Auto mode. |

Desktop selection and caret suggestions depend on accessibility support in the foreground app. Protected fields are excluded. Download watching expects the browser to rename the partial file to its final name, and process watching reports exit status. Actual response speed depends on the model, hardware, and whether the model is already loaded.

Mouse control uses the screenshot-to-action pattern described in the [OpenAI computer-use integration guide](https://developers.openai.com/api/docs/guides/tools-computer-use-integration). A preview expires after 45 seconds. Named controls are rechecked against the accessible identity and geometry before approval executes. Vision targets are checked against their preview pixels and window. Window sharing uses Windows Graphics Capture through the existing Rust bindings and creates a capture session only when Nova needs a frame.

## Optional local perception

- **PaddleOCR mobile.** In a separate Python environment supported by [PaddlePaddle](https://www.paddlepaddle.org.cn/en/install/quick), install CPU PaddlePaddle and PaddleOCR 3.x. Run `python scripts/paddle_mobile.py` and set `NOVA_PADDLE_OCR_URL=http://127.0.0.1:8765` before running the OCR benchmark. It is a local comparison baseline for the Windows engine, not part of the live snip path. Set `NOVA_PADDLE_OCR_FIRST=1` to run it first in the benchmark. The service loads the mobile weights on first setup and accepts PNG captures over loopback.
- **OmniParser.** Follow the [Microsoft OmniParser setup](https://github.com/microsoft/OmniParser) for the MIT V3 detector and compatible caption weights. Run its `omniparserserver.py` on `127.0.0.1:8000` and set `NOVA_OMNIPARSER_URL=http://127.0.0.1:8000` before starting Nova. Unresolved mouse requests can use the detected boxes to constrain vision targets. A service outage leaves the regular screenshot path available. Keep the detector and caption weights local and check their licenses before distributing them.

The character floats when idle, orbits while thinking, pulses while recording, and shows a ring while working. All six companion states are used: **idle** at rest, **thinking** while waiting for an answer, **working** while tools or tasks run, **listening** while recording or ready for input, **happy** after an answer or save, and **concerned** when something fails. It follows with a spring, docks during rapid movement, and lets clicks pass through when the foreground app is fullscreen. **Pin** anchors the collapsed character at the edge, and an open panel stays put. The **Tasks** tab keeps the goal breakdown: a chip per open task, one step on screen, and the rest behind **Show all steps**.

The [sprite sheet](public/nova-emotions.png) and [generation prompt](assets/nova-emotions.prompt.txt) are included in the project. Every companion portrait uses the same **512×512** canvas: the six state images in `docs/companion/`, the coin avatar, and the README icon. The sprite sheet is 1536×1024, exactly six 512×512 cells.

## Checks

```powershell
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --offline --lib
cargo clippy --manifest-path src-tauri/Cargo.toml --offline --all-targets -- -D warnings
python scripts/smoke_companion.py
```

The browser smoke test uses Microsoft Edge and Python Playwright with mocked Tauri IPC. `python scripts/screenshots.py` rebuilds the two README captures from the same mocked frontend, over the shared `docs/screenshots/backdrop.png` backdrop; it needs Pillow. Rust HTTP tests use loopback model servers. Native focus, OCR, microphone, and insertion require an interactive Windows session with compatible apps and models.

The [desktop acceptance checklist](scripts/windows_acceptance.md) covers actual window capture, target validation, web search, memory recall, and OCR comparisons. Live web checks are opt-in:

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --offline --lib web::tests::live -- --ignored --nocapture
```
