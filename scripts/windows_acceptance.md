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
| Hold **Ctrl+Alt+V** in Notepad with Nova open, speak, and release | Nova records only while the chord is held, and Notepad never receives Ctrl+Alt+V. Collapse Nova and hold the chord: nothing records and Notepad receives the keys as usual. |
| Record the same utterance with and without Silero, including a few seconds of silence | Compare release-to-transcript time and transcription errors. Check that an all-silence recording does not trigger a useful transcript. |

Record task completion, wrong-target count, stale-target rejection, and preview latency separately. For OCR accuracy, prepare PNGs with known text including tiny fonts, dark themes, and mixed languages. Run the same fixture through both OCR engines and compare time and transcription:

```powershell
$env:NOVA_OCR_FIXTURE = 'C:\fixtures\small-text.png'
$env:NOVA_OCR_EXPECTED = 'expected phrase'
$env:NOVA_PADDLE_OCR_URL = 'http://127.0.0.1:8765'
cargo test --manifest-path src-tauri/Cargo.toml --offline --lib benchmark_ocr_snip -- --ignored --nocapture
```
