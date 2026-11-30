import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { theme } from "./theme";

// One mark the agent drew. Positions (and w, h) are 0-10000 of THIS overlay's monitor — Rust
// already projected them, so nothing here knows the desktop geometry. Shapes and text only:
// nothing model-written ever runs as code.
type Mark = {
  kind: string;
  x: number; y: number; x2?: number; y2?: number; w?: number; h?: number;
  text?: string; n?: number; tone?: string;
  /** The narration line, shown when it isn't spoken. */
  caption?: string;
  items?: string[];
  points?: [number, number][];
  nodes?: { id: string; text: string; x: number; y: number }[];
  links?: { from: string; to: string; text?: string }[];
};
type Placed = Mark & { start: number };

// One visual language: the overlay paints with the skin's tokens (see theme.ts), square
// plates and hairlines like the panel. Tones step through the same warm family.
const tones = (): Record<string, string> => {
  const t = theme();
  return { teal: t.accent, amber: "#e8a06a", coral: t.proof, lilac: "#c9b8d8", sky: t.text, lime: t.live, red: t.proof, white: t.text };
};
const HALO = () => `${theme().ground}d9`;
const PANEL = () => `${theme().panel}f0`;
const FONT = () => theme().body;
const STAGGER = 230, DURATION = 420, FADE = 500;

const ease = (t: number) => 1 - Math.pow(1 - Math.min(1, Math.max(0, t)), 3);

function wrap(ctx: CanvasRenderingContext2D, text: string, width: number) {
  const lines: string[] = [];
  for (const paragraph of text.split("\n")) {
    let line = "";
    for (const word of paragraph.split(/\s+/)) {
      const next = line ? `${line} ${word}` : word;
      if (ctx.measureText(next).width > width && line) { lines.push(line); line = word; } else line = next;
    }
    lines.push(line);
  }
  return lines;
}

function roundRect(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  void r;
  ctx.beginPath();
  ctx.rect(x, y, w, h);
}

/** A stroke revealed along its length: two slightly offset passes read as a pen, not a plotter. */
function pen(ctx: CanvasRenderingContext2D, width: number, path: () => void) {
  for (const [offset, alpha] of [[0, 0.95], [1.3, 0.4]] as const) {
    ctx.save();
    ctx.globalAlpha *= alpha;
    ctx.lineWidth = width;
    ctx.translate(offset, -offset / 2);
    path();
    ctx.restore();
  }
}

function polyline(ctx: CanvasRenderingContext2D, points: [number, number][], p: number) {
  const lengths = points.slice(1).map((pt, i) => Math.hypot(pt[0] - points[i][0], pt[1] - points[i][1]));
  let left = lengths.reduce((a, b) => a + b, 0) * p;
  ctx.beginPath();
  ctx.moveTo(...points[0]);
  for (let i = 1; i < points.length && left > 0; i++) {
    const seg = lengths[i - 1], t = Math.min(1, left / Math.max(seg, 0.001));
    ctx.lineTo(points[i - 1][0] + (points[i][0] - points[i - 1][0]) * t, points[i - 1][1] + (points[i][1] - points[i - 1][1]) * t);
    left -= seg;
  }
  ctx.stroke();
  return points.length >= 2;
}

function arrowHead(ctx: CanvasRenderingContext2D, from: [number, number], to: [number, number], size = 14) {
  const angle = Math.atan2(to[1] - from[1], to[0] - from[0]);
  ctx.beginPath();
  ctx.moveTo(to[0], to[1]);
  ctx.lineTo(to[0] - size * Math.cos(angle - 0.45), to[1] - size * Math.sin(angle - 0.45));
  ctx.lineTo(to[0] - size * Math.cos(angle + 0.45), to[1] - size * Math.sin(angle + 0.45));
  ctx.closePath();
  ctx.fill();
}

