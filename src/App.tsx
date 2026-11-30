import { useEffect, useRef, useState, useCallback, type DragEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCompanion, type Attachment } from "./Companion";
import { NovaAvatar, type Emotion } from "./NovaAvatar";
import { SettingsPanel, DEFAULT_SETTINGS, LOOKS, type Settings } from "./Settings";
import { Onboarding } from "./Onboarding";
import { TasksPanel, useTaskBoard, activeTask, currentStep, EMPTY_BOARD, type Board } from "./Tasks";
// Icons are decoration; the label beside them is what a screen reader and the smoke test read.
import { Icon, Pin, Crosshair, SettingsIcon, MessageSquare, ListChecks, TriangleAlert } from "./icons";

type Mode = "follow" | "pin";

type View = { mode: Mode; paused: boolean; board: Board };

export default function App() {
  const [loadedBoard, setLoadedBoard] = useState<Board>(EMPTY_BOARD);
  const [board, setBoard] = useTaskBoard(loadedBoard);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<Mode>("follow");
  const [paused, setPaused] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [settings, setSettings] = useState<Settings>(DEFAULT_SETTINGS);
  const [saved, setSaved] = useState(false);
  const [touring, setTouring] = useState(false);
  // Collapsed dot (default) vs. the panel it opens into.
  const [open, setOpen] = useState(false);
  const [compact, setCompact] = useState(false);
  // The bubble arc closes itself after four seconds with no hover over it.
  const [hovering, setHovering] = useState(false);
  const [tab, setTab] = useState<"companion" | "tasks">("companion");
  const openCompanion = useCallback((compact = false) => {
    setCompact(compact);
    setShowSettings(false);
    setTab("companion");
    setOpen(true);
  }, []);
  // The user's chips live in settings.json, so the panel passes them in rather than reading the
  // file a second time; Provider switching carries them across (see pickProvider).
  const companion = useCompanion(openCompanion, settings.custom_actions, settings, (route) => {
    // Saved at once (no Save click needed) and kept in this state so a later Save can't undo it.
    setSettings((current) => ({ ...current, route: route as Settings["route"] }));
    void invoke("set_route", { route }).catch(() => {});
  });
  // The arc and the answer bubble share the frozen window. Neither may depend on `busy`: the
  // bubble has to stay put while its own question is being answered.
  // A running answer keeps its window even if you pause; the arc does not.
  const radial = !open && Boolean(companion.selection || companion.bubble)
    && (!paused || Boolean(companion.bubble));
  const width = companion.bubble ? (companion.bubble.wide ? 360 : 300) : radial ? 228 : compact ? 310
    : open && (showSettings || touring) ? 600 : 360;

  useEffect(() => {
    invoke<View>("get_view")
      .then((v) => {
        setLoadedBoard(v.board ?? EMPTY_BOARD);
        setMode(v.mode);
        setPaused(v.paused);
      })
      .catch(() => {});
    invoke<Settings>("load_settings").then((raw) => {
      const loaded = { ...DEFAULT_SETTINGS, ...raw, onboarded: raw.onboarded ?? false };
      setSettings(loaded);
      if (!loaded.onboarded) { setTouring(true); setOpen(true); }
    }).catch(() => {});
    const un = listen<{ mode: Mode; paused: boolean }>("nova-state", (e) => {
      setMode(e.payload.mode);
      setPaused(e.payload.paused);
    });
    return () => {
      un.then((f) => f());
    };
  }, []);

  const cardRef = useRef<HTMLDivElement | null>(null);
  const dropVersion = useRef(0);
  const windowUpdate = useRef(Promise.resolve());
  useEffect(() => {
    const el = cardRef.current;
    let active = true;
    let last = -1;
    let first = true;
    const push = () => {
      const height = el?.offsetHeight ?? 0;
      if (last === height) return;
      last = height;
      windowUpdate.current = windowUpdate.current.then(async () => {
        if (active && height === last) {
          await invoke("set_expanded", { expanded: open || radial, height, width, activate: open && first });
          first = false;
        }
      }).catch((e) => { if (active) setError(String(e)); });
    };
    push();
    const observer = new ResizeObserver(push);
    if (el) observer.observe(el);
    return () => { active = false; observer.disconnect(); };
  }, [open, radial, width]);

  useEffect(() => {
    if (!radial || hovering || companion.bubble) return;
    const timer = window.setTimeout(companion.dismissSelection, 4000);
    return () => window.clearTimeout(timer);
  }, [radial, hovering, companion.dismissSelection]);

  const task = activeTask(board);

  const toggleMode = () => {
    invoke("set_mode", { mode: mode === "follow" ? "pin" : "follow" }).catch(() => {});
  };

  const saveSettings = async (next: Settings = settings) => {
    try {
      await invoke("save_settings", { settings: next });
      setSettings(next);
      setSaved(true);
      setShowSettings(false);
      setTouring(false);
      setError(null);
      companion.refreshMemory();
      setTimeout(() => setSaved(false), 1200);
    } catch (e) {
      setError(String(e));
    }
  };

  const statusLabel = paused ? "Paused" : mode === "follow" ? "Following" : "Pinned";
  const doneCount = task ? task.steps.filter((s) => s.done).length : 0;
  // Shown only while there's a step to do; a finished task stops wearing a ring.
  const ring = task && task.steps.length > 0 && currentStep(task) ? doneCount / task.steps.length : null;
  // Happy is a short reaction to a fresh answer, not a permanent mood.
  // The face follows what Nova just said: a grin for good news, a frown for bad, briefly.
  const [mood, setMood] = useState<Emotion | null>(null);
  useEffect(() => {
    if (companion.replyId === 0) return;
    const sad = /(sorry|unfortunately|can't|cannot|couldn't|failed|error|unable|not able)/i.test(companion.lastReply.slice(0, 400));
    setMood(sad ? "concerned" : "happy");
    const timer = window.setTimeout(() => setMood(null), 2500);
    return () => window.clearTimeout(timer);
  }, [companion.replyId]);
  const happy = mood === "happy";

  // Teach by showing: Rust says when it's watching (and how many steps so far).
  const [teaching, setTeaching] = useState<{ recording: boolean; steps: number } | null>(null);
  useEffect(() => {
    const offs = [
      listen<{ recording: boolean; steps: number }>("nova-teach", ({ payload }) => setTeaching(payload.recording ? payload : null)),
      listen<string>("nova-taught", ({ payload }) => companionNow.current.nudge("Learned it", `Watching stopped after 10 minutes. ${payload}`, [], false)),
    ];
    return () => offs.forEach((off) => void off.then((dispose) => dispose()));
  }, []);


  // The day's shape and "you seem stuck" arrive from Rust's clock as cards by the dot.
  const companionNow = useRef(companion);
  companionNow.current = companion;
  useEffect(() => {
    const plan = () => { setTab("companion"); setOpen(true); companionNow.current.send(
      "Help me plan today. Look at my reminders and tasks, then suggest an order with one small next step for each.") };
    const offs = [
      listen<{ kind: string; title: string; text: string }>("nova-day", ({ payload }) => companionNow.current.nudge(payload.title, payload.text,
        payload.kind === "morning" ? [{ label: "Plan my day", run: plan }, { label: "Thanks", run: () => {} }] : [{ label: "Thanks", run: () => {} }])),
      listen<{ title: string; text: string; ask: string }>("nova-stuck", ({ payload }) => companionNow.current.nudge(payload.title, payload.text, [
        { label: "Yes, help", run: () => { setTab("companion"); setOpen(true); companionNow.current.send(payload.ask); } },
        { label: "Not now", run: () => {} },
      ], false)),
    ];
    return () => offs.forEach((off) => void off.then((dispose) => dispose()));
  }, []);

  // Body doubling: Nova sits with you on one task — a focus block, a quiet check-in every
  // CHECKIN_MINUTES, and a celebration at the end. The board is read through a ref so a tick
  // in a task doesn't restart the check-in clock.
  const CHECKIN_MINUTES = 10;
  const [sitting, setSitting] = useState<number | null>(null);
  const boardNow = useRef(board);
  boardNow.current = board;
  const sit = (taskId: number | null) => {
    setSitting(taskId);
    const sat = taskId === null ? null : board.tasks.find((t) => t.id === taskId);
    if (sat) {
      void invoke("start_focus", { minutes: 50, task: sat.goal }).catch(() => {});
      companion.nudge("Sitting with you", `I'm here. Starting with: ${currentStep(sat)?.text ?? sat.goal}. I'll check in every ${CHECKIN_MINUTES} minutes.`, [], true);
    } else {
      void invoke("stop_focus").catch(() => {});
    }
  };
  useEffect(() => {
    if (sitting === null) return;
    const timer = window.setInterval(() => {
      const sat = boardNow.current.tasks.find((t) => t.id === sitting);
      const step = currentStep(sat);
      if (!sat || !step) return;
      companion.nudge("Check-in", `Still with "${step.text}"?`, [
        { label: "Done", run: () => void invoke("edit_task", { id: sat.id, edit: { kind: "done" } }).catch(() => {}) },
        { label: "Smaller", run: () => void invoke("split_task_step", { id: sat.id }).catch(() => {}) },
        { label: "Still on it", run: () => {} },
      ]);
    }, CHECKIN_MINUTES * 60_000);
    return () => window.clearInterval(timer);
  }, [sitting]);
  const finishedNow = Boolean(task && task.steps.length > 0 && !currentStep(task));
  const [wasFinished, setWasFinished] = useState(finishedNow);
  useEffect(() => {
    if (finishedNow && !wasFinished) {
      if (sitting !== null && task?.id === sitting) {
        companion.nudge("Done", `That's "${task.goal}" finished. Well done — take a breather.`, [], true);
        setSitting(null);
        void invoke("stop_focus").catch(() => {});
      }
      setMood("happy");
      const timer = window.setTimeout(() => setMood(null), 2500);
      setWasFinished(true);
      return () => window.clearTimeout(timer);
    }
    if (!finishedNow && wasFinished) setWasFinished(false);
  }, [finishedNow, wasFinished]);

  // A look tints every avatar in this window.
  useEffect(() => {
    document.documentElement.style.setProperty("--look-filter", LOOKS.find((l) => l.id === settings.look)?.filter ?? "none");
  }, [settings.look]);

  // The agent can add a connection to settings.json; pick it up so Setup doesn't save over it.
  useEffect(() => {
    const un = listen("nova-settings-changed", () => { void invoke<Settings>("load_settings").then((raw) => setSettings({ ...DEFAULT_SETTINGS, ...raw }), () => {}); });
    // Computer use: the panel was covering what Nova has to click, so it folds back to the dot.
    const collapse = listen("nova-collapse", () => { setCompact(false); setOpen(false); });
    return () => { void un.then((f) => f()); void collapse.then((f) => f()); };
  }, []);

  // Tools are "working"; waiting without a tool is "thinking". toolLine can outlive the request,
  // so it only counts while the request is actually in flight.
  const agentWorking = companion.working || (companion.busy && Boolean(companion.toolLine));
  const orbState = companion.recording ? "listening"
    : busy || agentWorking ? "working"
    : companion.busy ? "thinking"
    : paused ? "paused"
    : companion.ready ? "ready"
    : "idle";
  const emotion: Emotion = companion.recording || companion.live === "listening" ? "listening"
    : companion.live === "speaking" ? "happy"
    : companion.live === "thinking" || companion.live === "connecting" ? "thinking"
    : mood === "concerned" || error || companion.error ? "concerned"
    : busy || agentWorking ? "working"
    : companion.busy ? "thinking"
    : paused ? "idle"
    : happy || saved || (companion.ready && companion.bubble) ? "happy"
    : open && !showSettings && tab === "companion" ? "listening"
    : "idle";

  const drag = { onDragOver: (event: DragEvent) => { event.preventDefault(); event.dataTransfer.dropEffect = "copy"; },
    onDrop: (event: DragEvent) => {
      event.preventDefault();
      const version = ++dropVersion.current;
      const finish = (attachment: Parameters<typeof companion.attach>[0]) => {
        if (dropVersion.current === version) companion.attach(attachment);
      };
      const attachLink = async (link: string, name = "Dropped link") => {
        try {
          const page = await invoke<{ body: string; html: boolean }>("read_link", { url: link });
          let text = page.body;
          if (page.html) {
            const template = document.createElement("template");
            template.innerHTML = page.body;
            template.content.querySelectorAll("script,style,template,noscript,svg,iframe,header,footer,nav")
              .forEach((element) => element.remove());
            const main = template.content.querySelector("main,article") ?? template.content;
            main.querySelectorAll("p,div,li,br,h1,h2,h3,section").forEach((element) => element.append("\n"));
            text = main.textContent ?? "";
          }
          const excerpt = text.trim().replace(/[^\S\n]+/g, " ").replace(/\n{3,}/g, "\n\n").slice(0, 14000);
          finish({ Ok: { name, text: excerpt ? `${link}\n\n${excerpt}` : link } });
        } catch {
          finish({ Ok: { name: `${name} · preview unavailable`, text: link } });
        }
      };
      const transfer = event.dataTransfer;
      const files = [...transfer.files];
      const source = transfer.getData("text/uri-list").split(/\r?\n/).find((line) => line && !line.startsWith("#"))
        || transfer.getData("text/plain");
      if (files.length === 1) {
        const file = files[0];
        if (file.size > 4 * 1024 * 1024) { finish({ Err: "Drop a file smaller than 4 MB." }); return; }
        const reader = new FileReader();
        reader.onload = () => {
          const data = String(reader.result).split(",")[1];
          void invoke<Attachment>("decode_drop", { name: file.name, data })
            .then((attachment) => file.name.toLowerCase().endsWith(".url")
              ? attachLink(attachment.text, file.name) : finish({ Ok: attachment }),
            (error) => finish({ Err: String(error) }));
        };
        reader.onerror = () => finish({ Err: "Nova couldn't read that file." });
        reader.readAsDataURL(file);
      } else if (files.length > 1) {
        finish({ Err: "Drop one file at a time." });
      } else if (source) {
        try {
          const url = new URL(source.trim());
          if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.href.length > 8192) throw new Error();
          void attachLink(url.href);
        } catch {
          finish({ Err: "Drop an HTTP or HTTPS link." });
        }
      }
    } };
  const wheel = (event: React.WheelEvent) => {
    if (event.altKey && event.deltaY) void companion.cycleClipboard(Math.sign(event.deltaY));
  };

  if (radial) return <div className={`selection-arc${companion.bubble ? " bubble-stage" : ""}`} ref={cardRef} {...drag}
    role={companion.bubble ? undefined : "toolbar"}
    aria-label={companion.bubble ? "Nova's answer" : "Actions for selected text"}
    onPointerEnter={() => setHovering(true)} onPointerLeave={() => setHovering(false)}>
    <span className="arc-center" aria-hidden="true"><NovaAvatar emotion={
      companion.bubble?.failed ? "concerned"
        : companion.busy ? (agentWorking ? "working" : "thinking")
        : companion.bubble ? "happy"
        : "listening"
    } /></span>
    {companion.bubble ? companion.bubbleView : companion.selectionActions.map(([action, label], index) => <button key={action}
      className={`arc-bubble arc-bubble-${index}`} aria-keyshortcuts={`Control+Alt+${index + 1}`} title={`${label} · Ctrl+Alt+${index + 1}`}
      onClick={() => companion.runSelection(action)}>{label}</button>)}
  </div>;

  if (!open) {
    return (
      <button
        className={`dot-shell ${orbState}`}
        onClick={() => openCompanion()}
        onWheel={wheel}
        {...drag}
        title="NovaStars · Ctrl+Alt+N"
        aria-label={companion.busy ? "Nova is thinking. Open companion" : "Open NovaStars"}
      >
        {/* The ring is the active task's progress: where you are, without opening anything. */}
        <span className={`avatar-coin${ring !== null ? " has-ring" : ""}${sitting !== null ? " sitting" : ""}`}
          style={ring !== null ? { ["--ring" as string]: String(ring) } : undefined}
          title={ring !== null && task ? `${task.goal}: ${doneCount} of ${task.steps.length}` : undefined}>
          <NovaAvatar emotion={emotion} />
          <span className="avatar-halo" />
          {companion.notice && <span className="avatar-badge" title={companion.notice} />}
          {companion.sharing && <span className="sharing-badge" title="Display sharing on" />}
          {teaching && <span className="watch-badge teach-badge" aria-live="polite" title="Nova is watching to learn. Open the panel to stop.">
            Watching · {teaching.steps}</span>}
          {companion.watch?.state === "watching" && <span className="watch-badge" aria-live="polite"
            title="Watch session in progress">Watching · {companion.watch.requests}/20</span>}
        </span>
      </button>
    );
  }

  if (compact) return <div className="compact-palette" ref={cardRef} {...drag} onKeyDown={(e) => {
    if (e.key === "Escape") { setCompact(false); setOpen(false); }
  }}>
    {companion.palette}
    {companion.sharing && <div className="sharing-status">Display sharing on</div>}
  </div>;

  return (
    <div className={`card ${orbState}`} ref={cardRef} {...drag} onWheel={wheel} onKeyDown={(e) => {
      if (e.key === "Escape") { e.stopPropagation(); setOpen(false); }
    }}>
      <header className="header">
        <button
          className={`mini-dot avatar-mini${paused ? " paused" : ""}`}
          onClick={() => setOpen(false)}
          title="Back to the dot"
          aria-label="Collapse NovaStars"
        ><NovaAvatar emotion={emotion} /></button>
        {/* The dot says the state the sprite cannot: colour plus the word, no extra row. */}
        <span className="status-label">
          <span className={`status-dot ${orbState}`} aria-hidden="true" />
          <span className="status-text">{statusLabel}</span>
          {task && task.steps.length > 0 && <span className="status-count" title={task.goal}>{doneCount}/{task.steps.length}</span>}
        </span>
        <div className="header-actions">
          <button className="ghost" onClick={toggleMode} title="Toggle Follow / Pin">
            <Icon icon={mode === "follow" ? Pin : Crosshair} />
            {mode === "follow" ? "Pin" : "Follow"}
          </button>
          <button
            className="ghost"
            onClick={() => setShowSettings((s) => !s)}
            title="Settings"
          >
            <Icon icon={SettingsIcon} />
            {saved ? "Saved" : "Setup"}
          </button>
        </div>
      </header>

      {teaching && <div className="teach-bar" role="status">
        <span className="recording-dot" aria-hidden="true" />
        <span>Watching to learn · {teaching.steps} step{teaching.steps === 1 ? "" : "s"}</span>
        <button className="secondary" onClick={() => void invoke<{ name: string }>("teach_stop")
          .then((taught) => companion.nudge("Learned it", `Saved the skill "${taught.name}". Ask me to do it any time.`, [], true),
            (error) => setError(String(error)))}>Stop and learn it</button>
      </div>}
      {!showSettings && !touring && <nav className="tab-row" aria-label="Nova tools">
        <button className="tab" aria-pressed={tab === "companion"} onClick={() => setTab("companion")}>
          <Icon icon={MessageSquare} />Companion
        </button>
        <button className="tab" aria-pressed={tab === "tasks"} onClick={() => setTab("tasks")}>
          <Icon icon={ListChecks} />Tasks
        </button>
      </nav>}

      {touring ? <Onboarding settings={settings} setSettings={setSettings} onFinish={saveSettings} />
      : showSettings ? <SettingsPanel settings={settings} setSettings={setSettings} onSave={() => saveSettings()}
          onRetour={() => { setShowSettings(false); setTouring(true); }} refreshMemory={companion.refreshMemory} />
      : tab === "companion" ? companion.content
      : <TasksPanel board={board} setBoard={setBoard} busy={busy} setBusy={setBusy} onError={setError}
          onHelp={(prompt) => { setTab("companion"); companion.send(prompt); }}
          sittingWith={sitting} onSit={sit} />}

      {error && <div className="error" role="alert">
        <Icon icon={TriangleAlert} /><span>{error}</span>
      </div>}
    </div>
  );
}
