import { useEffect, useRef, useState, type PointerEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Icon, MousePointerClick } from "./icons";

export type ScreenImage = { mime: string; data: string };
export const imageSource = (image: ScreenImage) => `data:${image.mime};base64,${image.data}`;
type Point = { x: number; y: number };

export function Snip() {
  const [image, setImage] = useState<ScreenImage>();
  const [selection, setSelection] = useState<{ start: Point; end: Point }>();
  const start = useRef<Point | undefined>(undefined);

  useEffect(() => {
    const subscription = listen<ScreenImage>("nova-snip-frame", ({ payload }) => {
      start.current = undefined;
      setSelection(undefined);
      setImage(payload);
    });
    const cancel = (event: KeyboardEvent) => {
      if (event.key === "Escape") void invoke("finish_snip", { bounds: null });
    };
    window.addEventListener("keydown", cancel);
    return () => {
      window.removeEventListener("keydown", cancel);
      void subscription.then((unlisten) => unlisten());
    };
  }, []);

  const point = (event: PointerEvent<HTMLElement>): Point => {
    const rect = event.currentTarget.getBoundingClientRect();
    const ratio = (value: number, size: number) => Math.round(Math.max(0, Math.min(1, value / size)) * 10000);
    return { x: ratio(event.clientX - rect.left, rect.width), y: ratio(event.clientY - rect.top, rect.height) };
  };

  const bounds = selection && {
    x: [Math.min(selection.start.x, selection.end.x), Math.max(selection.start.x, selection.end.x)],
    y: [Math.min(selection.start.y, selection.end.y), Math.max(selection.start.y, selection.end.y)],
  };
  return <main className="snip-screen" aria-label="Select screen region"
    onPointerDown={(event) => {
      if (!image || event.button !== 0) return;
      const origin = point(event);
      event.currentTarget.setPointerCapture(event.pointerId);
      start.current = origin;
      setSelection({ start: origin, end: origin });
    }}
    onPointerMove={(event) => {
      if (start.current) setSelection({ start: start.current, end: point(event) });
    }}
    onPointerUp={(event) => {
      if (!start.current) return;
      const origin = start.current;
      const end = point(event);
      start.current = undefined;
      setSelection(undefined);
      void invoke("finish_snip", { bounds: {
        x: [Math.min(origin.x, end.x), Math.max(origin.x, end.x)],
        y: [Math.min(origin.y, end.y), Math.max(origin.y, end.y)],
      } });
    }}
    onPointerCancel={() => { start.current = undefined; setSelection(undefined); }}>
    {image && <img src={imageSource(image)} alt="" draggable={false} />}
    {bounds ? <div className="snip-box" style={{
      left: `${bounds.x[0] / 100}%`, top: `${bounds.y[0] / 100}%`,
      width: `${(bounds.x[1] - bounds.x[0]) / 100}%`,
      height: `${(bounds.y[1] - bounds.y[0]) / 100}%`,
    }} /> : <div className="snip-dim" />}
    <div className="snip-hint">Drag to snip a region · Esc to cancel
      <button onPointerDown={(event) => event.stopPropagation()} onClick={() => void invoke("finish_snip", { bounds: null })}>Cancel</button>
    </div>
  </main>;
}

type Proposal = {
  id: number; image: ScreenImage; x: number; y: number;
  label: string; local: boolean; model: string; action: "click" | "move" | null;
  target_source?: string;
};

export function MouseControls({ disabled }: { disabled: boolean }) {
  const [task, setTask] = useState("");
  const [cloud, setCloud] = useState(false);
  const [proposal, setProposal] = useState<Proposal>();
  const [waiting, setWaiting] = useState(false);
  const [status, setStatus] = useState("");
  const version = useRef(0);

  const cancel = () => {
    version.current++;
    setProposal(undefined);
    setWaiting(false);
    setStatus("");
    void invoke("cancel_mouse");
  };
  useEffect(() => () => { version.current++; void invoke("cancel_mouse"); }, []);

  const run = async (action: "preview" | "approve") => {
    const current = ++version.current;
    const id = proposal?.id;
    setProposal(undefined);
    setStatus("");
    setWaiting(true);
    try {
      if (action === "preview") {
        const result = await invoke<Proposal>("propose_mouse", { task, cloud });
        if (version.current === current) setProposal(result);
      } else {
        await invoke("perform_mouse", { id });
        if (version.current === current) setStatus("Action complete. Preview again if there’s another step.");
      }
    } catch (error) {
      if (version.current === current) setStatus(String(error));
    } finally {
      if (version.current === current) setWaiting(false);
    }
  };

  return <details className="mouse-controls" onKeyDown={(event) => {
    if (event.key === "Escape" && (waiting || proposal)) {
      event.stopPropagation();
      cancel();
    }
  }}>
    <summary><Icon icon={MousePointerClick} />Mouse control</summary>
    <form onSubmit={(event) => { event.preventDefault(); void run("preview"); }}>
      <input className="task-input" aria-label="Mouse task" placeholder="What should Nova point to or click?"
        maxLength={2048} value={task} onChange={(event) => setTask(event.target.value)} disabled={waiting || Boolean(proposal)} required />
      <label><input type="checkbox" checked={cloud} onChange={(event) => setCloud(event.target.checked)} disabled={waiting || Boolean(proposal)} />
        Allow cloud vision for this screenshot</label>
      <div className="row">
        <button className="secondary" disabled={disabled || waiting || !task.trim()}>Preview next action</button>
        {(waiting || proposal) && <button type="button" className="ghost" onClick={cancel}>Cancel</button>}
      </div>
    </form>
    {waiting && <div className="note" role="status">Working…</div>}
    {proposal && <div className="mouse-preview">
      <div className="mouse-frame">
        <img src={imageSource(proposal.image)} alt="Screen used for mouse action preview" />
        {proposal.action && <span className="mouse-marker" style={{ left: `${proposal.x / 100}%`, top: `${proposal.y / 100}%` }} />}
      </div>
      <p>{proposal.label}</p>
      <div className="note">{proposal.local ? "Local" : "Cloud"} · {proposal.model}
        {proposal.target_source && ` · ${proposal.target_source}`}</div>
      {proposal.action && <button className="primary" onClick={() => void run("approve")}>
        {proposal.action === "click" ? "Approve click" : "Approve pointer move"}
      </button>}
    </div>}
    {status && <div className="note" role="status">{status}</div>}
  </details>;
}
