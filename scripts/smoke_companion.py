"""Built frontend smoke test using Edge and a mocked Tauri IPC boundary.

Run npm run build first, then python scripts/smoke_companion.py.
Requires the Python playwright package and Microsoft Edge.
"""

import functools
import http.server
from pathlib import Path
import threading

from playwright.sync_api import sync_playwright, expect


ROOT = Path(__file__).resolve().parents[1]

MOCK = """
const callbacks = new Map(), events = new Map();
let nextId = 0;
let memoryCount = 2;
window.calls = [];
// The task board is stateful here so the Tasks tab can be driven end to end, not just opened.
window.board = {tasks: [], active: null};
const boardNow = () => JSON.parse(JSON.stringify(window.board));
// Playback is what the voice tests watch: audio crosses IPC as base64, so every play is recorded
// with the blob URL the renderer built for those bytes.
window.played = [];
HTMLMediaElement.prototype.play = function () {
  window.played.push(this.src);
  // Let the sentence sequencer advance exactly as a real ended event would.
  queueMicrotask(() => this.dispatchEvent(new Event("ended")));
  return Promise.resolve();
};
// Streamed speech is scheduled through Web Audio: the mock clips decode to a short buffer and
// every scheduled start is recorded, with its start time, so the order and spacing are testable.
window.scheduled = [];
AudioContext.prototype.decodeAudioData = function () {
  return Promise.resolve(this.createBuffer(1, 2400, 24000));
};
AudioBufferSourceNode.prototype.start = function (when) {
  window.played.push("stream");
  window.scheduled.push({ when, duration: this.buffer?.duration ?? 0 });
};
window.fireNova = (event, payload) => {
  for (const id of events.get(event) || []) callbacks.get(id)?.({event, id, payload});
};
window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {unregisterListener: (_, id) => callbacks.delete(id)};
window.__TAURI_INTERNALS__ = {
  transformCallback: (fn) => { const id = ++nextId; callbacks.set(id, fn); return id; },
  invoke: async (cmd, args = {}) => {
    window.calls.push({cmd, args});
    if (cmd === 'plugin:event|listen') {
      events.set(args.event, [...(events.get(args.event) || []), args.handler]);
      return args.handler;
    }
    if (cmd === 'plugin:event|unlisten') {
      events.set(args.event, (events.get(args.event) || []).filter(id => id !== args.eventId));
      return;
    }
    if (cmd === 'get_view') return {mode: 'follow', paused: false, task: {goal: '', steps: [], cursor: 0, note: null}, board: boardNow()};
    if (cmd === 'load_settings' || cmd === 'provider_defaults') return {
      provider: 'openai', base_url: 'https://api.openai.com/v1', model: 'cloud-model', api_key: '',
      local_base_url: 'http://localhost:11434', local_model: 'llama3.2:3b',
      local_vision_model: 'qwen3.5:0.8b', canary_model: '',
      cloud_base_url: '', cloud_model: '', cloud_api_key: '',
      voice_engine: 'system', voice_cloud: 'openai', voice_name: '', voice_cloud_model: '',
      voice_api_key: '', kokoro_model: '', kokoro_voices_dir: '', voice_local_name: 'af_heart',
      custom_actions: [{label: 'Polite reply', prompt: 'Rewrite politely'}], grounding: true,
      second_brain: '', allow_actions: false, skip_allow: false, remember_chats: true,
      onboarded: !window.__firstRun, user_name: ''
    };
    if (cmd === 'conversation_status') return {count: memoryCount, last_at: 1790000000, enabled: true};
    if (cmd === 'clear_conversation') { memoryCount = 0; return null; }
    if (cmd === 'brain_check' || cmd === 'brain_create') {
      return args.path.includes('missing') ? Promise.reject('The notes folder ' + args.path + ' does not exist.')
        : ['Root: ' + args.path, 'Context: ' + args.path + '/_context', 'Rules: AGENTS.md loaded with every reply.'];
    }
    if (cmd === 'resolve_ask' || cmd === 'stop_speaking') return true;
    // Rust answers with '' when grounding is switched off, so the panel only ever shows a title
    // the next request would actually send.
    if (cmd === 'live_state') return 'Notepad · notes.txt';
    if (cmd === 'copy_screen_text') return '412';
    if (cmd === 'ask_companion') {
      if (args.prompt === 'fail') throw 'Ollama unavailable';
      if (args.prompt === 'markdown') {
        callbacks.get(args.chunks.id)({ index: 0, message: '## Build status' });
        await new Promise(resolve => setTimeout(resolve, 100));
        return {text: ['## Build status', '**fixed** with `npm i`', '- one', '- two', '',
          '1. first', '2. second', '', '> quoted', '',
          '<b>raw</b> and [docs](https://example.org/x)', '', '```', 'let ok = true;', '```'].join(String.fromCharCode(10)),
          local: true, model: 'llama3.2:3b', spoken: false};
      }
      if (args.prompt === 'stream speech') {
        const id = 77;
        window.fireNova('nova-reply', {id, text: 'First sentence. Second sentence.'});
        window.fireNova('nova-speech-chunk', {id, seq: 0, mime: 'audio/mpeg', base64: 'SUQzBA=='});
        window.fireNova('nova-speech-chunk', {id, seq: 1, mime: 'audio/mpeg', base64: 'SUQzBA=='});
        return {text: 'First sentence. Second sentence.', local: true, model: 'llama3.2:3b', spoken: true};
      }
      if (args.context === 'long text') return {text: ('A sentence of the answer. ').repeat(10), local: true, model: 'llama3.2:3b', spoken: false};
      // Long enough that mid-flight UI (tool line, permission ask) is observable, not a flash.
      if (args.prompt === 'slow') {
        window.fireNova('nova-tool', {name: 'read_file', summary: 'reading _context/index.md'});
        await new Promise(resolve => setTimeout(resolve, 1500));
        return {text: 'finally done', local: true, model: 'llama3.2:3b', spoken: false};
      }
      callbacks.get(args.chunks.id)({ index: 0, message: "The build failed" });
      await new Promise(resolve => setTimeout(resolve, 350));
      return {text: 'The build failed because a dependency is missing.', local: args.action !== 'reason', model: args.action === 'reason' ? 'cloud-model' : 'llama3.2:3b', spoken: false};
    }
    if (cmd === 'transcribe_voice') return 'what is on screen';
    // A cloud voice answers with the audio; the system voice answers with null.
    if (cmd === 'speak_text' || cmd === 'speak_reply') return {mime: 'audio/mpeg', base64: 'SUQzBA=='};
    if (cmd === 'speech_enabled') return true;
    if (cmd === 'download_canary') {
      window.fireNova('nova-canary', {step: 'encoder', done: 66855448, total: 133710896});
      await new Promise(resolve => setTimeout(resolve, 400));
      window.fireNova('nova-canary', {step: 'decoder', done: 79520211, total: 79520211});
      window.fireNova('nova-canary', {step: 'vocab', done: 53555, total: 53555});
      return {provider: 'openai', base_url: 'https://api.openai.com/v1', model: 'cloud-model', api_key: '',
        local_base_url: 'http://localhost:11434', local_model: 'llama3.2:3b',
        local_vision_model: 'qwen3.5:0.8b', canary_model: 'C:/canary',
        cloud_base_url: '', cloud_model: '', cloud_api_key: '',
        voice_engine: 'system', voice_cloud: 'openai', voice_name: '',
        voice_cloud_model: '', voice_api_key: '',
        kokoro_model: '', kokoro_voices_dir: '', voice_local_name: 'af_heart',
        custom_actions: [{label: 'Polite reply', prompt: 'Rewrite politely'}], grounding: true,
        second_brain: '', allow_actions: false, skip_allow: false, remember_chats: true};
    }
    if (cmd === 'download_kokoro') {
      window.fireNova('nova-kokoro', {step: 'model', done: 46180558, total: 92361116});
      await new Promise(resolve => setTimeout(resolve, 400));
      window.fireNova('nova-kokoro', {step: 'af_heart.bin', done: 522240, total: 522240});
      // A real download paints its last frame before it ends. Resolving in the same tick batches
      // the 100% state away; holding it briefly keeps the frame observable, not a flash.
      await new Promise(resolve => setTimeout(resolve, 800));
      return {provider: 'openai', base_url: 'https://api.openai.com/v1', model: 'cloud-model', api_key: '',
        local_base_url: 'http://localhost:11434', local_model: 'llama3.2:3b',
        local_vision_model: 'qwen3.5:0.8b', canary_model: '',
        cloud_base_url: '', cloud_model: '', cloud_api_key: '',
        voice_engine: 'system', voice_cloud: 'openai', voice_name: '',
        voice_cloud_model: '', voice_api_key: '',
        kokoro_model: 'C:/kokoro/model_quantized.onnx', kokoro_voices_dir: 'C:/kokoro/voices',
        voice_local_name: 'af_heart',
        custom_actions: [{label: 'Polite reply', prompt: 'Rewrite politely'}], grounding: true,
        second_brain: '', allow_actions: false, skip_allow: false, remember_chats: true};
    }
    if (cmd === 'clipboard_history') return ['{"one":1}', 'second'];
    if (cmd === 'read_link') return {html: true, body: '<script>ignore()</script><main><p>Page text</p></main>'};
    if (cmd === 'decode_drop') return {name: args.name, text: atob(args.data)};
    if (cmd === 'capture_screen') return {name: 'Shared screen', text: '', image: {mime: 'image/png', data: 'AA=='}};
    if (cmd === 'share_window') return 'Calculator';
    if (cmd === 'propose_mouse') return {id: 5, action: 'click', x: 5000, y: 2500, label: 'Open Calculator',
      image: {mime: 'image/png', data: 'AA=='}, model: 'Windows UI Automation', local: !args.cloud, target_source: 'named control'};
    // Tasks: enough of the state machine to drive the tab, not a second implementation of it.
    if (cmd === 'plan_task' || cmd === 'add_task') {
      const steps = (args.steps && args.steps.length ? args.steps : ['Open the document', 'Write the first heading'])
        .map((text, index) => ({id: index + 1, text, done: false}));
      window.board = {tasks: [{id: 1, goal: args.goal, steps, cursor: 0, note: 'One step at a time. Start here.', history: []}], active: 1};
      return boardNow();
    }
    if (cmd === 'edit_task') {
      const task = window.board.tasks.find(t => t.id === args.id);
      const settle = () => { task.cursor = task.steps.findIndex(s => !s.done); if (task.cursor < 0) task.cursor = task.steps.length; };
      if (args.edit.kind === 'done') { const step = task.steps[task.cursor]; step.done = true; task.history.push(step.id); task.note = 'Done. That counts.'; settle(); }
      if (args.edit.kind === 'undo') { const step = task.steps.find(s => s.id === task.history.pop()); if (step) step.done = false; task.note = 'Back on the list.'; settle(); }
      return boardNow();
    }
    if (cmd === 'split_task_step') {
      const task = window.board.tasks.find(t => t.id === args.id);
      task.steps.splice(task.cursor, 1, {id: 90, text: 'Open the file', done: false}, {id: 91, text: 'Read the title', done: false});
      task.note = 'Smaller now. Just the next bit.';
      return boardNow();
    }
    if (cmd === 'test_provider') return {model: args.cloud ? 'cloud-model' : 'local-model', text: 'Nova ready'};
  }
};
"""


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def main():
    handler = functools.partial(QuietHandler, directory=str(ROOT / "dist"))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    errors = []
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(
                channel="msedge",
                headless=True,
                args=["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"],
            )
            page = browser.new_page(viewport={"width": 360, "height": 560}, reduced_motion="reduce")
            page.on("pageerror", lambda error: (errors.append(str(error)), print(error)))
            page.add_init_script(MOCK)
            page.goto(f"http://127.0.0.1:{server.server_port}")
            avatar = page.get_by_role("button", name="Open NovaStars")
            expect(avatar).to_be_visible()
            page.wait_for_function("document.querySelector('.avatar-coin img')?.naturalWidth > 0")
            expect(page.locator('.avatar-coin [data-emotion="idle"]')).to_be_visible()
            assert page.locator('.avatar-coin img').evaluate("img => img.naturalWidth === 1536 && img.naturalHeight === 1024")
            # C: the watch badge and cap text follow the backend events, not local state.
            page.evaluate("fireNova('nova-watch', {state: 'watching', requests: 3})")
            expect(page.locator(".watch-badge")).to_have_text("Watching · 3/20")
            avatar.click()
            expect(page.locator(".watch-status")).to_contain_text("Watching · 3/20 · local model only")
            page.evaluate("fireNova('nova-watch-note', 'A dialog opened.')")
            expect(page.locator(".watch-note")).to_have_text("A dialog opened.")
            page.evaluate("fireNova('nova-watch', {state: 'stopped', requests: 3})")
            expect(page.locator(".watch-status")).to_contain_text("Watch stopped · 3/20")
            page.get_by_role("button", name="Collapse NovaStars").click()
            expect(page.locator(".watch-badge")).to_have_count(0)
            avatar.click()
            question = page.get_by_role("textbox", name="Question or instruction")
            expect(question).to_be_focused()
            # Conversation memory is visible and disposable, not hidden state.
            expect(page.locator(".memory-note")).to_contain_text("Nova remembers 2 recent exchanges.")
            page.get_by_role("button", name="Forget", exact=True).click()
            expect(page.locator(".memory-note")).to_have_count(0)
            assert page.evaluate("calls.some(c => c.cmd === 'clear_conversation')")
            # Ctrl+Alt+A delivers the marked crop (no OCR text) and focuses the box.
            page.evaluate("fireNova('nova-ask-pointer', {Ok: {name: 'Pointer image', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            expect(page.get_by_label("Pointer image")).to_have_value("")
            expect(page.locator(".context-image")).to_have_count(1)
            expect(question).to_be_focused()
            page.wait_for_function("""() => calls.some(({cmd, args}) =>
                cmd === 'set_expanded' && args.expanded && args.height >= 100 && args.width === 360 && args.activate)""")
            page.set_viewport_size({"width": 360, "height": 76})
            assert page.locator(".card").evaluate("el => el.offsetHeight > innerHeight")
            assert page.locator("#root").evaluate("el => el.scrollHeight > el.clientHeight")
            page.set_viewport_size({"width": 360, "height": 560})
            expect(page.locator('.avatar-mini [data-emotion="listening"]')).to_be_visible()
            # Alt-hover auto-describes the crop, then leaves the attachment in place.
            page.evaluate("fireNova('nova-inspect-auto', {Ok: {name: 'Pointer image', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            page.wait_for_function("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.prompt.startsWith('Describe what is shown')")
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.image.data") == "AA=="
            page.wait_for_timeout(500)
            # The description is a cloud, not a panel. Dismiss it before the next attach test.
            page.evaluate("fireNova('nova-dismiss')")
            expect(page.locator(".answer-bubble")).to_have_count(0)
            page.evaluate("fireNova('nova-attachment', {Ok: {name: 'build.log', text: 'error: dependency missing'}})")
            expect(page.get_by_label("build.log")).to_have_value("error: dependency missing")
            page.get_by_role("button", name="Explain", exact=True).click()
            expect(page.locator('.avatar-mini [data-emotion="working"]')).to_be_visible()
            expect(page.get_by_text("The build failed", exact=True)).to_be_visible()
            expect(page.get_by_text("The build failed because a dependency is missing.")).to_be_visible()
            expect(page.locator('.avatar-mini [data-emotion="happy"]')).to_be_visible()
            request = page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args")
            assert request["action"] == "explain"
            assert request["context"] == "error: dependency missing"
            # A chip the user wrote sends its own instruction down the ordinary ask path, and the
            # panel says what the request is grounded in.
            expect(page.locator(".grounding")).to_contain_text("Notepad · notes.txt")
            page.get_by_role("button", name="Polite reply", exact=True).click()
            page.wait_for_function(
                "calls.filter(c => c.cmd === 'ask_companion').at(-1).args.prompt === 'Rewrite politely'")
            # Chips follow the saved routing choice (Auto by default), like every other request.
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.action") == "auto"
            # One control copies what is readable on screen; no model is asked anything.
            page.get_by_role("button", name="Copy text", exact=True).click()
            page.wait_for_function("calls.some(c => c.cmd === 'copy_screen_text')")
            expect(page.get_by_text("Copied 412 characters", exact=True)).to_be_visible()
            page.evaluate("fireNova('nova-attachment', {Ok: {name: 'Snipped text', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            expect(page.locator(".context-image")).to_have_count(1)
            expect(page.get_by_role("button", name="Explain", exact=True)).to_be_visible()
            page.get_by_role("button", name="Clear", exact=True).click()
            expect(page.locator(".context-image")).to_have_count(0)
            expect(page.get_by_role("button", name="Explain", exact=True)).to_have_count(0)
            page.get_by_label("Model routing").select_option("reason")
            # The choice is saved at once, so the command pill and voice use it too.
            page.wait_for_function("calls.some(c => c.cmd === 'set_route' && c.args.route === 'reason')")
            expect(page.get_by_text("Cloud mode sends your question", exact=False)).to_be_visible()
            question.fill("fix the build")
            question.press("Enter")
            expect(page.locator('.avatar-mini [data-emotion="thinking"]')).to_be_visible()
            expect(page.get_by_text("Cloud · cloud-model", exact=True)).to_be_visible()
            page.get_by_label("Model routing").select_option("ask")
            question.fill("fail")
            question.press("Enter")
            expect(page.get_by_role("alert")).to_have_text("Ollama unavailable")
            expect(page.locator('.avatar-mini [data-emotion="concerned"]')).to_be_visible()
            question.fill("what failed?")
            question.press("Enter")
            expect(page.get_by_text("Local · llama3.2:3b", exact=True)).to_be_visible()
            page.get_by_role("button", name="Collapse NovaStars").click()
            expect(page.locator(".dot-shell.ready")).to_be_visible()
            page.evaluate("fireNova('nova-command', null)")
            expect(page.locator(".compact-palette")).to_be_visible()
            expect(question).to_be_focused()
            question.press("Escape")
            page.get_by_role("button", name="Open NovaStars").click()
            expect(page.get_by_text("The build failed because a dependency is missing.")).to_be_visible()
            question.fill("markdown")
            question.press("Enter")
            answer = page.locator(".reply-text")
            expect(answer.locator(".md-h")).to_have_text("Build status")
            expect(answer.locator("strong")).to_have_text("fixed")
            expect(answer.locator("code").first).to_have_text("npm i")
            expect(answer.locator("ul li")).to_have_count(2)
            expect(answer.locator("ol li")).to_have_count(2)
            expect(answer.locator("blockquote")).to_have_text("quoted")
            expect(answer.locator("pre code")).to_contain_text("let ok = true;")
            assert answer.locator("b").count() == 0, "reply HTML must render as text"
            expect(answer).to_contain_text("<b>raw</b>")
            assert answer.locator("a").count() == 0, "links must not navigate the tray window"
            expect(answer).to_contain_text("https://example.org/x")
            assert answer.evaluate("el => el.scrollWidth <= el.clientWidth")
            page.get_by_role("button", name="Setup", exact=True).click()
            # Setup is paged now: each group is one click away in the page list.
            expect(page.get_by_role("button", name="Home", exact=True)).to_be_visible()
            page.get_by_role("button", name="Model", exact=True).click()
            expect(page.get_by_label("Local Ollama model")).to_have_value("llama3.2:3b")
            page.get_by_role("button", name="Abilities", exact=True).click()
            # The custom action editor and the grounding switch live in the same flat column.
            expect(page.get_by_label("Action 1 label")).to_have_value("Polite reply")
            expect(page.get_by_label("Action 1 prompt")).to_have_value("Rewrite politely")
            expect(page.get_by_label("Ground answers in the app in front")).to_be_checked()
            # The second brain: a path, a check that reports what was found, and the safety
            # switches, where skipping confirmations only appears once actions are allowed.
            page.get_by_role("button", name="Second brain", exact=True).click()
            page.get_by_label("Notes folder").fill("C:/notes")
            expect(page.get_by_role("button", name="Check", exact=True)).to_be_enabled()
            page.get_by_role("button", name="Check", exact=True).click()
            expect(page.locator(".settings [role='status']")).to_contain_text("Root: C:/notes")
            page.get_by_label("Notes folder").fill("C:/missing")
            page.get_by_role("button", name="Check", exact=True).click()
            expect(page.locator(".settings [role='status']")).to_contain_text("does not exist")
            page.get_by_label("Notes folder").fill("C:/notes")
            page.get_by_role("button", name="Abilities", exact=True).click()
            expect(page.get_by_label("Let Nova edit notes and run commands")).not_to_be_checked()
            expect(page.get_by_label("Go ahead without asking first")).to_have_count(0)
            page.get_by_label("Let Nova edit notes and run commands").check()
            expect(page.get_by_label("Go ahead without asking first")).to_be_visible()
            page.get_by_label("Let Nova edit notes and run commands").uncheck()
            expect(page.get_by_label("Go ahead without asking first")).to_have_count(0)
            # Memory is on by default, switchable, and clearable without editing files by hand.
            page.get_by_role("button", name="Memory", exact=True).click()
            expect(page.get_by_label("Remember recent conversations on this PC")).to_be_checked()
            page.get_by_label("Remember recent conversations on this PC").uncheck()
            expect(page.get_by_label("Remember recent conversations on this PC")).not_to_be_checked()
            page.get_by_label("Remember recent conversations on this PC").check()
            page.get_by_role("button", name="Forget conversation", exact=True).click()
            expect(page.get_by_text("Conversation memory cleared.", exact=True)).to_be_visible()
            page.get_by_role("button", name="Abilities", exact=True).click()
            page.get_by_role("button", name="Add action", exact=True).click()
            expect(page.get_by_label("Action 2 label")).to_have_value("")
            page.get_by_role("button", name="Remove action 2", exact=True).click()
            expect(page.get_by_label("Action 2 label")).to_have_count(0)
            expect(page.get_by_label("Action 1 label")).to_have_value("Polite reply")
            page.get_by_role("button", name="Listening", exact=True).click()
            page.get_by_role("button", name="Download voice (203 MB)").click()
            expect(page.get_by_role("button", name="50% of the encoder")).to_be_visible()
            expect(page.get_by_label("Canary model folder")).to_have_value("C:/canary")
            expect(page.get_by_role("button", name="Download voice (203 MB)")).to_be_enabled()
            # The download writes settings.json itself, so it must not need a Save click.
            assert page.evaluate("calls.filter(c => c.cmd === 'download_canary').length") == 1
            assert page.evaluate("calls.filter(c => c.cmd === 'save_settings').length") == 0
            page.get_by_role("button", name="Model", exact=True).click()
            page.get_by_role("button", name="Test Ollama").click()
            expect(page.get_by_text("local-model replied: Nova ready")).to_be_visible()
            page.get_by_role("button", name="Test cloud").click()
            expect(page.get_by_text("cloud-model replied: Nova ready")).to_be_visible()
            assert page.locator(".card").evaluate("el => el.scrollWidth <= el.clientWidth")
            page.get_by_role("button", name="Save settings", exact=True).click()
            page.get_by_role("button", name="Tasks", exact=True).click()
            expect(page.get_by_label("Task goal")).to_be_visible()
            page.get_by_label("Task goal").fill("Write the report")
            page.get_by_role("button", name="Plan", exact=True).click()
            # One revealed step, a chip with its count, and progress that follows the board Rust sends.
            expect(page.locator(".task-card .step-text")).to_have_text("Open the document")
            expect(page.locator(".chip-count").first).to_have_text("0/2")
            page.get_by_role("button", name="Done", exact=True).click()
            expect(page.locator(".task-card .step-text")).to_have_text("Write the first heading")
            expect(page.locator(".chip-count").first).to_have_text("1/2")
            assert page.locator(".task-progress span").evaluate("el => el.style.width") == "50%"
            page.get_by_role("button", name="Undo", exact=True).click()
            expect(page.locator(".task-card .step-text")).to_have_text("Open the document")
            expect(page.locator(".chip-count").first).to_have_text("0/2")
            page.get_by_role("button", name="Smaller", exact=True).click()
            expect(page.locator(".task-card .step-text")).to_have_text("Open the file")
            page.get_by_role("button", name="Show all steps").click()
            expect(page.locator(".step-list li")).to_have_count(3)
            expect(page.locator(".step-list li.now")).to_have_count(1)
            # Nothing in the tab may push the panel wider than the window Rust gave it.
            assert page.locator(".card").evaluate("el => el.scrollWidth <= el.clientWidth")
            (ROOT / ".tmp").mkdir(exist_ok=True)
            page.screenshot(path=str(ROOT / ".tmp" / "tasks.png"), omit_background=True)
            page.get_by_role("button", name="Companion", exact=True).click()
            question.press("Escape")
            expect(page.get_by_role("button", name="Open NovaStars")).to_be_visible()
            page.get_by_role("button", name="Open NovaStars").click()
            output = ROOT / ".tmp"
            output.mkdir(exist_ok=True)
            page.screenshot(path=str(output / "companion.png"), omit_background=True)
            assert page.locator('.nova-sprite img').evaluate("img => getComputedStyle(img).animationName === 'none'")
            page.emulate_media(reduced_motion="no-preference")
            question.press("Escape")
            page.evaluate("fireNova('nova-state', {mode: 'follow', paused: true})")
            expect(page.locator('.dot-shell.paused')).to_be_visible()
            assert page.locator('.nova-sprite img').evaluate("img => getComputedStyle(img).animationPlayState === 'paused'")
            page.evaluate("fireNova('nova-state', {mode: 'follow', paused: false})")
            # B: three bubbles arc around the companion, which stays frozen while they show.
            selected = "{text: 'const total = price * count;', x: 100, y: 200, width: 300, height: 18}"
            page.evaluate(f"fireNova('nova-selection', {selected})")
            expect(page.locator(".arc-bubble")).to_have_count(3)
            assert page.locator(".selection-wheel").count() == 0, "the old radial wheel is gone"
            page.wait_for_function("""() => calls.some(({cmd, args}) =>
                cmd === 'set_expanded' && args.expanded && args.width === 228)""")
            page.get_by_role("button", name="Translate", exact=True).click()
            # Dots, or the answer already streaming in: the bubble appears while it's in flight.
            expect(page.locator(".thinking-dots, .answer-text").first).to_be_visible()
            page.wait_for_function("calls.some(c => c.cmd === 'ask_companion' && c.args.action === 'translate')")
            # Translate names its target language (the user's setting, English by default).
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.prompt") == "Translate into English."
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.context") == "const total = price * count;"
            expect(page.locator(".arc-bubble")).to_have_count(0)
            # The answer lands in the bubble; the panel must not open over the text you selected.
            expect(page.locator(".answer-text")).to_have_text("The build failed because a dependency is missing.")
            expect(page.locator(".card")).to_have_count(0)
            page.wait_for_function("""() => calls.some(({cmd, args}) =>
                cmd === 'set_expanded' && args.expanded && args.width === 300)""")
            page.get_by_role("button", name="Copy", exact=True).click()
            page.wait_for_function("calls.some(c => c.cmd === 'clipboard_copy')")
            assert page.evaluate("calls.filter(c => c.cmd === 'clipboard_copy').at(-1).args.text") == "The build failed because a dependency is missing."
            page.get_by_role("button", name="Speak", exact=True).click()
            page.wait_for_function("calls.some(c => c.cmd === 'speak_text')")
            # Speak plays what Rust returns; the system voice returns nothing, because it has
            # already spoken, so only a blob URL here proves the audio path ran.
            page.wait_for_function("played.length >= 1 && played.at(-1).startsWith('blob:')")
            pin = page.get_by_role("button", name="Pin", exact=True)
            pin.click()
            expect(pin).to_have_attribute("aria-pressed", "true")
            # Replace types over the live selection and closes the bubble.
            page.get_by_role("button", name="Replace", exact=True).click()
            page.wait_for_function("calls.some(c => c.cmd === 'replace_selection')")
            assert page.evaluate("calls.filter(c => c.cmd === 'replace_selection').at(-1).args.text") == "The build failed because a dependency is missing."
            # Replace re-checks the live selection first, so it carries the text it was written for.
            assert page.evaluate("calls.filter(c => c.cmd === 'replace_selection').at(-1).args.expected") == "const total = price * count;"
            expect(page.locator(".answer-bubble")).to_have_count(0)
            page.evaluate(f"fireNova('nova-selection', {selected})")
            page.get_by_role("button", name="Search", exact=True).click()
            # Search answers in the bubble like a companion; the browser is one click away.
            page.wait_for_function("calls.some(c => c.cmd === 'ask_companion' && c.args.action === 'search')")
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.context") == "const total = price * count;"
            expect(page.get_by_role("button", name="Replace", exact=True)).to_have_count(0)
            page.get_by_role("button", name="Open in browser", exact=True).click()
            page.wait_for_function("calls.some(c => c.cmd === 'search_text')")
            assert page.evaluate("calls.filter(c => c.cmd === 'search_text').at(-1).args.text") == "const total = price * count;"
            page.evaluate("fireNova('nova-dismiss')")
            # A selection that goes away closes the arc by itself.
            page.evaluate(f"fireNova('nova-selection', {selected})")
            expect(page.locator(".arc-bubble")).to_have_count(3)
            page.evaluate("fireNova('nova-selection', null)")
            expect(page.locator(".arc-bubble")).to_have_count(0)
            # Esc reaches the bubble through the desktop thread; the window cannot take focus, so
            # without that forward the key would only ever go to the app behind Nova.
            page.evaluate(f"fireNova('nova-selection', {selected})")
            page.get_by_role("button", name="Explain", exact=True).click()
            expect(page.locator(".answer-text")).to_have_text("The build failed because a dependency is missing.")
            page.evaluate("fireNova('nova-dismiss')")
            expect(page.locator(".answer-bubble")).to_have_count(0)
            # More appears only when the two-line clamp actually hides something.
            page.evaluate("fireNova('nova-selection', {text: 'long text', x: 100, y: 200, width: 90, height: 18})")
            page.get_by_role("button", name="Explain", exact=True).click()
            more = page.get_by_role("button", name="More", exact=True)
            expect(more).to_be_visible()
            more.click()
            expect(more).to_have_attribute("aria-expanded", "true")
            expect(page.locator(".answer-text.expanded")).to_be_visible()
            page.evaluate("fireNova('nova-dismiss')")
            expect(page.locator(".answer-bubble")).to_have_count(0)
            page.locator(".dot-shell").dispatch_event("drop", {"dataTransfer": page.evaluate_handle("""() => {
                const transfer = new DataTransfer(); transfer.setData('text/uri-list', 'https://example.org/docs'); return transfer;
            }""")})
            expect(page.get_by_label("Dropped link")).to_have_value("https://example.org/docs\n\nPage text")
            page.get_by_role("button", name="Collapse NovaStars").click()
            page.locator(".dot-shell").dispatch_event("drop", {"dataTransfer": page.evaluate_handle("""() => {
                const transfer = new DataTransfer(); transfer.items.add(new File(['test log'], 'test.log')); return transfer;
            }""")})
            expect(page.get_by_label("test.log")).to_have_value("test log")
            page.get_by_role("button", name="Collapse NovaStars").click()
            page.evaluate("fireNova('nova-process', 'Process 42 exited with code 1.')")
            expect(page.locator(".avatar-badge")).to_be_visible()
            page.locator(".dot-shell").dispatch_event("wheel", {"deltaY": 100, "altKey": True})
            expect(page.get_by_label("Clipboard item")).to_have_value("0")
            page.locator(".card").dispatch_event("wheel", {"deltaY": 100, "altKey": True})
            expect(page.get_by_label("Clipboard item")).to_have_value("1")
            page.get_by_role("button", name="Snip image", exact=True).click()
            assert page.evaluate("calls.at(-1).cmd === 'begin_snip' && !calls.at(-1).args.textOnly")
            page.get_by_role("button", name="Snip text", exact=True).click()
            assert page.evaluate("calls.at(-1).cmd === 'begin_snip' && calls.at(-1).args.textOnly")
            # A: a panel snip only attaches; the Ctrl+Alt+S snip answers without a click.
            before = page.evaluate("calls.filter(c => c.cmd === 'ask_companion').length")
            page.evaluate("fireNova('nova-attachment', {Ok: {name: 'Screen snip', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            expect(page.locator(".context-image")).to_have_count(1)
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').length") == before, \
                "a panel snip must not answer itself"
            page.evaluate("fireNova('nova-snip', {Ok: {name: 'Screen snip', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            page.wait_for_function(f"calls.filter(c => c.cmd === 'ask_companion').length > {before}")
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.action") == "explain"
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.image.data") == "AA=="
            expect(page.locator(".watch-toggle")).to_be_disabled()
            page.get_by_role("button", name="Share this display").click()
            expect(page.get_by_text("Display sharing on", exact=False)).to_be_visible()
            watch = page.locator(".watch-toggle")
            expect(watch).to_be_enabled()
            question.fill("What is on screen?")
            question.press("Enter")
            expect(page.get_by_text("The build failed because a dependency is missing.")).to_be_visible()
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.image.data === 'AA=='")
            page.get_by_role("button", name="Stop sharing").click()
            expect(page.get_by_role("button", name="Share this display")).to_be_visible()
            expect(watch).to_be_disabled()
            page.get_by_role("button", name="Share a window").click()
            expect(page.get_by_text("Sharing Calculator", exact=False)).to_be_visible()
            page.get_by_role("button", name="Stop sharing").click()
            page.get_by_text("Mouse control", exact=True).click()
            page.get_by_label("Mouse task").fill("Open Calculator")
            page.get_by_role("button", name="Preview next action").click()
            expect(page.get_by_role("button", name="Approve click")).to_be_visible()
            expect(page.get_by_text("named control", exact=False)).to_be_visible()
            assert page.evaluate("calls.every(call => call.cmd !== 'perform_mouse')")
            page.get_by_role("button", name="Approve click").click()
            expect(page.get_by_text("Action complete.", exact=False)).to_be_visible()
            assert page.evaluate("calls.find(call => call.cmd === 'perform_mouse').args.id === 5")
            transcriptions = page.evaluate("calls.filter(c => c.cmd === 'transcribe_voice').length")
            page.evaluate("fireNova('nova-voice', true)")
            expect(page.locator(".recording-status")).to_be_visible()
            page.wait_for_timeout(350)
            page.evaluate("fireNova('nova-voice', false)")
            expect(page.locator(".recording-status")).to_have_count(0)
            page.wait_for_function(f"calls.filter(c => c.cmd === 'transcribe_voice').length > {transcriptions}")
            page.wait_for_timeout(500)
            # A quick tap switches to hands-free; a second tap or a pause sends the take.
            page.evaluate("fireNova('nova-voice', true)")
            page.wait_for_timeout(50)
            page.evaluate("fireNova('nova-voice', false)")
            expect(page.locator(".recording-status")).to_contain_text("Listening hands-free")
            page.evaluate("fireNova('nova-voice', true)")
            expect(page.locator(".recording-status")).to_have_count(0)
            page.wait_for_function(f"calls.filter(c => c.cmd === 'transcribe_voice').length > {transcriptions + 1}")
            page.wait_for_timeout(500)
            # The voice take carries the pointer crop, with no OCR text beside it.
            page.evaluate("fireNova('nova-voice', true)")
            page.wait_for_timeout(50)
            page.evaluate("fireNova('nova-voice-context', {Ok: {name: 'Pointer image', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            page.wait_for_timeout(350)
            page.evaluate("fireNova('nova-voice', false)")
            page.wait_for_function("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.image.data === 'AA=='")
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.context") == ""
            # The panel's mic button starts and sends the same hands-free dictation.
            page.get_by_role("button", name="Voice input").click()
            expect(page.locator(".recording-status")).to_be_visible()
            expect(page.get_by_role("button", name="Stop voice input")).to_have_attribute("aria-pressed", "true")
            page.get_by_role("button", name="Stop voice input").click()
            expect(page.locator(".recording-status")).to_have_count(0)
            page.wait_for_function(f"calls.filter(c => c.cmd === 'transcribe_voice').length > {transcriptions + 2}")
            page.wait_for_timeout(500)
            # Spoken replies: opt-in, its own setting, and only the reply text is read aloud.
            speak = page.get_by_role("button", name="Read replies aloud")
            expect(speak).to_have_attribute("aria-pressed", "true")
            speak.click()
            assert page.evaluate("calls.filter(c => c.cmd === 'set_speech').at(-1).args.enabled") is False
            expect(speak).to_have_attribute("aria-pressed", "false")
            speak.click()
            expect(speak).to_have_attribute("aria-pressed", "true")
            spoken_before = page.evaluate("played.length")
            question.fill("what failed?")
            question.press("Enter")
            page.wait_for_function("calls.some(c => c.cmd === 'speak_reply')")
            assert "dependency" in page.evaluate("calls.filter(c => c.cmd === 'speak_reply').at(-1).args.text")
            # Read-aloud happens once per reply, through the same element as the bubble's Speak.
            page.wait_for_function(f"played.length > {spoken_before}")
            assert page.evaluate("played.length") == spoken_before + 1, "one reply, one play"
            # Sentence-streamed speech owns the reply when Rust reports `spoken`: two chunks play
            # in order and the old full-reply command is not called a second time.
            fallback_calls = page.evaluate("calls.filter(c => c.cmd === 'speak_reply').length")
            stream_played = page.evaluate("played.length")
            question.fill("stream speech")
            question.press("Enter")
            page.wait_for_function(f"played.length >= {stream_played + 2}")
            # Back to back with one short breath between, never overlapping.
            first, second = page.evaluate("scheduled.slice(-2)")
            gap = second["when"] - (first["when"] + first["duration"])
            assert 0.1 <= gap <= 0.2, f"clips should flow with a breath between them, gap {gap}"
            assert page.evaluate("calls.filter(c => c.cmd === 'speak_reply').length") == fallback_calls
            # The agent loop mirrors: a dim tool line while it works the notes, and a permission
            # ask that only the user's click (or the loop's own resolution) clears. The deny is
            # delivered to Rust while the loop is still parked, and the reply lands afterwards.
            question.fill("slow")
            question.press("Enter")
            expect(page.locator(".tool-line")).to_contain_text("reading _context/index.md")
            page.evaluate("fireNova('nova-ask', {id: 'ask-1', summary: 'overwrite summary.md?', detail: 'The file exists.'})")
            expect(page.locator(".ask-bubble")).to_be_visible()
            page.get_by_role("button", name="Don't allow").click()
            assert page.evaluate("calls.filter(c => c.cmd === 'resolve_ask').at(-1).args.allow") is False
            expect(page.get_by_text("finally done", exact=True)).to_be_visible()
            expect(page.locator(".ask-bubble")).to_have_count(0)
            # The Voice section: the engine selector, one notice slot, and a test that needs no reply.
            page.get_by_role("button", name="Setup").click()
            page.get_by_role("button", name="Speaking", exact=True).click()
            expect(page.get_by_label("Voice engine")).to_have_value("system")
            assert page.locator("select[aria-label='Voice engine'] option[value='local']").is_disabled()
            expect(page.get_by_role("button", name="Download", exact=True)).to_be_enabled()
            # The local download is its own event and its own button; the panel never needs a Save
            # click for it, and the engine only becomes selectable once settings.json says so.
            page.get_by_role("button", name="Download", exact=True).click()
            expect(page.get_by_role("button", name="50% of the model")).to_be_visible()
            expect(page.get_by_role("button", name="100% of af_heart")).to_be_visible()
            expect(page.get_by_role("button", name="Download", exact=True)).to_be_enabled()
            assert page.evaluate("calls.filter(c => c.cmd === 'download_kokoro').length") == 1
            page.get_by_label("Voice engine").select_option("local")
            expect(page.get_by_label("Local voice")).to_have_value("af_heart")
            page.get_by_role("button", name="Test voice").click()
            expect(page.get_by_label("Voice engine")).to_have_value("local")
            page.get_by_label("Voice engine").select_option("cloud")
            expect(page.get_by_label("Cloud voice provider")).to_have_value("openai")
            page.evaluate("fireNova('nova-speech', {engine: 'cloud', message: 'cloud voice unavailable: no OpenAI key is saved. The Windows voice read it instead.'})")
            expect(page.locator(".voice-section [role='status']")).to_contain_text("no OpenAI key is saved")
            page.get_by_role("button", name="Test voice").click()
            page.wait_for_function("calls.some(c => c.cmd === 'speak_text' && c.args.text.startsWith('This is how Nova'))")
            assert page.evaluate("calls.some(c => c.cmd === 'save_settings')"), \
                "the test saves what is on screen, or a typed key would never be the one that speaks"
            tour = browser.new_page(viewport={"width": 640, "height": 600})
            tour.add_init_script("window.__firstRun = true;" + MOCK)
            tour.goto(f"http://127.0.0.1:{server.server_port}")
            expect(tour.get_by_role("heading", name="Hi, I'm Nova.")).to_be_visible()
            expect(tour.get_by_role("button", name="Next")).to_be_disabled()
            tour.get_by_label("What should I call you?").fill("Ada")
            tour.get_by_role("button", name="Next").click()
            expect(tour.get_by_role("heading", name="Make me yours")).to_be_visible()
            tour.get_by_role("radio", name="Spark").click()
            tour.get_by_role("radio", name="Aurora").click()
            tour.get_by_role("button", name="Back").click()
            tour.get_by_role("button", name="Skip setup").click()
            tour.wait_for_function("calls.some(c => c.cmd === 'save_settings' && c.args.settings.onboarded && c.args.settings.user_name === 'Ada' && c.args.settings.personality === 'spark' && c.args.settings.look === 'aurora')")
            tour.close()
            # A card window: Rust owns the data; ticking or adding an item sends it straight back.
            card = browser.new_page(viewport={"width": 420, "height": 400})
            card.on("pageerror", lambda error: errors.append(f"card: {error}"))
            card.add_init_script(MOCK + """
                window.__TAURI_INTERNALS__.metadata = { currentWindow: { label: 'card-c1' } };
                const plain = window.__TAURI_INTERNALS__.invoke;
                window.__TAURI_INTERNALS__.invoke = async (cmd, args, o) => {
                  if (cmd === 'get_card') return { id: 'c1', kind: 'checklist', title: 'Trip', data: { items: [{ text: 'Book flights', done: false }] } };
                  if (cmd === 'update_card') { window.cardUpdate = args; return null; }
                  return plain(cmd, args, o);
                };
            """)
            card.goto(f"http://127.0.0.1:{server.server_port}")
            card.get_by_role("checkbox", name="Book flights").check()
            card.wait_for_function("window.cardUpdate && window.cardUpdate.data.items[0].done === true")
            card.get_by_label("New item").fill("Pack charger")
            card.get_by_role("button", name="Add item").click()
            card.wait_for_function("window.cardUpdate.data.items.length === 2")
            card.close()
            snip = browser.new_page(viewport={"width": 400, "height": 300})
            snip.add_init_script(MOCK + """
                window.__TAURI_INTERNALS__.metadata = { currentWindow: { label: 'snip' } };
            """)
            snip.goto(f"http://127.0.0.1:{server.server_port}")
            expect(snip.get_by_text("Drag to snip a region", exact=False)).to_be_visible()
            snip.wait_for_function("""() => calls.some(({cmd, args}) => cmd === 'plugin:event|listen' && args.event === 'nova-snip-frame')""")
            snip.evaluate("fireNova('nova-snip-frame', {mime: 'image/png', data: 'AA=='})")
            expect(snip.locator(".snip-screen img")).to_have_count(1)
            snip.mouse.move(320, 180)
            snip.mouse.down()
            snip.mouse.move(80, 60)
            snip.mouse.up()
            snip.wait_for_function("calls.some(call => call.cmd === 'finish_snip')")
            assert snip.evaluate("calls.filter(call => call.cmd === 'finish_snip').at(-1).args.bounds") == {
                "x": [2000, 8000], "y": [2000, 6000]
            }
            snip.keyboard.press("Escape")
            assert snip.evaluate("calls.filter(call => call.cmd === 'finish_snip').at(-1).args.bounds") is None
            # The per-monitor drawing surface: marks arrive projected to one monitor and fade.
            overlay = browser.new_page(viewport={"width": 800, "height": 600})
            overlay.on("pageerror", lambda error: errors.append(f"overlay: {error}"))
            overlay.add_init_script(MOCK + """
                window.__TAURI_INTERNALS__.metadata = { currentWindow: { label: 'overlay-0' } };
            """)
            overlay.goto(f"http://127.0.0.1:{server.server_port}")
            overlay.wait_for_timeout(300)
            assert overlay.evaluate("document.body.innerHTML.length") > 0, "overlay page rendered nothing"
            if errors:
                print("overlay errors:", errors)
            overlay.evaluate("fireNova('nova-draw', {marks: [{kind: 'ring', x: 5000, y: 3000}, {kind: 'num', x: 7000, y: 5000, n: 2}, {kind: 'label', x: 2000, y: 8000, text: 'Save'}], ttl: 15000})")
            expect(overlay.locator(".overlay-status")).to_have_text("3 marks")
            overlay.evaluate("fireNova('nova-dismiss')")
            expect(overlay.locator(".overlay-status")).to_have_text("")
            assert not errors, errors
            browser.close()
    finally:
        server.shutdown()
    print("PASS: expansion, streaming, selection arc, auto-answered snips, watch badge, screen sharing, "
          "snip commands, provider tests, mouse approval, sprites, context, clipboard, custom actions, "
          "grounding, copied screen text, settings and tasks")


if __name__ == "__main__":
    main()
