import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

// One mark the agent drew. Positions are 0-10000 inside THIS overlay's monitor — the Rust side
// already projected them per monitor, so nothing here knows the desktop geometry.
type Mark = {
  kind: "point" | "ring" | "frame" | "underline" | "num" | "label" | "write";
  x: number;
  y: number;
  x2?: number;
  y2?: number;
  w?: number;
  h?: number;
  text?: string;
  n?: number;
};

// Teal pen on any screen content; the halo keeps text readable on dark and light alike.
const INK = "#2dd4bf";
const HALO = "rgba(8, 13, 35, 0.85)";

/** Draws like a hand: two slightly offset passes make the stroke read as a pen, not a plotter. */
function strokePath(context: CanvasRenderingContext2D, path: () => void, width: number) {
  for (const [offset, alpha] of [[0, 0.9], [1.4, 0.45]] as const) {
    context.globalAlpha = alpha;
    context.lineWidth = width;
    context.save();
    context.translate(offset, -offset / 2);
    path();
    context.restore();
  }
  context.globalAlpha = 1;
}

function drawMark(context: CanvasRenderingContext2D, mark: Mark, width: number, height: number) {
  const px = (at: number) => (at / 10000) * width;
  const py = (at: number) => (at / 10000) * height;
  context.strokeStyle = INK;
  context.fillStyle = INK;
  context.lineCap = "round";
  context.lineJoin = "round";

  switch (mark.kind) {
    case "point": {
      const [x, y] = [px(mark.x), py(mark.y)];
      strokePath(context, () => {
        context.beginPath();
        context.arc(x, y, 5, 0, Math.PI * 2);
        context.fill();
      }, 2);
      break;
    }
    case "ring": {
      const [x, y] = [px(mark.x), py(mark.y)];
      const radius = Math.max(18, Math.min(width, height) / 40);
      strokePath(context, () => {
        // Two hand-wobbled arcs read as a circle someone drew, not a compass.
        for (const [start, sweep, wobble] of [[-0.4, Math.PI * 1.15, 2], [Math.PI * 0.85, Math.PI * 1.05, -2]] as const) {
          context.beginPath();
          context.ellipse(x + wobble, y, radius + wobble, radius - wobble, 0, start, start + sweep);
          context.stroke();
        }
      }, 3.5);
      break;
    }
    case "frame": {
      const [x, y] = [px(mark.x), py(mark.y)];
      const [w, h] = [px(mark.w ?? 0), py(mark.h ?? 0)];
      strokePath(context, () => {
        context.strokeRect(x, y, w, h);
      }, 3);
      break;
    }
    case "underline": {
      const [x, y] = [px(mark.x), py(mark.y)];
      const [x2, y2] = [px(mark.x2 ?? mark.x), py(mark.y2 ?? mark.y)];
      strokePath(context, () => {
        context.beginPath();
        context.moveTo(x, y);
        context.lineTo(x2, y2);
        context.stroke();
      }, 3.5);
      break;
    }
    case "num": {
      const [x, y] = [px(mark.x), py(mark.y)];
      const radius = 13;
      context.beginPath();
      context.arc(x, y, radius, 0, Math.PI * 2);
      context.fill();
      context.fillStyle = "#0b1226";
      context.font = "bold 15px 'Segoe UI', system-ui, sans-serif";
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(String(mark.n ?? 1), x, y + 1);
      break;
    }
    case "label":
    case "write": {
      const [x, y] = [px(mark.x), py(mark.y)];
      const size = mark.kind === "write" ? 22 : 15;
      context.font = `${mark.kind === "write" ? "600 " : "bold "}${size}px 'Segoe UI', system-ui, sans-serif`;
      context.textAlign = "left";
      context.textBaseline = "top";
      context.lineWidth = 4;
      context.strokeStyle = HALO;
      context.strokeText(mark.text ?? "", x, y);
      context.fillText(mark.text ?? "", x, y);
      break;
    }
  }
}

/** The per-monitor drawing surface: click-through, transparent, marks only, no model-written code. */
export default function Overlay() {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [count, setCount] = useState(0);
  const expiry = useRef<number | undefined>(undefined);
  // The marks stay so a monitor resize (scale change, reposition) can redraw them normalized.
  const last = useRef<{ marks: Mark[]; ttl: number }>({ marks: [], ttl: 15000 });

  useEffect(() => {
    const clear = () => {
      const element = canvas.current;
      const context = element?.getContext("2d");
      if (element && context) context.clearRect(0, 0, element.width, element.height);
      setCount(0);
      window.clearTimeout(expiry.current);
    };

    const draw = (marks: Mark[], ttl: number) => {
      const element = canvas.current;
      const context = element?.getContext("2d");
      if (!element || !context) return;
      const resize = () => {
        element.width = element.clientWidth;
        element.height = element.clientHeight;
      };
      resize();
      clear();
      for (const mark of marks) drawMark(context, mark, element.width, element.height);
      setCount(marks.length);
      window.clearTimeout(expiry.current);
      expiry.current = window.setTimeout(clear, ttl || 15000);
    };

    // A resize (the monitor's own scale change, or the window being repositioned) invalidates the
    // canvas backing store, so marks redraw from the normalized coordinates they arrived with.
    const subscriptions = [
      listen<{ marks: Mark[]; ttl: number }>("nova-draw", ({ payload }) => {
        last.current = payload;
        draw(payload.marks, payload.ttl);
      }),
      listen("nova-dismiss", clear),
      getCurrentWindow().onResized(() => {
        if (last.current.marks.length) draw(last.current.marks, last.current.ttl);
      }),
    ];
    return () => { void Promise.all(subscriptions).then((unlisten) => unlisten.forEach((off) => off())); };
  }, []);

  return (
    <div className="overlay-root" aria-hidden="true">
      <canvas ref={canvas} className="overlay-canvas" />
      {/* Marks-count is what the smoke test can read; the canvas itself carries no text. */}
      <div className="overlay-status" role="status">{count === 0 ? "" : `${count} marks`}</div>
    </div>
  );
}
