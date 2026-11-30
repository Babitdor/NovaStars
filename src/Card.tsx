import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Markdown } from "./markdown";
import { Icon, Pin, Maximize2, Download, X, Plus, Check } from "./icons";
import { theme } from "./theme";

// One card window: Rust holds the data, this renders and edits it. Edits go straight back with
// update_card, so the agent sees what the user ticked or added on its next turn.
type CardData = { id: string; kind: string; title: string; data: any };

// One visual language: cards paint with the skin's tokens (theme.ts).

function Checklist({ data, save }: { data: any; save: (d: any) => void }) {
  const [draft, setDraft] = useState("");
  const items: { text: string; done: boolean }[] = data.items.map((item: any) =>
    typeof item === "string" ? { text: item, done: false } : { text: String(item.text ?? ""), done: Boolean(item.done) });
  const put = (next: typeof items) => save({ ...data, items: next });
  const done = items.filter((item) => item.done).length;
  return <div className="card-checklist">
    <div className="card-progress"><span style={{ width: `${(done / Math.max(1, items.length)) * 100}%` }} /></div>
    <ul>
      {items.map((item, index) => <li key={index} className={item.done ? "done" : ""}>
        <input type="checkbox" aria-label={item.text} checked={item.done}
          onChange={() => put(items.map((it, i) => i === index ? { ...it, done: !it.done } : it))} />
        <input className="card-edit" value={item.text} aria-label={`Item ${index + 1}`}
          onChange={(e) => put(items.map((it, i) => i === index ? { ...it, text: e.target.value } : it))} />
        <button className="ghost" aria-label={`Remove ${item.text}`} onClick={() => put(items.filter((_, i) => i !== index))}><Icon icon={X} /></button>
      </li>)}
    </ul>
    <form onSubmit={(e) => { e.preventDefault(); if (draft.trim()) { put([...items, { text: draft.trim(), done: false }]); setDraft(""); } }}>
      <input className="task-input" placeholder="Add an item" aria-label="New item" value={draft} onChange={(e) => setDraft(e.target.value)} />
      <button className="secondary" aria-label="Add item"><Icon icon={Plus} /></button>
    </form>
  </div>;
}

// A radial map: the root in the middle, branches around it; click a branch to open its points.
function MindMap({ data }: { data: any }) {
  const [open, setOpen] = useState<number | null>(null);
  const branches: { label: string; points?: string[] }[] = data.branches;
  const w = 560, h = 380, cx = w / 2, cy = h / 2, r = 140;
  return <div className="card-mindmap">
    <svg viewBox={`0 0 ${w} ${h}`} role="img" aria-label={`Mind map of ${data.root}`}>
      {branches.map((branch, i) => {
        const angle = (i / branches.length) * Math.PI * 2 - Math.PI / 2;
        const x = cx + Math.cos(angle) * r * 1.25, y = cy + Math.sin(angle) * r;
        const color = theme().series[i % theme().series.length];
        return <g key={i} className="mm-branch" onClick={() => setOpen(open === i ? null : i)} role="button" tabIndex={0}
          onKeyDown={(e) => e.key === "Enter" && setOpen(open === i ? null : i)} aria-expanded={open === i}>
          <path d={`M${cx},${cy} Q${(cx + x) / 2},${cy} ${x},${y}`} stroke={color} strokeWidth={2.5} fill="none" opacity={0.8} />
          <rect x={x - 62} y={y - 15} width={124} height={30} rx={0} fill={theme().panel} stroke={color} strokeWidth={open === i ? 2.5 : 1.2} />
          <text x={x} y={y + 4} textAnchor="middle" fill={theme().text} fontSize={11.5}>{branch.label.slice(0, 22)}</text>
        </g>;
      })}
      <circle cx={cx} cy={cy} r={46} fill={theme().accent} />
      <text x={cx} y={cy + 4} textAnchor="middle" fill={theme().ground} fontSize={13} fontWeight={600}>{String(data.root).slice(0, 18)}</text>
    </svg>
    {open !== null && <div className="mm-points">
      <strong>{branches[open].label}</strong>
      <ul>{(branches[open].points ?? []).map((point, i) => <li key={i}>{point}</li>)}</ul>
    </div>}
    {open === null && <p className="note">Click a branch to open its points.</p>}
  </div>;
}