function curve(a: [number, number], b: [number, number], bend = 0.22): [number, number][] {
  const mx = (a[0] + b[0]) / 2, my = (a[1] + b[1]) / 2, dx = b[0] - a[0], dy = b[1] - a[1];
  const c: [number, number] = [mx - dy * bend, my + dx * bend];
  return Array.from({ length: 25 }, (_, i) => {
    const t = i / 24;
    return [(1 - t) ** 2 * a[0] + 2 * (1 - t) * t * c[0] + t * t * b[0], (1 - t) ** 2 * a[1] + 2 * (1 - t) * t * c[1] + t * t * b[1]];
  });
}

function text(ctx: CanvasRenderingContext2D, value: string, x: number, y: number, size: number, color: string, weight = 600) {
  // Saved: the halo stroke must not leak into the lines drawn after a label.
  ctx.save();
  ctx.font = `${weight} ${size}px ${FONT()}`;
  ctx.textAlign = "left";
  ctx.textBaseline = "top";
  ctx.lineWidth = 4;
  ctx.strokeStyle = HALO();
  ctx.strokeText(value, x, y);
  ctx.fillStyle = color;
  ctx.fillText(value, x, y);
  ctx.restore();
}

/** A panel of wrapped text (note, callout) clamped onto the canvas; returns its box. */
function panel(ctx: CanvasRenderingContext2D, body: string, x: number, y: number, width: number, w: number, h: number, style: "note" | "dark", ink: string) {
  ctx.font = `500 15px ${FONT()}`;
  const lines = wrap(ctx, body, width - 24);
  const height = lines.length * 21 + 22;
  const bx = Math.min(Math.max(8, x), w - width - 8), by = Math.min(Math.max(8, y), h - height - 8);
  ctx.save();
  ctx.shadowColor = "rgba(0,0,0,0.35)";
  ctx.shadowBlur = 14;
  ctx.shadowOffsetY = 4;
  roundRect(ctx, bx, by, width, height, style === "note" ? 4 : 10);
  ctx.fillStyle = style === "note" ? theme().text : PANEL();
  ctx.fill();
  ctx.restore();
  if (style === "dark") { ctx.lineWidth = 1.5; ctx.strokeStyle = ink; roundRect(ctx, bx, by, width, height, 10); ctx.stroke(); }
  ctx.fillStyle = style === "note" ? theme().ground : theme().text;
  ctx.font = `500 15px ${FONT()}`;
  ctx.textBaseline = "top";
  lines.forEach((line, i) => ctx.fillText(line, bx + 12, by + 11 + i * 21));
  return { bx, by, width, height };
}

