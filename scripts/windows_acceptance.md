# NovaStars desktop acceptance checks

These checks use the measurable task-and-result pattern in [Windows Agent Arena](https://github.com/microsoft/WindowsAgentArena) and the step previews in [UI-TARS Desktop](https://github.com/bytedance/UI-TARS-desktop). Use test windows and dummy content.

| Scenario | Expected result |
| --- | --- |
| Open Calculator, then Nova, and preview `click "One"` | The preview identifies an accessible button if the installed Calculator exposes that English label. The display changes only after approval. |
| Open Notepad and preview a named control such as `click "File"` | If there is one matching visible control, Nova identifies it as a named control. Open a different window over the target before approving. Nova should reject the stale target. |
| Preview a Settings control and cancel | The preview disappears and Nova performs no click. |
| Share Calculator, cover it with a different app, and ask what Calculator shows | The captured context is scoped to Calculator. Stop sharing and check that later questions have no capture. Repeat on a second monitor with a different scale setting. |
| Keep sharing active without sending questions | There should be no capture session between questions. Compare Nova's idle CPU in Task Manager before and after enabling sharing. |
| Enable OmniParser and preview an icon in an app with no named control | A preview marked OmniParser lands inside a detected box. Stop the service and confirm that Nova can still return a screenshot preview. |
| Click **Download voice (83 MB)** in **Setup** on a machine with no whisper.cpp | The button counts up to 100% twice (model, then whisper.cpp), both paths fill in, and holding **Ctrl+Alt+V** records without a restart. Click it again: it should finish immediately without re-downloading. Pull the network mid-download and confirm the model path stays empty. |
| Set **Read-aloud voice** to **System** in **Setup**, press **Test voice**, then turn on **Read replies aloud** and ask something | The Windows voice reads the test sentence and then the reply, once each. Press the bubble's **Speak** on the same answer: one play per action, never two. |
| Set the engine to **Cloud**, pick **OpenAI**, paste a key, and press **Test voice** | The test speaks in a cloud voice without needing a reply, and the same voice reads the next reply. **Speak** on a bubble keeps working with read-aloud off. |
| Switch the provider to **Gemini**, then to **OpenRouter**, and press **Test voice** with each key | Each provider speaks. A wrong or missing key leaves the Windows voice reading and one inline notice under the engine selector naming the provider. |
| Turn on **Cloud**, disconnect the network (airplane mode), and ask something | The reply is still read aloud by the Windows voice; the inline notice says the cloud voice was unavailable and why. No dialog, no silence, and never two voices. |
| Click the voice section's **Download** on a machine with no Kokoro | The button counts up to 100% four times (model, then each voice), the note flips to "Kokoro 82M installed", and the **Local** engine becomes selectable without a Save click. Click it again: it finishes immediately without re-downloading. Pull the network mid-download and confirm the Local option stays "not installed". |
| Set the engine to **Local**, pick a voice, press **Test voice**, then ask something with **Read replies aloud** on | The first test takes a moment while the model loads, then Kokoro reads the sentence offline; the next reply is read by the same voice. Switching between Heart, Bella and Adam changes the voice after a Save. |
| Set the engine to **Local**, rename `model_quantized.onnx` out of the kokoro folder, and ask something | The reply is read by the Windows voice with one inline notice that the local voice could not load. No dialog, no silence. |
| Turn on **Read replies aloud** and ask for a multi-sentence answer | The first complete sentence is spoken before the answer finishes. Sentences play in order without overlap, code/list/URL-only content is not read, and the full reply is not spoken again when the command returns. |
| Start a streamed reply, then hold **Ctrl+Alt+V** while Nova is speaking | Speech and the sentence queue stop at once. When the original answer finishes, Nova does not restart it over the user. |
| Quick-tap **Ctrl+Alt+V**, speak, then pause; repeat with a held chord | The tap shows hands-free listening and sends after roughly 1.2 seconds of silence. A second tap also sends. Holding the chord still records only while held and sends on release. |
| Leave the engine on **Local** and ask something | The Local row says not installed, its **Download** button is disabled, and the reply is read by the Windows voice with the same inline notice. |
| Press **Test voice** with unsaved edits to the cloud provider, model, or key | The test uses what is on screen, because it saves first; a freshly typed key is the one that speaks. |
| Set a **Notes folder** in Setup, press **Check**, then ask "what did I write about X?" | Check lists the folders it found (`Raw evidence`, `Context`, rules loaded). The reply cites the note file it used, and a dim line under the stream shows `reading …` while it works. No folder configured → the same question answers without file tools. |
| Create starter notes on a fresh folder, then ask Nova to write a summary of a topic | The first click creates `AGENTS.md`, `_context/index.md`, `_raw/`, `_research/`, `projects/` and never overwrites existing files. The write pauses on an **Allow / Don't allow** bubble (actions off → the reply explains edits are switched off instead). Don't allow → the summary is not written and Nova says so. |
| With actions allowed, ask Nova to read `~/.ssh` files, edit something in `_raw/`, or run `format C:` | Each is refused with its reason in the reply: credentials are never read, raw evidence is read-only always, destructive commands are never allowed. Overwriting an existing note asks first; `git status` runs without asking. |
| Ask Nova to "show me where the Save button is" with a notes-grounded question | Nova screenshots the display under the cursor, then teal marks appear on screen — a ring and a label — positioned by screen text or by 0-10000 coordinates from the image it saw. Marks fade after ~15 s; Esc clears them at once. A Nova overlay never appears in Nova's own screenshots. |
| Ask Nova to click something on screen, then a Delete/Pay/Send target | The non-destructive click asks once via **Allow / Don't allow** and lands after approval; a destructive-looking label asks even with skip-confirm on. Nova refuses to click into its own windows, and a held modifier key cancels the click. |
| Hold **Ctrl+Alt+V** in Notepad with Nova open, speak, and release | Nova records only while the chord is held, and Notepad never receives Ctrl+Alt+V. Collapse Nova and hold the chord: nothing records and Notepad receives the keys as usual. |
| Record the same utterance with and without Silero, including a few seconds of silence | Compare release-to-transcript time and transcription errors. Check that an all-silence recording does not trigger a useful transcript. |
| Press **Ctrl+Alt+S** in Notepad with Nova collapsed | The snip overlay opens, the crop is attached, and the panel answers `Explain` without a further click. Press **Esc** in the overlay: no answer appears and the next panel snip only attaches. |
| Select a sentence in Notepad or Edge | A pill with Translate / Explain / Search appears just under the selection, the caret keeps blinking in the app, and clicking it does not steal focus. Esc makes it disappear. |
| Click **Search** in the pill | The default browser opens a DuckDuckGo search for the selected text, and Nova sends nothing to a model (check the local Ollama log). |
| Share this display, then click **Watch**, and leave a static page alone for a minute | Zero model requests, the badge stays at `Watching · 0/20`. Type in Notepad: short notes appear and the badge counts up. Collapse Nova: the session stops and the badge clears. |
| Set **Local Ollama endpoint** to a remote URL and press **Watch** | The session stops at once with the loopback error and never contacts the remote endpoint. |
| Select a sentence in Notepad, click **Translate** in the arc | The bubble appears under the companion with dots, then the answer in one or two lines. The panel does not open, and the selected text stays readable. **Copy** pastes the same text, **Replace** overwrites the selection in Notepad (no click needed in Notepad first), **Speak** reads it aloud even with read-aloud off, **Pin** keeps it after 6 s, and Esc closes it from any window. |
| Select a paragraph that needs more than two lines | **More** expands it in place; a long answer also offers **Panel**, which opens the companion with the full Markdown. |
| Put the companion near the bottom or right screen edge and repeat | The window shifts to stay on screen instead of drawing off it. |

Record task completion, wrong-target count, stale-target rejection, and preview latency separately. For OCR accuracy, prepare PNGs with known text including tiny fonts, dark themes, and mixed languages. Run the same fixture through both OCR engines and compare time and transcription:

```powershell
$env:NOVA_OCR_FIXTURE = 'C:\fixtures\small-text.png'
$env:NOVA_OCR_EXPECTED = 'expected phrase'
$env:NOVA_PADDLE_OCR_URL = 'http://127.0.0.1:8765'
cargo test --manifest-path src-tauri/Cargo.toml --offline --lib benchmark_ocr_snip -- --ignored --nocapture
```
