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
window.calls = [];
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
    if (cmd === 'get_view') return {mode: 'follow', paused: false, task: {goal: '', steps: [], cursor: 0, note: null}};
    if (cmd === 'load_settings' || cmd === 'provider_defaults') return {
      provider: 'openai', base_url: 'https://api.openai.com/v1', model: 'cloud-model', api_key: '',
      local_base_url: 'http://localhost:11434', local_model: 'llama3.2:3b',
      local_vision_model: 'qwen3.5:0.8b', whisper_cli: '', whisper_model: '',
      cloud_base_url: '', cloud_model: '', cloud_api_key: ''
    };
    if (cmd === 'ask_companion') {
      if (args.prompt === 'fail') throw 'Ollama unavailable';
      if (args.prompt === 'markdown') {
        callbacks.get(args.chunks.id)({ index: 0, message: '## Build status' });
        await new Promise(resolve => setTimeout(resolve, 100));
        return {text: ['## Build status', '**fixed** with `npm i`', '- one', '- two', '',
          '1. first', '2. second', '', '> quoted', '',
          '<b>raw</b> and [docs](https://example.org/x)', '', '```', 'let ok = true;', '```'].join(String.fromCharCode(10)),
          local: true, model: 'llama3.2:3b'};
      }
      callbacks.get(args.chunks.id)({ index: 0, message: "The build failed" });
      await new Promise(resolve => setTimeout(resolve, 350));
      return {text: 'The build failed because a dependency is missing.', local: args.action !== 'reason', model: args.action === 'reason' ? 'cloud-model' : 'llama3.2:3b'};
    }
    if (cmd === 'transcribe_voice') return 'what is on screen';
    if (cmd === 'clipboard_history') return ['{"one":1}', 'second'];
    if (cmd === 'read_link') return {html: true, body: '<script>ignore()</script><main><p>Page text</p></main>'};
    if (cmd === 'decode_drop') return {name: args.name, text: atob(args.data)};
    if (cmd === 'capture_screen') return {name: 'Shared screen', text: '', image: {mime: 'image/png', data: 'AA=='}};
    if (cmd === 'share_window') return 'Calculator';
    if (cmd === 'propose_mouse') return {id: 5, action: 'click', x: 5000, y: 2500, label: 'Open Calculator',
      image: {mime: 'image/png', data: 'AA=='}, model: 'Windows UI Automation', local: !args.cloud, target_source: 'named control'};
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
            avatar.click()
            question = page.get_by_role("textbox", name="Question or instruction")
            expect(question).to_be_focused()
            page.wait_for_function("""() => calls.some(({cmd, args}) =>
                cmd === 'set_expanded' && args.expanded && args.height >= 100 && args.width === 360 && args.activate)""")
            page.set_viewport_size({"width": 360, "height": 76})
            assert page.locator(".card").evaluate("el => el.offsetHeight > innerHeight")
            assert page.locator("#root").evaluate("el => el.scrollHeight > el.clientHeight")
            page.set_viewport_size({"width": 360, "height": 560})
            expect(page.locator('.avatar-mini [data-emotion="listening"]')).to_be_visible()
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
            page.evaluate("fireNova('nova-attachment', {Ok: {name: 'Snipped text', text: '', image: {mime: 'image/png', data: 'AA=='}}})")
            expect(page.locator(".context-image")).to_have_count(1)
            expect(page.get_by_role("button", name="Explain", exact=True)).to_be_visible()
            page.get_by_role("button", name="Clear", exact=True).click()
            expect(page.locator(".context-image")).to_have_count(0)
            expect(page.get_by_role("button", name="Explain", exact=True)).to_have_count(0)
            page.get_by_label("Model routing").select_option("reason")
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
            expect(page.get_by_label("Local Ollama model")).to_have_value("llama3.2:3b")
            page.get_by_role("button", name="Test Ollama").click()
            expect(page.get_by_text("local-model replied: Nova ready")).to_be_visible()
            page.get_by_role("button", name="Test cloud").click()
            expect(page.get_by_text("cloud-model replied: Nova ready")).to_be_visible()
            assert page.locator(".card").evaluate("el => el.scrollWidth <= el.clientWidth")
            page.get_by_role("button", name="Save settings", exact=True).click()
            page.get_by_role("button", name="Tasks", exact=True).click()
            expect(page.get_by_label("Task goal")).to_be_visible()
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
            page.evaluate("fireNova('nova-selection', 'const total = price * count;')")
            expect(page.get_by_role("button", name="Explain", exact=True)).to_be_visible()
            expect(page.get_by_role("button", name="Fix grammar", exact=True)).to_have_count(0)
            page.get_by_role("button", name="Dismiss selection actions").click()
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
            page.get_by_role("button", name="Share this display").click()
            expect(page.get_by_text("Display sharing on", exact=False)).to_be_visible()
            question.fill("What is on screen?")
            question.press("Enter")
            expect(page.get_by_text("The build failed because a dependency is missing.")).to_be_visible()
            assert page.evaluate("calls.filter(c => c.cmd === 'ask_companion').at(-1).args.image.data === 'AA=='")
            page.get_by_role("button", name="Stop sharing").click()
            expect(page.get_by_role("button", name="Share this display")).to_be_visible()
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
            page.evaluate("fireNova('nova-voice', true)")
            expect(page.locator(".recording-status")).to_be_visible()
            page.evaluate("fireNova('nova-voice', false)")
            expect(page.locator(".recording-status")).to_have_count(0)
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
            assert not errors, errors
            browser.close()
    finally:
        server.shutdown()
    print("PASS: expansion, streaming, screen sharing, snip commands, provider tests, mouse approval, sprites, context, clipboard, settings and tasks")


if __name__ == "__main__":
    main()