function drawMark(ctx: CanvasRenderingContext2D, m: Mark, p: number, w: number, h: number) {
  const X = (v = 0) => (v / 10000) * w, Y = (v = 0) => (v / 10000) * h;
  const ink = tones()[m.tone ?? "teal"] ?? theme().accent;
  const [x, y] = [X(m.x), Y(m.y)];
  ctx.strokeStyle = ink;
  ctx.fillStyle = ink;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  const reveal = ease(p);
  switch (m.kind) {
    case "point":
      ctx.beginPath(); ctx.arc(x, y, 6 * reveal, 0, Math.PI * 2); ctx.fill();
      break;
    case "target": {
      const r = 22 - 8 * reveal;
      ctx.lineWidth = 3; ctx.beginPath(); ctx.arc(x, y, r, 0, Math.PI * 2); ctx.stroke();
      ctx.beginPath(); ctx.arc(x, y, 3, 0, Math.PI * 2); ctx.fill();
      if (m.text) { ctx.globalAlpha *= reveal; text(ctx, m.text, x + 20, y - 26, 14, ink); }
      break;
    }
    case "ring": {
      const r = Math.max(20, Math.min(w, h) / 38);
      pen(ctx, 3.5, () => { ctx.beginPath(); ctx.ellipse(x, y, r + 3, r - 2, -0.2, -0.6, -0.6 + Math.PI * 2.1 * reveal); ctx.stroke(); });
      break;
    }
    case "frame": case "rect": case "circle": case "highlight": case "spotlight": {
      const [bw, bh] = [X(m.w), Y(m.h)];
      if (m.kind === "spotlight") {
        ctx.save();
        ctx.fillStyle = `rgba(5, 8, 26, ${0.6 * reveal})`;
        ctx.beginPath();
        ctx.rect(0, 0, w, h);
        ctx.rect(x - 6, y - 6, bw + 12, bh + 12);
        ctx.fill("evenodd");
        ctx.restore();
        ctx.lineWidth = 2; ctx.globalAlpha *= reveal; roundRect(ctx, x - 6, y - 6, bw + 12, bh + 12, 12); ctx.stroke();
      } else if (m.kind === "highlight") {
        ctx.save(); ctx.globalAlpha *= 0.28 * reveal; roundRect(ctx, x, y, bw, bh, 6); ctx.fill(); ctx.restore();
        ctx.lineWidth = 2; ctx.globalAlpha *= reveal; roundRect(ctx, x, y, bw, bh, 6); ctx.stroke();
      } else if (m.kind === "circle") {
        pen(ctx, 3.5, () => { ctx.beginPath(); ctx.ellipse(x + bw / 2, y + bh / 2, bw / 2 + 8, bh / 2 + 6, 0, -1.2, -1.2 + Math.PI * 2.08 * reveal); ctx.stroke(); });
      } else {
        const corners: [number, number][] = [[x, y], [x + bw, y], [x + bw, y + bh], [x, y + bh], [x, y]];
        pen(ctx, 3, () => polyline(ctx, corners, reveal));
      }
      break;
    }
    case "underline": case "strike": case "line": case "arrow": {
      const a: [number, number] = [x, y], b: [number, number] = [X(m.x2), Y(m.y2)];
      pen(ctx, m.kind === "strike" ? 3 : 3.5, () => polyline(ctx, [a, b], reveal));
      if (m.kind === "arrow" && p >= 0.85) arrowHead(ctx, a, b);
      break;
    }
    case "connect": {
      const points = curve([x, y], [X(m.x2), Y(m.y2)]);
      pen(ctx, 3, () => polyline(ctx, points, reveal));
      if (p >= 0.9) arrowHead(ctx, points[points.length - 2], points[points.length - 1]);
      break;
    }
    case "check": case "cross": {
      const s = 14;
      const strokes: [number, number][][] = m.kind === "check"
        ? [[[x - s, y], [x - s / 3, y + s * 0.7], [x + s, y - s * 0.8]]]
        : [[[x - s, y - s], [x + s, y + s]], [[x + s, y - s], [x - s, y + s]]];
      if (m.kind === "cross") ctx.strokeStyle = tones()[m.tone ?? "red"] ?? theme().proof;
      strokes.forEach((stroke, i) => pen(ctx, 4, () => polyline(ctx, stroke, Math.min(1, reveal * strokes.length - i))));
      break;
    }
    case "trace": {
      const points = (m.points ?? []).map(([px, py]) => [X(px), Y(py)] as [number, number]);
      if (points.length >= 2) pen(ctx, 3.5, () => polyline(ctx, points, reveal));
      break;
    }
    case "num": {
      const r = 14 * reveal;
      ctx.beginPath(); ctx.arc(x, y, r, 0, Math.PI * 2); ctx.fill();
      if (p > 0.5) {
        ctx.fillStyle = theme().ground; ctx.font = `bold 15px ${FONT()}`; ctx.textAlign = "center"; ctx.textBaseline = "middle";
        ctx.fillText(String(m.n ?? 1), x, y + 1);
      }
      break;
    }
    case "label": case "write":
      ctx.globalAlpha *= reveal;
      text(ctx, m.text ?? "", x, y, m.kind === "write" ? 22 : 15, ink, m.kind === "write" ? 600 : 700);
      break;
    case "note": {
      ctx.globalAlpha *= reveal;
      ctx.save();
      ctx.translate(x, y); ctx.rotate(-0.025); ctx.translate(-x, -y);
      panel(ctx, m.text ?? "", x, y + (1 - reveal) * 10, 260, w, h, "note", ink);
      ctx.restore();
      break;
    }
    case "callout": {
      const target: [number, number] = [X(m.x2), Y(m.y2)];
      ctx.save();
      ctx.globalAlpha *= reveal;
      const box = panel(ctx, m.text ?? "", x, y, 280, w, h, "dark", ink);
      ctx.restore();
      const from: [number, number] = [
        Math.min(Math.max(target[0], box.bx), box.bx + box.width),
        Math.min(Math.max(target[1], box.by), box.by + box.height),
      ];
      ctx.lineWidth = 2.5;
      polyline(ctx, [from, target], reveal);
      if (p > 0.8) { ctx.beginPath(); ctx.arc(target[0], target[1], 5, 0, Math.PI * 2); ctx.fill(); }
      break;
    }
    case "steps": {
      const items = m.items ?? [];
      ctx.font = `500 14px ${FONT()}`;
      const width = 300, rows = items.map((item) => wrap(ctx, item, width - 56));
      const height = rows.reduce((sum, lines) => sum + lines.length * 19 + 10, 16);
      const bx = Math.min(Math.max(8, x), w - width - 8), by = Math.min(Math.max(8, y), h - height - 8);
      ctx.save(); ctx.globalAlpha *= Math.min(1, reveal * 2);
      roundRect(ctx, bx, by, width, height, 12); ctx.fillStyle = PANEL(); ctx.fill();
      ctx.lineWidth = 1.5; ctx.strokeStyle = ink; ctx.stroke();
      ctx.restore();
      let cy = by + 12;
      rows.forEach((lines, i) => {
        const shown = Math.min(1, Math.max(0, reveal * items.length - i));
        ctx.save(); ctx.globalAlpha *= shown;
        ctx.fillStyle = ink; ctx.beginPath(); ctx.arc(bx + 22, cy + 9, 11, 0, Math.PI * 2); ctx.fill();
        ctx.fillStyle = theme().ground; ctx.font = `bold 12px ${FONT()}`; ctx.textAlign = "center"; ctx.textBaseline = "middle";
        ctx.fillText(String(i + 1), bx + 22, cy + 10);
        ctx.fillStyle = theme().text; ctx.font = `500 14px ${FONT()}`; ctx.textAlign = "left"; ctx.textBaseline = "top";
        lines.forEach((line, j) => ctx.fillText(line, bx + 42, cy + j * 19));
        ctx.restore();
        cy += lines.length * 19 + 10;
      });
      break;
    }
    case "flow": {
      const nodes = (m.nodes ?? []).map((n) => {
        ctx.font = `600 14px ${FONT()}`;
        const bw = Math.min(200, ctx.measureText(n.text).width + 28), bh = 36;
        return { ...n, cx: X(n.x), cy: Y(n.y), bw, bh };
      });
      const byId = new Map(nodes.map((n) => [n.id, n]));
      const edge = (n: typeof nodes[number], toward: [number, number]): [number, number] => {
        const dx = toward[0] - n.cx, dy = toward[1] - n.cy;
        const scale = Math.min(Math.abs((n.bw / 2) / (dx || 0.001)), Math.abs((n.bh / 2) / (dy || 0.001)));
        return [n.cx + dx * scale, n.cy + dy * scale];
      };
      const linkP = Math.max(0, (reveal - 0.4) / 0.6);
      for (const link of m.links ?? []) {
        const a = byId.get(link.from), b = byId.get(link.to);
        if (!a || !b) continue;
        const from = edge(a, [b.cx, b.cy]), to = edge(b, [a.cx, a.cy]);
        ctx.lineWidth = 2.5;
        polyline(ctx, [from, to], linkP);
        if (linkP > 0.85) arrowHead(ctx, from, to, 11);
        if (link.text && linkP > 0.9) text(ctx, link.text, (from[0] + to[0]) / 2 + 6, (from[1] + to[1]) / 2 - 18, 12, ink, 600);
      }
      nodes.forEach((n, i) => {
        const shown = Math.min(1, Math.max(0, reveal * 2.2 - i * 0.25));
        ctx.save(); ctx.globalAlpha *= shown;
        roundRect(ctx, n.cx - n.bw / 2, n.cy - n.bh / 2, n.bw, n.bh, 10);
        ctx.fillStyle = PANEL(); ctx.fill(); ctx.lineWidth = 2; ctx.strokeStyle = ink; ctx.stroke();
        ctx.fillStyle = theme().text; ctx.font = `600 14px ${FONT()}`; ctx.textAlign = "center"; ctx.textBaseline = "middle";
        ctx.fillText(n.text, n.cx, n.cy + 1, n.bw - 12);
        ctx.restore();
      });
      break;
    }
  }
  // Narration with read-aloud off: the line Nova would have said sits beside its mark.
  if (m.caption && p > 0.4) {
    ctx.save();
    ctx.globalAlpha *= ease((p - 0.4) / 0.6);
    const box = ["frame", "rect", "highlight", "spotlight", "circle"].includes(m.kind);
    ctx.font = `500 14px ${FONT()}`;
    const lines = wrap(ctx, m.caption, 320);
    lines.forEach((line, k) => text(ctx, line, box ? x : x + 18, (box ? y + Y(m.h) + 8 : y + 16) + k * 19, 14, theme().text, 500));
    ctx.restore();
  }
}