function Chart({ data }: { data: any }) {
  const labels: string[] = data.labels.map(String);
  const series: { name: string; values: number[] }[] = data.series.map((s: any) => ({ name: String(s.name ?? ""), values: (s.values ?? []).map(Number) }));
  const w = 540, h = 320, pad = 40;
  if (data.type === "pie") {
    const values = series[0]?.values ?? [];
    const total = values.reduce((a, b) => a + Math.max(0, b), 0) || 1;
    let start = -Math.PI / 2;
    return <svg viewBox={`0 0 ${w} ${h}`} role="img" aria-label={`Pie chart: ${labels.map((l, i) => `${l} ${values[i]}`).join(", ")}`}>
      {values.map((value, i) => {
        const angle = (Math.max(0, value) / total) * Math.PI * 2, end = start + angle;
        const [x1, y1, x2, y2] = [Math.cos(start), Math.sin(start), Math.cos(end), Math.sin(end)].map((v, k) => (k % 2 ? 160 : 170) + v * 120);
        const path = `M170,160 L${x1},${y1} A120,120 0 ${angle > Math.PI ? 1 : 0} 1 ${x2},${y2} Z`;
        start = end;
        return <path key={i} d={path} fill={theme().series[i % theme().series.length]} stroke={theme().panel} strokeWidth={2} />;
      })}
      {labels.map((label, i) => <g key={i}>
        <rect x={330} y={50 + i * 24} width={12} height={12} rx={0} fill={theme().series[i % theme().series.length]} />
        <text x={350} y={60 + i * 24} fill={theme().text} fontSize={12}>{label} · {values[i]}</text>
      </g>)}
    </svg>;
  }
  const max = Math.max(1, ...series.flatMap((s) => s.values));
  const step = (w - pad * 2) / Math.max(1, labels.length);
  const y = (v: number) => h - pad - (v / max) * (h - pad * 2);
  return <svg viewBox={`0 0 ${w} ${h}`} role="img" aria-label={`${data.type ?? "bar"} chart`}>
    {[0, 0.25, 0.5, 0.75, 1].map((f) => <g key={f}>
      <line x1={pad} x2={w - pad} y1={y(max * f)} y2={y(max * f)} stroke={theme().rule} />
      <text x={pad - 6} y={y(max * f) + 4} textAnchor="end" fill={theme().muted} fontSize={10}>{+(max * f).toFixed(1)}</text>
    </g>)}
    {series.map((s, si) => data.type === "line"
      ? <polyline key={si} fill="none" stroke={theme().series[si % theme().series.length]} strokeWidth={2.5}
          points={s.values.map((v, i) => `${pad + step * (i + 0.5)},${y(v)}`).join(" ")} />
      : s.values.map((v, i) => {
          const bw = (step * 0.7) / series.length;
          return <rect key={`${si}-${i}`} x={pad + step * i + step * 0.15 + bw * si} y={y(v)} width={bw - 2} height={h - pad - y(v)}
            rx={0} fill={theme().series[si % theme().series.length]}><title>{`${s.name} ${labels[i]}: ${v}`}</title></rect>;
        }))}
    {labels.map((label, i) => <text key={i} x={pad + step * (i + 0.5)} y={h - pad + 16} textAnchor="middle" fill={theme().muted} fontSize={11}>{label.slice(0, 12)}</text>)}
    {series.length > 1 && series.map((s, si) => <text key={si} x={pad + si * 110} y={16} fill={theme().series[si % theme().series.length]} fontSize={12}>● {s.name}</text>)}
  </svg>;
}

