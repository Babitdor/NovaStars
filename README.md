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
- Screen snips, window and display sharing, OCR, and approval-gated mouse control.
- Selected-text actions, caret suggestions, clipboard history, and local Whisper dictation.
- Task decomposition, process and download watches, and a compact command palette.

Click the character for the full panel, press **Ctrl+Alt+Space** for the one-line command pill, or press **Esc** to collapse it.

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

For push-to-talk, install [whisper.cpp](https://github.com/ggml-org/whisper.cpp), download a quantized model such as `tiny.en-q5_1` for English or `tiny-q5_1` for other languages, and enter the model and executable paths in **Setup**. Nova finds `whisper-cli.exe` on `PATH` or in the usual build folders and picks the smallest quantized `ggml-*.bin` model it can see, so **Setup** is only needed to override that choice. When neither is installed, **Setup → Download voice** fetches the x64 whisper.cpp build and `ggml-tiny.en.bin` (74 MB) into the app's data folder and fills in both paths. Whisper runs locally with two CPU threads. You can also set the paths in the PowerShell session you launch Nova from:

```powershell
$env:NOVA_WHISPER_CLI = 'C:\whisper\whisper-cli.exe'
$env:NOVA_WHISPER_MODEL = 'C:\whisper\models\ggml-tiny.en-q5_1.bin'
npm run tauri dev
```

Nova records while you hold **Ctrl+Alt+V** or the second mouse side button, when Whisper is configured. Allow WebView2 access to the microphone when prompted. Alt-hover screen inspection uses Windows OCR with the installed recognition languages in your Windows language settings.

Read-aloud has three engines under **Setup → Read-aloud voice**: the **System** Windows voice (default), a **Cloud** voice (OpenAI, Gemini or OpenRouter), and a **Local** voice — [Kokoro 82M](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX) running entirely on the machine. The local engine ships as an optional download: the voice section's **Download** fetches the int8 ONNX model and three voice packs (about 94 MB) into the app's data folder, verifies them against the published SHA-256 digests, and fills in the paths. After that it works offline on CPU. Any engine that cannot speak — a missing model, a cloud outage — falls back to the Windows voice with one inline notice, never silence and never two voices. Building Nova from source with the local voice needs no extra tools; if you install CMake, enabling the `g2p-espeak` feature of `kokoro-en` improves pronunciation of unusual names (see `src-tauri/Cargo.toml`).

With **Read replies aloud** on, Nova speaks complete sentences while the answer is still streaming instead of waiting for the whole reply. Code fences, list items and bare URLs are not read aloud. Opening the microphone interrupts speech immediately, and finishing an interrupted answer never starts it again. A quick **Ctrl+Alt+V** tap starts hands-free listening; pause or tap again to send, while holding the chord remains push-to-talk. Cloud TTS makes one request per spoken sentence, so it can cost more than a single full-reply request.

**Second brain.** Point **Setup → Second brain** at a notes folder (or press **Create starter notes**) and Nova grounds every answer in your own files: the folder layout and your `AGENTS.md` rules ride along with each request, and the model reads — and cites — your notes through file tools while it answers. Reads are always on; writing notes and running commands are opt-in, and every risky step asks first with **Allow / Don't allow**. Two rules are fixed: the `_raw/` evidence folder is never written, and credential files (`.ssh`, `.env`, browser logins, keychains) are never read. Nova never sends your notes anywhere except the model you picked for that request.

**On-screen marks and actions.** The agent can also *see and point*: it screenshots the display under the cursor, then draws teal marks — rings, underlines, numbered steps, short labels — straight onto that monitor through an invisible, click-through overlay, and fades them out again. Positions are grounded two ways: 0-10000 coordinates inside the screenshot it took, or `find` text that is located by screen OCR at draw time. With actions allowed, it can click once at a resolved position or type at the focused app's caret — destructive-looking targets always ask first, Nova never clicks into its own windows, and every click re-verifies the screen before the button goes down.

## Desktop controls

| Action | How to use it |
| --- | --- |
| Inspect the screen | Hold **Alt** and rest the pointer over the region for half a second. Nova opens with the OCR text attached for review. |
| Snip a screen region | Click **Snip image** or **Snip text**, then drag a rectangle over the display. Both attach the selected pixels for the vision model; **Snip text** only labels them as text. A text snip therefore needs a vision model, and the Cloud tier sends the crop to the configured provider. Press **Esc** to cancel the selection. |
| Share a window or display | **Share a window** opens the Windows screen picker. **Share this display** selects the monitor under Nova. Nova takes one frame per submitted question. Use **Stop sharing** to clear the source. The explicit **Cloud** tier sends frames to the configured remote provider. |
| Use the mouse | In **Mouse control**, try an exact action such as `click "Save"` while working in the target app. Nova can resolve a unique Windows accessibility control locally. Other requests use vision. Check the target and approve one click or move. **Cancel** or **Esc** discards the preview. |
| Act on selected text | Select text in an app that exposes it through Windows UI Automation. Nova offers relevant actions around the character. Click Nova or press **Esc** to dismiss the menu. |
| Drop context | Drop a UTF-8 text file up to 64 KB, a PNG/JPEG/WebP up to 4 MB, or a public HTTP(S) link. Nova attaches a text excerpt where the page permits it and keeps the URL when a preview fails. |
| Dictate | Hold **Ctrl+Alt+V** or the second mouse side button, speak, and release. Nova transcribes locally and streams a local answer. It includes screen OCR from the pointed region when available. |
| Suggest text at the caret | Press **Ctrl+Alt+G** in a supported editable field. Nova streams a continuation, or a rewrite if text is selected. Press **Tab** once the suggestion is ready, or **Esc** to dismiss. The field, caret, and text must still match before Nova inserts it. |
| Browse copied text | **Alt+scroll** over Nova to cycle through the last eight distinct text items copied while Nova was running. Format JSON or extract regex matches, then copy the result for pasting. Clipboard history lives in memory. |
| Watch a process or download | Under **Clipboard & watches**, enter a running process ID or the full path of an active `.crdownload` or `.part` file. Nova badges completion or failure and moves toward the pointer when collapsed. |
| Choose a model tier | **Local** keeps the request on Ollama. **Cloud** sends the prompt and context to the configured provider. **Auto** can send complex text requests to the cloud. Image requests stay local in Auto mode. |

Desktop selection and caret suggestions depend on accessibility support in the foreground app. Protected fields are excluded. Download watching expects the browser to rename the partial file to its final name, and process watching reports exit status. Actual response speed depends on the model, hardware, and whether the model is already loaded.

Mouse control uses the screenshot-to-action pattern described in the [OpenAI computer-use integration guide](https://developers.openai.com/api/docs/guides/tools-computer-use-integration). A preview expires after 45 seconds. Named controls are rechecked against the accessible identity and geometry before approval executes. Vision targets are checked against their preview pixels and window. Window sharing uses Windows Graphics Capture through the existing Rust bindings and creates a capture session only when Nova needs a frame.

## Optional local perception

- **Silero VAD.** Download a compatible GGML VAD model from [whisper.cpp's VAD collection](https://huggingface.co/ggml-org/whisper-vad) and set `NOVA_WHISPER_VAD` to the local model file. Nova passes it to a VAD-capable `whisper-cli` to trim silence.
- **PaddleOCR mobile.** In a separate Python environment supported by [PaddlePaddle](https://www.paddlepaddle.org.cn/en/install/quick), install CPU PaddlePaddle and PaddleOCR 3.x. Run `python scripts/paddle_mobile.py` and set `NOVA_PADDLE_OCR_URL=http://127.0.0.1:8765` before starting Nova. It backs up Windows OCR on text snips with no result or a Windows OCR error. Set `NOVA_PADDLE_OCR_FIRST=1` to use mobile OCR for every text snip. The service loads the mobile weights on first setup and accepts PNG captures over loopback.
- **OmniParser.** Follow the [Microsoft OmniParser setup](https://github.com/microsoft/OmniParser) for the MIT V3 detector and compatible caption weights. Run its `omniparserserver.py` on `127.0.0.1:8000` and set `NOVA_OMNIPARSER_URL=http://127.0.0.1:8000` before starting Nova. Unresolved mouse requests can use the detected boxes to constrain vision targets. A service outage leaves the regular screenshot path available. Keep the detector and caption weights local and check their licenses before distributing them.

The character floats when idle, orbits while thinking, pulses while recording, and shows a ring while working. It follows with a spring, docks during rapid movement, and lets clicks pass through when the foreground app is fullscreen. **Pin** anchors the collapsed character at the edge, and an open panel stays put. The original goal breakdown is available under **Tasks**.

The [sprite sheet](public/nova-emotions.png) and [generation prompt](assets/nova-emotions.prompt.txt) are included in the project.

## Checks

```powershell
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --offline --lib
cargo clippy --manifest-path src-tauri/Cargo.toml --offline --all-targets -- -D warnings
python scripts/smoke_companion.py
```

The browser smoke test uses Microsoft Edge and Python Playwright with mocked Tauri IPC. Rust HTTP tests use loopback model servers. Native focus, OCR, microphone, and insertion require an interactive Windows session with compatible apps and models.

The [desktop acceptance checklist](scripts/windows_acceptance.md) covers actual window capture, target validation, and OCR comparisons.