/** The per-monitor drawing surface: click-through and transparent; marks animate in, then fade. */
export default function Overlay() {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [count, setCount] = useState(0);
  const marks = useRef<Placed[]>([]);
  const until = useRef(0);
  const frame = useRef(0);

  useEffect(() => {
    const render = () => {
      frame.current = 0;
      const element = canvas.current;
      const ctx = element?.getContext("2d");
      if (!element || !ctx) return;
      if (element.width !== element.clientWidth || element.height !== element.clientHeight) {
        element.width = element.clientWidth;
        element.height = element.clientHeight;
      }
      ctx.clearRect(0, 0, element.width, element.height);
      const now = performance.now();
      if (now >= until.current) { marks.current = []; setCount(0); return; }
      const fade = Math.min(1, (until.current - now) / FADE);
      // A spotlight dims everything else, so it goes under the other marks.
      const ordered = [...marks.current].sort((a, b) => Number(b.kind === "spotlight") - Number(a.kind === "spotlight"));
      let animating = fade < 1;
      for (const mark of ordered) {
        const p = Math.min(1, Math.max(0, (now - mark.start) / DURATION));
        if (p <= 0) { animating = true; continue; }
        if (p < 1) animating = true;
        ctx.save();
        ctx.globalAlpha = fade;
        drawMark(ctx, mark, p, element.width, element.height);
        ctx.restore();
      }
      if (animating) frame.current = requestAnimationFrame(render);
      else frame.current = window.setTimeout(render, until.current - now - FADE) as unknown as number;
    };
    const schedule = () => {
      cancelAnimationFrame(frame.current);
      window.clearTimeout(frame.current);
      frame.current = requestAnimationFrame(render);
    };
    const clear = () => {
      marks.current = [];
      until.current = 0;
      setCount(0);
      schedule();
    };
    const subscriptions = [
      listen<{ marks: Mark[]; ttl: number; append?: boolean }>("nova-draw", ({ payload }) => {
        const now = performance.now();
        const kept = payload.append ? marks.current : [];
        const last = kept.reduce((latest, mark) => Math.max(latest, mark.start), now - STAGGER);
        const added = payload.marks.map((mark, i) => ({ ...mark, start: Math.max(now, last + STAGGER) + i * STAGGER }));
        marks.current = [...kept, ...added];
        until.current = Math.max(payload.append ? until.current : 0, now + added.length * STAGGER + (payload.ttl || 20000));
        setCount(marks.current.length);
        schedule();
      }),
      listen("nova-dismiss", clear),
      getCurrentWindow().onResized(schedule),
    ];
    return () => {
      cancelAnimationFrame(frame.current);
      window.clearTimeout(frame.current);
      void Promise.all(subscriptions).then((unlisten) => unlisten.forEach((off) => off()));
    };
  }, []);

  return (
    <div className="overlay-root" aria-hidden="true">
      <canvas ref={canvas} className="overlay-canvas" />
      {/* Marks-count is what the smoke test can read; the canvas itself carries no text. */}
      <div className="overlay-status" role="status">{count === 0 ? "" : `${count} marks`}</div>
    </div>
  );
}
