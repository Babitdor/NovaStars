import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Icon, Check, Scissors, Sparkles, Timer, Bell, Plus, X, Trash2, SkipForward, Undo2, ChevronDown, ChevronUp, ListChecks, Users } from "./icons";

export type TaskStep = { id: number; text: string; done: boolean };
export type Task = { id: number; goal: string; steps: TaskStep[]; cursor: number; note: string | null; history: number[] };
export type Board = { tasks: Task[]; active: number | null };
type Edit =
  | { kind: "done" } | { kind: "skip" } | { kind: "undo" } | { kind: "activate" } | { kind: "delete" }
  | { kind: "toggle"; step: number; done: boolean } | { kind: "rename"; step: number; text: string }
  | { kind: "remove"; step: number } | { kind: "add"; text: string };

export const EMPTY_BOARD: Board = { tasks: [], active: null };
export const currentStep = (task?: Task | null) => task?.steps[task.cursor] && !task.steps[task.cursor].done ? task.steps[task.cursor] : null;
export const activeTask = (board: Board) => board.tasks.find((task) => task.id === board.active) ?? null;

/** The board, kept in step with Rust: the agent can change it too ("done with this step"). */
export function useTaskBoard(initial: Board) {
  const [board, setBoard] = useState<Board>(initial);
  useEffect(() => setBoard(initial), [initial]);
  useEffect(() => {
    const off = listen<Board>("nova-tasks", (event) => setBoard(event.payload));
    return () => { void off.then((dispose) => dispose()); };
  }, []);
  return [board, setBoard] as const;
}

