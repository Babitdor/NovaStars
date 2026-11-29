//! Screen tools for the agent: `screenshot` (see the screen), `draw` (mark it up), and
//! `act_in_app` (type or click for real). Marks are 0–10000 positions inside the captured
//! region — the same convention the vision mouse flow already uses — so one mapping serves both.
//!
//! Like the drawing overlay page, nothing model-written runs here: the model emits validated
//! data structures, Rust resolves them to desktop points, and the overlay renders shapes only.

use serde_json::Value;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::RECT;

use crate::tools::Outcome;

/// How long on-screen marks stay before fading, and how many one call may carry.
const MARK_TTL_MS: u64 = 15_000;
const MAX_MARKS: usize = 12;

const KINDS: &[&str] = &["point", "ring", "frame", "underline", "num", "label", "write"];

/// Captures the monitor under the cursor and hands the image back as the tool result, so a
/// vision-capable model can aim pixel marks at what it just saw. Whether the model can actually
/// see the image is the loop's decision — it shapes the tool message per provider.
pub(crate) fn screenshot(app: &AppHandle) -> Result<Outcome, String> {
    let region = crate::screen::monitor_under_cursor()?;
    let frame = crate::screen::Frame::capture(region, 1440)?;
    let image = frame.image()?;
    crate::screen::remember_shot(app, region);
    Ok(Outcome {
        image: Some(image),
        content: "Captured the screen. Positions for `draw` and `act_in_app` are 0-10000 \
relative to this image: 0,0 is its top-left, 10000,10000 its bottom-right. You can also place a \
mark with \"find\": some text that is visible on screen."
            .into(),
    })
}

/// Resolves and draws a set of marks. `find` marks are located by OCR on a fresh capture of the
/// last screenshot's region; explicit positions resolve against the remembered screenshot.
pub(crate) fn draw(app: &AppHandle, args: &Value) -> Result<Outcome, String> {
    let marks = args
        .get("marks")
        .and_then(|marks| marks.as_array())
        .ok_or("The `draw` tool needs a `marks` array.")?;
    if marks.is_empty() {
        return Err("The `marks` array is empty — say what to draw, or skip the call.".into());
    }
    if marks.len() > MAX_MARKS {
        return Err(format!("Draw at most {MAX_MARKS} marks in one call."));
    }
    let base = crate::screen::last_shot_region(app)
        .ok_or("No screenshot to draw on. Call `screenshot` first.")?;
    let resolved = marks
        .iter()
        .enumerate()
        .map(|(index, mark)| resolve_mark(mark, index, base))
        .collect::<Result<Vec<_>, String>>()?;
    emit_marks(app, &resolved, MARK_TTL_MS);
    let count = resolved.len();
    Ok(Outcome {
        content: format!(
            "Drew {count} mark{} on the screen for about {} seconds.",
            if count == 1 { "" } else { "s" },
            MARK_TTL_MS / 1000
        ),
        image: None,
    })
}