function Quiz({ data, save }: { data: any; save: (d: any) => void }) {
  const questions: { q: string; choices: string[]; answer: number; why?: string }[] = data.questions;
  const picked: (number | null)[] = data.picked ?? questions.map(() => null);
  const pick = (qi: number, ci: number) => {
    if (picked[qi] !== null) return;
    const next = picked.map((p, i) => (i === qi ? ci : p));
    const score = next.filter((p, i) => p === questions[i].answer).length;
    save({ ...data, picked: next, score: `${score}/${questions.length}` });
  };
  return <div className="card-quiz">
    {questions.map((question, qi) => <section key={qi}>
      <p><strong>{qi + 1}. {question.q}</strong></p>
      {question.choices.map((choice, ci) => {
        const chosen = picked[qi] === ci, answered = picked[qi] !== null, right = ci === question.answer;
        return <button key={ci} className={`quiz-choice${answered && right ? " right" : ""}${chosen && !right ? " wrong" : ""}`}
          disabled={answered} onClick={() => pick(qi, ci)}>{choice}{answered && right && <Icon icon={Check} />}</button>;
      })}
      {picked[qi] !== null && question.why && <p className="note">{question.why}</p>}
    </section>)}
    {data.score && <p className="quiz-score">Score {data.score}</p>}
  </div>;
}

function Table({ data }: { data: any }) {
  return <table className="card-table"><thead><tr>{data.columns.map((c: any, i: number) => <th key={i}>{String(c)}</th>)}</tr></thead>
    <tbody>{data.rows.map((row: any[], r: number) => <tr key={r}>{row.map((cell, c) => <td key={c}>{String(cell)}</td>)}</tr>)}</tbody></table>;
}

// Simple solid parts, lit and slowly turning; drag to orbit. three.js loads only here.
function Model3D({ data }: { data: any }) {
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let disposed = false;
    let cleanup = () => {};
    void import("three").then((THREE) => {
      const el = host.current;
      if (!el || disposed) return;
      const renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true });
      renderer.setPixelRatio(window.devicePixelRatio);
      renderer.setSize(el.clientWidth, el.clientHeight);
      el.appendChild(renderer.domElement);
      const scene = new THREE.Scene();
      scene.background = new THREE.Color(theme().ground);
      const camera = new THREE.PerspectiveCamera(45, el.clientWidth / el.clientHeight, 0.1, 200);
      scene.add(new THREE.HemisphereLight(theme().text, theme().panel, 1.2));
      const sun = new THREE.DirectionalLight("#ffffff", 1.6);
      sun.position.set(5, 8, 6);
      scene.add(sun);
      const group = new THREE.Group();
      const spinners: { mesh: any; speed: number }[] = [];
      (data.parts as any[]).slice(0, 60).forEach((part, i) => {
        const [sx, sy, sz] = (part.size ?? [1, 1, 1]).map(Number);
        const geometry = part.shape === "sphere" ? new THREE.SphereGeometry(sx / 2, 32, 16)
          : part.shape === "cylinder" ? new THREE.CylinderGeometry(sx / 2, sx / 2, sy, 32)
          : part.shape === "cone" ? new THREE.ConeGeometry(sx / 2, sy, 32)
          : new THREE.BoxGeometry(sx, sy, sz);
        const mesh = new THREE.Mesh(geometry, new THREE.MeshStandardMaterial({ color: part.color ?? theme().series[i % theme().series.length], roughness: 0.45, metalness: 0.2 }));
        const [x, y, z] = (part.at ?? [0, 0, 0]).map(Number);
        mesh.position.set(x, y, z);
        if (part.rotate) mesh.rotation.set(...(part.rotate as [number, number, number]).map((d) => (d * Math.PI) / 180) as [number, number, number]);
        if (part.spin) spinners.push({ mesh, speed: Number(part.spin) || 1 });
        group.add(mesh);
      });
      scene.add(group);
      const box = new THREE.Box3().setFromObject(group);
      const size = box.getSize(new THREE.Vector3()).length() || 4;
      group.position.sub(box.getCenter(new THREE.Vector3()));
      let yaw = 0.6, pitch = 0.35, dragging = false, auto = true;
      const place = () => camera.position.set(Math.sin(yaw) * Math.cos(pitch) * size * 1.3, Math.sin(pitch) * size * 1.3, Math.cos(yaw) * Math.cos(pitch) * size * 1.3);
      const canvas = renderer.domElement;
      canvas.onpointerdown = (e) => { dragging = true; auto = false; canvas.setPointerCapture(e.pointerId); };
      canvas.onpointerup = () => { dragging = false; };
      canvas.onpointermove = (e) => { if (dragging) { yaw -= e.movementX * 0.01; pitch = Math.max(-1.4, Math.min(1.4, pitch + e.movementY * 0.01)); } };
      const resize = new ResizeObserver(() => {
        renderer.setSize(el.clientWidth, el.clientHeight);
        camera.aspect = el.clientWidth / el.clientHeight;
        camera.updateProjectionMatrix();
      });
      resize.observe(el);
      let frame = 0;
      const tick = () => {
        if (auto) yaw += 0.004;
        spinners.forEach(({ mesh, speed }) => { mesh.rotation.y += 0.02 * speed; });
        place();
        camera.lookAt(0, 0, 0);
        renderer.render(scene, camera);
        frame = requestAnimationFrame(tick);
      };
      tick();
      cleanup = () => { cancelAnimationFrame(frame); resize.disconnect(); renderer.dispose(); canvas.remove(); };
    });
    return () => { disposed = true; cleanup(); };
  }, [data]);
  const labels = (data.parts as any[]).filter((p) => p.label).map((p) => p.label);
  return <div className="card-3d">
    <div ref={host} className="card-3d-view" aria-label="3D model, drag to turn it" role="img" />
    {labels.length > 0 && <p className="note">{labels.join(" · ")}</p>}
  </div>;
}