export function TasksPanel({ board, setBoard, busy, setBusy, onError, onHelp, sittingWith = null, onSit = () => {} }: {
  board: Board;
  setBoard: (board: Board) => void;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onError: (message: string | null) => void;
  /** Sends a request to the companion (and shows it): "help me with this step". */
  onHelp: (prompt: string) => void;
  /** Body doubling: the task Nova is sitting with you on, and how to start or stop that. */
  sittingWith?: number | null;
  onSit?: (taskId: number | null) => void;
}) {
  const task = activeTask(board);
  const step = currentStep(task);
  const [creating, setCreating] = useState(false);
  const [goal, setGoal] = useState("");
  const [manual, setManual] = useState(false);
  const [tiny, setTiny] = useState(true);
  const [written, setWritten] = useState("");
  const [showAll, setShowAll] = useState(false);
  const [newStep, setNewStep] = useState("");
  const [notice, setNotice] = useState("");

  const run = useCallback(async (call: () => Promise<Board>) => {
    setBusy(true);
    onError(null);
    try {
      setBoard(await call());
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(false);
    }
  }, [setBoard, setBusy, onError]);

  const edit = (id: number, change: Edit) => run(() => invoke<Board>("edit_task", { id, edit: change }));

  const create = () => {
    const text = goal.trim();
    if (!text) return;
    const steps = written.split("\n").map((line) => line.replace(/^\s*(?:[-*+]|\d+[.)])\s*/, "").trim()).filter(Boolean);
    if (manual && steps.length === 0) {
      onError("Write at least one step, one per line.");
      return;
    }
    void run(() => manual ? invoke<Board>("add_task", { goal: text, steps }) : invoke<Board>("plan_task", { goal: text, tiny }))
      .then(() => {
        setGoal("");
        setWritten("");
        setCreating(false);
      });
  };

  const done = task ? task.steps.filter((s) => s.done).length : 0;
  const open = board.tasks.filter((t) => currentStep(t));
  const finished = board.tasks.filter((t) => !currentStep(t));
  const showForm = creating || board.tasks.length === 0;

  return <section className="tasks" aria-label="Tasks" aria-busy={busy}>
    {board.tasks.length > 0 && <div className="task-chips" role="tablist" aria-label="Your tasks">
      {open.map((t) => <button key={t.id} role="tab" aria-selected={t.id === board.active && !creating} className="task-chip"
        onClick={() => { setCreating(false); if (t.id !== board.active) void edit(t.id, { kind: "activate" }); }}>
        {t.goal}<span className="chip-count">{t.steps.filter((s) => s.done).length}/{t.steps.length}</span>
      </button>)}
      <button className="task-chip new" aria-pressed={showForm} onClick={() => setCreating(!creating)}><Icon icon={Plus} />New</button>
    </div>}

    {showForm ? <form className="task-new" onSubmit={(e) => { e.preventDefault(); create(); }}>
      <input className="task-input" aria-label="Task goal" autoFocus placeholder="What are you putting off right now?"
        value={goal} onChange={(e) => setGoal(e.target.value)} disabled={busy} maxLength={200} />
      <div className="segmented" role="radiogroup" aria-label="How to make the steps">
        <button type="button" role="radio" aria-checked={!manual} onClick={() => setManual(false)}><Icon icon={Sparkles} />Plan it with Nova</button>
        <button type="button" role="radio" aria-checked={manual} onClick={() => setManual(true)}><Icon icon={ListChecks} />I'll write the steps</button>
      </div>
      {manual
        ? <textarea className="task-input" rows={4} aria-label="Steps, one per line" placeholder={"One step per line\nOpen the document\nWrite the first heading"}
            value={written} onChange={(e) => setWritten(e.target.value)} disabled={busy} />
        : <div className="segmented small" role="radiogroup" aria-label="Step size">
            <button type="button" role="radio" aria-checked={tiny} onClick={() => setTiny(true)}>Tiny steps · 2–5 min</button>
            <button type="button" role="radio" aria-checked={!tiny} onClick={() => setTiny(false)}>Normal · 10–30 min</button>
          </div>}
      <div className="row">
        <button className="primary" type="submit" disabled={busy || !goal.trim()}>
          <Icon icon={manual ? Plus : Sparkles} />{busy ? "Planning…" : manual ? "Add task" : "Plan"}
        </button>
        {board.tasks.length > 0 && <button type="button" className="ghost" onClick={() => setCreating(false)}>Cancel</button>}
      </div>
    </form>

    : task && <div className="task-card">
      <div className="task-head">
        <div className="task-label">{task.goal}</div>
        <span className="note">{done} of {task.steps.length}</span>
      </div>
      <div className="task-progress" aria-hidden="true"><span style={{ width: `${(done / Math.max(1, task.steps.length)) * 100}%` }} /></div>

      {step ? <>
        <div className="step-text" aria-live="polite">{busy ? "Nova is thinking…" : step.text}</div>
        <div className="row">
          <button className="primary" onClick={() => void edit(task.id, { kind: "done" })} disabled={busy}><Icon icon={Check} />Done</button>
          <button className="secondary" onClick={() => void run(() => invoke<Board>("split_task_step", { id: task.id }))} disabled={busy}
            title="Break this step into smaller ones"><Icon icon={Scissors} />Smaller</button>
          <button className="secondary" onClick={() => void edit(task.id, { kind: "skip" })} disabled={busy || task.steps.filter((s) => !s.done).length < 2}
            title="Park it at the end and show the next one"><Icon icon={SkipForward} />Not now</button>
        </div>
        <div className="row task-extras">
          <button className={`ghost${sittingWith === task.id ? " on" : ""}`} aria-pressed={sittingWith === task.id} disabled={busy}
            title="Nova keeps you company: a focus block and a quiet check-in every 10 minutes"
            onClick={() => onSit(sittingWith === task.id ? null : task.id)}>
            <Icon icon={Users} />{sittingWith === task.id ? "Stop sitting" : "Sit with me"}</button>
          <button className="ghost" disabled={busy} onClick={() => onHelp(
            `I'm working on "${task.goal}". The step I'm on is: "${step.text}". Help me do it: explain briefly how, and if it's something you can do on my computer, offer to do it.`)}>
            <Icon icon={Sparkles} />Help me</button>
          <button className="ghost" disabled={busy} onClick={() => void invoke("start_focus", { minutes: 25, task: `${task.goal}: ${step.text}` })
            .then(() => setNotice("Focusing for 25 minutes. I'll nudge you if you drift."), (e) => onError(String(e)))}>
            <Icon icon={Timer} />Focus 25 min</button>
          <button className="ghost" disabled={busy} onClick={() => void invoke("add_reminder", { text: `Back to "${task.goal}": ${step.text}`, due: "in 1h", repeat: "", job: false })
            .then(() => setNotice("I'll remind you in an hour."), (e) => onError(String(e)))}>
            <Icon icon={Bell} />Remind me in 1 h</button>
          {task.history.length > 0 && <button className="ghost" disabled={busy} onClick={() => void edit(task.id, { kind: "undo" })}><Icon icon={Undo2} />Undo</button>}
        </div>
      </> : <div className="task-finished">
        <div className="step-text task-finish">All done. That was the whole thing.</div>
        <div className="row">
          <button className="primary" onClick={() => setCreating(true)}><Icon icon={Plus} />Plan another</button>
          {task.history.length > 0 && <button className="ghost" onClick={() => void edit(task.id, { kind: "undo" })}><Icon icon={Undo2} />Undo</button>}
        </div>
      </div>}

      {(task.note || notice) && <div className="note" role="status">{notice || task.note}</div>}

      <button className="ghost show-all" aria-expanded={showAll} onClick={() => setShowAll(!showAll)}>
        <Icon icon={showAll ? ChevronUp : ChevronDown} />{showAll ? "Hide steps" : "Show all steps"}
      </button>
      {showAll && <div className="step-list">
        <ul>
          {task.steps.map((s, index) => <li key={s.id} className={`${s.done ? "done" : ""}${s.id === step?.id ? " now" : ""}`}>
            <input type="checkbox" aria-label={`Step ${index + 1} done`} checked={s.done} disabled={busy}
              onChange={() => void edit(task.id, { kind: "toggle", step: s.id, done: !s.done })} />
            <input className="step-edit" aria-label={`Step ${index + 1}`} defaultValue={s.text} key={`${s.id}:${s.text}`} disabled={busy}
              onBlur={(e) => { if (e.target.value.trim() && e.target.value.trim() !== s.text) void edit(task.id, { kind: "rename", step: s.id, text: e.target.value }); }}
              onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} />
            <button className="ghost" aria-label={`Remove step ${index + 1}`} disabled={busy}
              onClick={() => void edit(task.id, { kind: "remove", step: s.id })}><Icon icon={X} /></button>
          </li>)}
        </ul>
        <form className="row" onSubmit={(e) => {
          e.preventDefault();
          if (newStep.trim()) void edit(task.id, { kind: "add", text: newStep }).then(() => setNewStep(""));
        }}>
          <input className="task-input" aria-label="New step" placeholder="Add a step" value={newStep} onChange={(e) => setNewStep(e.target.value)} disabled={busy} />
          <button className="secondary" aria-label="Add step" disabled={busy || !newStep.trim()}><Icon icon={Plus} /></button>
        </form>
        <button className="ghost danger" disabled={busy} onClick={() => void edit(task.id, { kind: "delete" })}><Icon icon={Trash2} />Delete this task</button>
      </div>}
    </div>}

    {finished.length > 0 && !showForm && <details className="finished-tasks">
      <summary>Finished · {finished.length}</summary>
      <ul>
        {finished.map((t) => <li key={t.id}>
          <Icon icon={Check} /><button className="link" onClick={() => void edit(t.id, { kind: "activate" })}>{t.goal}</button>
          <button className="ghost" aria-label={`Delete ${t.goal}`} onClick={() => void edit(t.id, { kind: "delete" })}><Icon icon={X} /></button>
        </li>)}
      </ul>
    </details>}
  </section>;
}