/// Types into the app that was in front, or clicks a real mouse button at a resolved position.
/// Both are actions: they only exist when the user allowed them, and they ask first.
pub(crate) fn act(
    app: &AppHandle,
    args: &Value,
    allow_actions: bool,
    skip_allow: bool,
    confirm: &dyn Fn(&str, &str) -> bool,
) -> Result<Outcome, String> {
    let click = args.get("click");
    let text = args
        .get("type")
        .and_then(|kind| kind.get("text"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .unwrap_or_default();
    let click = click.filter(|click| !click.is_null());
    if click.is_none() && text.is_empty() {
        return Err(
            "The `act_in_app` tool needs a `click` with x and y, or a `type` with text.".into(),
        );
    }
    if !allow_actions {
        return Ok(Outcome {
            content: "Acting in apps is switched off. The user can allow actions in Setup.".into(),
            image: None,
        });
    }
    if let Some(click) = click {
        let label = click
            .get("label")
            .and_then(|value| value.as_str())
            .unwrap_or("a control")
            .trim();
        let label = if label.is_empty() { "a control" } else { label };
        // A destructive-looking label always asks, even when every confirmation is skipped.
        let must_ask = !skip_allow || crate::safety::is_risky_click(label);
        if must_ask && !confirm(&format!("click \u{201c}{label}\u{201d} on screen?"), "") {
            return Ok(Outcome {
                content: "The user said no, so the click did not happen.".into(),
                image: None,
            });
        }
        let base = crate::screen::last_shot_region(app)
            .ok_or("No screenshot to click against. Call `screenshot` first.")?;
        let (x, y) = position(click, "the click")?;
        crate::screen::click_confirmed(app, base, x, y)
            .map_err(|error| format!("The click at {label} did not happen: {error}"))?;
        if text.is_empty() {
            return Ok(Outcome {
                content: format!("Clicked \u{201c}{label}\u{201d}."),
                image: None,
            });
        }
    }
    let limit = 2000;
    if text.chars().count() > limit {
        return Err(format!("Type at most {limit} characters in one call."));
    }
    crate::desktop::type_into_previous(app, text).map_err(|error| format!("The typing did not happen: {error}"))?;
    Ok(Outcome {
        content: format!("Typed {} characters into the app in front.", text.chars().count()),
        image: None,
    })
}

/// One resolved mark: a desktop point (plus optional second point or extent) ready to be
/// projected into whichever overlay's monitor contains it.
struct ResolvedMark {
    kind: String,
    x: i32,
    y: i32,
    x2: Option<i32>,
    y2: Option<i32>,
    w: Option<i32>,
    h: Option<i32>,
    text: Option<String>,
    n: Option<u32>,
}

fn resolve_mark(mark: &Value, index: usize, base: RECT) -> Result<ResolvedMark, String> {
    let kind = mark
        .get("kind")
        .and_then(|kind| kind.as_str())
        .unwrap_or_default();
    if !KINDS.contains(&kind) {
        return Err(format!(
            "Mark {index}: unknown kind {kind:?}. Use one of {}.",
            KINDS.join(", ")
        ));
    }
    let needs = |field: &str| -> Result<(), String> {
        Err(format!(
            "Mark {index} ({kind}) needs a {field} field. Example: {{\u{22}{kind}\u{22}: …}} with {field}."
        ))
    };
    // `find` targets win: the mark lands on the first screen line containing the text, read on a
    // fresh capture of the same region so the position matches what is on screen right now.
    let (x, y) = if let Some(find) = mark.get("find").and_then(|value| value.as_str()) {
        let find = find.trim();
        if find.is_empty() {
            return Err(format!("Mark {index}: \u{22}find\u{22} is empty — give the visible text to look for."));
        }
        let frame = crate::screen::Frame::capture(base, 1440)?;
        let lines = crate::desktop::ocr_lines_bgra(&frame.pixels, frame.width, frame.height)
            .map_err(|error| format!("Screen OCR failed: {error}"))?;
        let lowered = find.to_ascii_lowercase();
        let Some(line) = lines.iter().find(|line| line.text.to_ascii_lowercase().contains(&lowered)) else {
            return Err(format!(
                "Mark {index}: no screen text contains {find:?}. Read the screenshot again and try different wording."
            ));
        };
        // The OCR rect is in captured pixels; normalized 0-10000 keeps one mapping everywhere.
        let normalize = |value: i32, length: i32| {
            ((i64::from(value) * 10000) / i64::from(length.max(1) - 1)).clamp(0, 10000) as u32
        };
        let cx = normalize(line.x + line.w / 2, frame.width);
        let cy = normalize(line.y + line.h / 2, frame.height);
        (cx, cy)
    } else {
        position(mark, &format!("mark {index} ({kind})"))?
    };
    let desktop = crate::screen::desktop_point(base, x, y);
    let optional_point = |field: &str| -> Result<Option<(i32, i32)>, String> {
        match mark.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => {
                let (px, py) = position(value, &format!("mark {index} ({kind}) {field}"))?;
                let second = crate::screen::desktop_point(base, px, py);
                Ok(Some((second.x, second.y)))
            }
        }
    };
    let extent = |field: &str| -> Result<Option<i32>, String> {
        match mark.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => {
                let value = value.as_u64().ok_or_else(|| {
                    format!("Mark {index} ({kind}): {field} must be a whole number between 0 and 10000.")
                })?;
                if value > 10000 {
                    return Err(format!(
                        "Mark {index} ({kind}): {field} is {value}, but positions run 0-10000."
                    ));
                }
                Ok(Some(value as i32))
            }
        }
    };
    let text = match mark.get("text").and_then(|value| value.as_str()) {
        None => None,
        Some(text) => {
            let text = text.trim();
            if text.chars().count() > 80 {
                return Err(format!("Mark {index}: keep the {kind} text under 80 characters."));
            }
            (!text.is_empty()).then(|| text.to_string())
        }
    };
    let n = match mark.get("n") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let n = value.as_u64().filter(|n| (1..=9).contains(n)).ok_or_else(|| {
                format!("Mark {index} ({kind}): n must be a step number between 1 and 9.")
            })? as u32;
            Some(n)
        }
    };
    match kind {
        "underline" if optional_point("x2")?.is_none() => needs("x2 (and y2)")?,
        "frame" if extent("w")?.is_none() || extent("h")?.is_none() => needs("w and h")?,
        "label" | "write" if text.is_none() => needs("text")?,
        "num" if n.is_none() => needs("n (1-9)")?,
        _ => {}
    }
    Ok(ResolvedMark {
        kind: kind.to_string(),
        x: desktop.x,
        y: desktop.y,
        x2: optional_point("x2")?.map(|(x, _)| x),
        y2: optional_point("y2")?.map(|(_, y)| y),
        w: extent("w")?,
        h: extent("h")?,
        text,
        n,
    })
}