export function CardWindow() {
  const id = getCurrentWindow().label.replace(/^card-/, "");
  const [card, setCard] = useState<CardData | null>(null);
  const [pinned, setPinned] = useState(true);
  const [status, setStatus] = useState("");
  useEffect(() => { void invoke<CardData | null>("get_card", { id }).then(setCard, () => {}); }, [id]);
  const save = (data: any) => {
    setCard((current) => current && { ...current, data });
    void invoke("update_card", { id, data }).catch((error) => setStatus(String(error)));
  };
  const close = () => void invoke("close_card", { id });
  if (!card) return <div className="card-window"><p className="note">This card is closed.</p></div>;
  const body = card.kind === "checklist" ? <Checklist data={card.data} save={save} />
    : card.kind === "mindmap" ? <MindMap data={card.data} />
    : card.kind === "chart" ? <Chart data={card.data} />
    : card.kind === "quiz" ? <Quiz data={card.data} save={save} />
    : card.kind === "table" ? <Table data={card.data} />
    : card.kind === "model3d" ? <Model3D data={card.data} />
    : <Markdown className="reply-text" text={String(card.data.markdown ?? "")} />;
  return <div className="card-window" onKeyDown={(e) => e.key === "Escape" && !pinned && close()}>
    <header className="card-bar" data-tauri-drag-region>
      <strong data-tauri-drag-region>{card.title || "Nova"}</strong>
      <button className="ghost" aria-pressed={pinned} aria-label="Pin" title={pinned ? "Pinned on top" : "Keep on top"}
        onClick={() => { const next = !pinned; setPinned(next); void getCurrentWindow().setAlwaysOnTop(next); }}><Icon icon={Pin} /></button>
      <button className="ghost" aria-label="Save as picture" title="Save as picture in Downloads"
        onClick={() => void invoke<string>("save_card_image", { id }).then((path) => setStatus(`Saved ${path}`), (error) => setStatus(String(error)))}>
        <Icon icon={Download} /></button>
      <button className="ghost" aria-label="Full screen" title="Full screen" onClick={() => void getCurrentWindow().toggleMaximize()}><Icon icon={Maximize2} /></button>
      <button className="ghost" aria-label="Close card" title="Close" onClick={close}><Icon icon={X} /></button>
    </header>
    <div className="card-body">{body}</div>
    {status && <p className="note card-status" role="status">{status}</p>}
    <div className="card-grip" aria-hidden="true" onPointerDown={() => void getCurrentWindow().startResizeDragging("SouthEast")} />
  </div>;
}
