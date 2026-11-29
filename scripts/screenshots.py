"""Regenerates the README captures from the built frontend, on the shared navy backdrop.

Run npm run build first, then python scripts/screenshots.py. Needs Pillow, the Python
playwright package and Microsoft Edge - the same stack scripts/smoke_companion.py uses, whose
mocked Tauri IPC answers the model calls. docs/screenshots/backdrop.png is the backdrop the
panel is centred on; it is an input, never rewritten here.

The panels are captured at the width the app gives them (360 px) and composited at 640x520, so
the two images in README.md share one background and one panel position.
"""

import functools
import http.server
import io
import threading
from pathlib import Path

from PIL import Image
from playwright.sync_api import sync_playwright

import smoke_companion

ROOT = Path(__file__).resolve().parents[1]
SHOTS = ROOT / "docs" / "screenshots"
CANVAS = (640, 560)
WIDTH = 360
PAD = 14  # room for the panel's shadow, included in the clip and pasted back with it

# The board a user is looking at halfway through a task: one step done, two to go.
TASK = {
    "tasks": [
        {
            "id": 1,
            "goal": "Ship the README",
            "cursor": 1,
            "note": "Done. That counts.",
            "history": [1],
            "steps": [
                {"id": 1, "text": "Add the new screenshots", "done": True},
                {"id": 2, "text": "Verify the README", "done": False},
                {"id": 3, "text": "Push to main", "done": False},
            ],
        }
    ],
    "active": 1,
}


def companion(page):
    box = page.get_by_role("textbox", name="Question or instruction")
    box.fill("Why did my build fail?")
    box.press("Enter")
    # The reply streams: wait for the last word, not for the bubble to exist, or the capture
    # catches "The build failed" and stops there.
    page.wait_for_function(
        "document.querySelector('.reply-text')?.textContent.includes('dependency is missing')"
    )


def tasks(page):
    # The board arrives the same way Rust sends it, so the tab renders a real one rather than a
    # hand-built DOM.
    page.evaluate("board => fireNova('nova-tasks', board)", TASK)
    page.get_by_role("button", name="Tasks", exact=True).click()
    page.wait_for_selector(".task-card")


def capture(browser, port, prepare):
    page = browser.new_page(viewport={"width": WIDTH, "height": 560}, reduced_motion="reduce")
    page.add_init_script(smoke_companion.MOCK)
    page.goto(f"http://127.0.0.1:{port}")
    page.get_by_role("button", name="Open NovaStars").click()
    prepare(page)
    box = page.locator(".card").bounding_box()
    clip = {
        "x": max(0, box["x"] - PAD),
        "y": max(0, box["y"] - PAD),
        "width": min(WIDTH - max(0, box["x"] - PAD), box["width"] + 2 * PAD),
        "height": box["height"] + 2 * PAD,
    }
    panel = Image.open(io.BytesIO(page.screenshot(clip=clip, omit_background=True)))
    page.close()
    return panel, box, clip


def compose(panel, box, clip, name):
    canvas = Image.open(SHOTS / "backdrop.png").convert("RGB")
    left = (CANVAS[0] - box["width"]) / 2 - (box["x"] - clip["x"])
    top = (CANVAS[1] - box["height"]) / 2 - (box["y"] - clip["y"])
    canvas.paste(panel.convert("RGBA"), (round(left), round(top)), panel.convert("RGBA"))
    canvas.save(SHOTS / name, optimize=True)
    print(f"{name}: panel {round(box['width'])}x{round(box['height'])} at {round(left)},{round(top)}")


def main():
    handler = functools.partial(smoke_companion.QuietHandler, directory=str(ROOT / "dist"))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(channel="msedge", headless=True)
            for prepare, name in ((companion, "companion.png"), (tasks, "tasks.png")):
                compose(*capture(browser, server.server_port, prepare), name)
            browser.close()
    finally:
        server.shutdown()


if __name__ == "__main__":
    main()