fn position(value: &Value, what: &str) -> Result<(u32, u32), String> {
    let read = |field: &str| -> Result<u32, String> {
        let number = value.get(field).and_then(|v| {
            v.as_u64().or_else(|| {
                v.as_f64()
                    .filter(|f| f.is_finite() && *f >= 0.0 && *f <= 10000.0)
                    .map(|f| f as u64)
            })
        });
        number
            .filter(|n| *n <= 10000)
            .map(|n| n as u32)
            .ok_or_else(|| format!("{what}: {field} must be a number between 0 and 10000."))
    };
    Ok((read("x")?, read("y")?))
}

/// Projects the resolved marks into each overlay's own monitor and emits there, so a window
/// only ever renders the shapes that fall on the display it covers.
fn emit_marks(app: &AppHandle, marks: &[ResolvedMark], ttl_ms: u64) {
    for (index, monitor) in crate::screen::monitors().into_iter().enumerate() {
        let mut local = Vec::new();
        for mark in marks {
            let inside = |point: (i32, i32)| {
                point.0 >= monitor.left
                    && point.0 < monitor.right
                    && point.1 >= monitor.top
                    && point.1 < monitor.bottom
            };
            if !inside((mark.x, mark.y)) {
                continue;
            }
            let normalize = |value: i32, start: i32, end: i32| -> u32 {
                let extent = (end - start - 1).max(1);
                (((i64::from(value) - i64::from(start)) * 10000) / i64::from(extent)).clamp(0, 10000)
                    as u32
            };
            let mut payload = serde_json::json!({
                "kind": mark.kind,
                "x": normalize(mark.x, monitor.left, monitor.right),
                "y": normalize(mark.y, monitor.top, monitor.bottom),
            });
            if let Some(x2) = mark.x2 {
                payload["x2"] = serde_json::json!(normalize(x2, monitor.left, monitor.right));
            }
            if let Some(y2) = mark.y2 {
                payload["y2"] = serde_json::json!(normalize(y2, monitor.top, monitor.bottom));
            }
            if let Some(w) = mark.w {
                payload["w"] = serde_json::json!(w);
            }
            if let Some(h) = mark.h {
                payload["h"] = serde_json::json!(h);
            }
            if let Some(text) = &mark.text {
                payload["text"] = serde_json::json!(text);
            }
            if let Some(n) = mark.n {
                payload["n"] = serde_json::json!(n);
            }
            local.push(payload);
        }
        if local.is_empty() {
            continue;
        }
        let _ = app.emit_to(
            format!("overlay-{index}"),
            "nova-draw",
            serde_json::json!({ "marks": local, "ttl": ttl_ms }),
        );
    }
}
