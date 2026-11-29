import { useEffect, useRef, useState, useCallback, type DragEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCompanion, type Attachment } from "./Companion";
import { NovaAvatar, type Emotion } from "./NovaAvatar";

type Mode = "follow" | "pin";
type Provider = "openai" | "ollama";

type TaskStep = { id: number; text: string; done: boolean };

type TaskState = {
  goal: string;
  steps: TaskStep[];
  cursor: number;
  note: string | null;
};

type Settings = {
  provider: Provider;
  base_url: string;
  model: string;
  api_key: string;
  local_base_url: string;
  local_model: string;
  local_vision_model: string;
  cloud_base_url: string;
  cloud_model: string;
  cloud_api_key: string;
  whisper_cli: string;
  whisper_model: string;
};

type View = { mode: Mode; paused: boolean; task: TaskState };

const EMPTY_TASK: TaskState = { goal: "", steps: [], cursor: 0, note: null };

const PROVIDER_DEFAULTS: Record<Provider, Settings> = {
  openai: {
    provider: "openai",
    base_url: "https://api.openai.com/v1",
    model: "gpt-4o-mini",
    api_key: "",
    local_base_url: "http://localhost:11434",
    local_model: "qwen3.5:0.8b",
    local_vision_model: "qwen3.5:0.8b",
    cloud_base_url: "", cloud_model: "", cloud_api_key: "",
    whisper_cli: "",
    whisper_model: "",
  },
  ollama: {
    provider: "ollama",
    base_url: "http://localhost:11434",
    model: "llama3.1",
    api_key: "",
    local_base_url: "http://localhost:11434",
    local_model: "qwen3.5:0.8b",
    local_vision_model: "qwen3.5:0.8b",
    cloud_base_url: "", cloud_model: "", cloud_api_key: "",
    whisper_cli: "",
    whisper_model: "",
  },
};

export default function App() {
  const [task, setTask] = useState<TaskState>(EMPTY_TASK);
  const [goalInput, setGoalInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<Mode>("follow");
  const [paused, setPaused] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [settings, setSettings] = useState<Settings>(PROVIDER_DEFAULTS.openai);
  const [saved, setSaved] = useState(false);
  const [providerTest, setProviderTest] = useState("");
  const [testingProvider, setTestingProvider] = useState(false);
  // Collapsed dot (default) vs. the panel it opens into.
  const [open, setOpen] = useState(false);
  const [compact, setCompact] = useState(false);
  const [tab, setTab] = useState<"companion" | "tasks">("companion");
  const openCompanion = useCallback((compact = false) => {
    setCompact(compact);
    setShowSettings(false);
    setTab("companion");
    setOpen(true);
  }, []);
  const companion = useCompanion(openCompanion);
  const radial = !open && !companion.busy && !paused && Boolean(companion.selection)
    && companion.selectionActions.length > 0;
  const width = radial ? 228 : compact ? 310 : 360;

  useEffect(() => {
    invoke<View>("get_view")
      .then((v) => {
        setTask(v.task);
        setMode(v.mode);
        setPaused(v.paused);
      })
      .catch(() => {});
    invoke<Settings>("load_settings").then(setSettings).catch(() => {});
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

  const current = task.steps[task.cursor] && !task.steps[task.cursor].done
    ? task.steps[task.cursor]
    : null;

  const run = useCallback(async (fn: () => Promise<TaskState>) => {
    setBusy(true);
    setError(null);
    try {
      setTask(await fn());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, []);

  const start = () => {
    const goal = goalInput.trim();
    if (!goal) return;
    setGoalInput("");
    run(() => invoke<TaskState>("start_task", { goal }));
  };

  const done = () => run(() => invoke<TaskState>("complete_current"));
  const split = () => run(() => invoke<TaskState>("split_current"));

  const toggleMode = () => {
    invoke("set_mode", { mode: mode === "follow" ? "pin" : "follow" }).catch(() => {});
  };

  const pickProvider = (provider: Provider) => {
    const applyDefaults = (defaults: Settings) => setSettings((current) => ({
      ...defaults,
      local_base_url: current.local_base_url,
      local_model: current.local_model,
      local_vision_model: current.local_vision_model,
      cloud_base_url: current.cloud_base_url || (current.provider === "openai" ? current.base_url : ""),
      cloud_model: current.cloud_model || (current.provider === "openai" ? current.model : ""),
      cloud_api_key: current.cloud_api_key || (current.provider === "openai" && !current.cloud_base_url ? current.api_key : ""),
      whisper_cli: current.whisper_cli,
      whisper_model: current.whisper_model,
    }));
    invoke<Settings>("provider_defaults", { provider })
      .then(applyDefaults)
      .catch(() => applyDefaults(PROVIDER_DEFAULTS[provider]));
  };

  const saveSettings = async () => {
    try {
      await invoke("save_settings", { settings });
      setSaved(true);
      setShowSettings(false);
      setError(null);
      setTimeout(() => setSaved(false), 1200);
    } catch (e) {
      setError(String(e));
    }
  };

  const checkProvider = async (cloud: boolean) => {
    setTestingProvider(true);
    setProviderTest(cloud ? "Testing cloud…" : "Testing Ollama…");
    try {
      const result = await invoke<{ model: string; text: string }>("test_provider", { settings, cloud });
      setProviderTest(`${result.model} replied: ${result.text}`);
    } catch (error) {
      setProviderTest(String(error));
    } finally {
      setTestingProvider(false);
    }
  };

  const statusLabel = paused ? "Paused" : mode === "follow" ? "Following" : "Pinned";
  const finished = task.goal !== "" && current === null;
  const doneCount = task.steps.filter((s) => s.done).length;
  const orbState = companion.recording ? "listening" : busy || companion.working ? "working"
    : companion.busy ? "thinking" : paused ? "paused" : companion.ready ? "ready" : "idle";
  const emotion: Emotion = busy || companion.working ? "working"
    : companion.busy ? "thinking"
    : error || companion.error ? "concerned"
    : paused ? "idle"
    : companion.recording ? "listening"
    : companion.ready || saved ? "happy"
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

  if (radial) return <div className="selection-wheel" ref={cardRef} {...drag}
    aria-label="Actions for selected text" onKeyDown={(e) => { if (e.key === "Escape") companion.dismissSelection(); }}>
    <button className="selection-center" onClick={companion.dismissSelection} aria-label="Dismiss selection actions"><NovaAvatar emotion="listening" /></button>
    {companion.selectionActions.map(([action, label]) => <button key={action} className="secondary"
      onClick={() => companion.runSelection(action)}>{label}</button>)}
  </div>;

  if (!open) {
    return (
      <button
        className={`dot-shell ${orbState}`}
        onClick={() => openCompanion()}
        onWheel={wheel}
        {...drag}
        title="NovaStars · Ctrl+Alt+Space"
        aria-label={companion.busy ? "Nova is thinking. Open companion" : "Open NovaStars"}
      >
        <span className="avatar-coin">
          <NovaAvatar emotion={emotion} />
          <span className="avatar-halo" />
          {companion.notice && <span className="avatar-badge" title={companion.notice} />}
          {companion.sharing && <span className="sharing-badge" title="Display sharing on" />}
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
        <span className="status-label">
          {statusLabel}
          {task.steps.length > 0 && ` · ${doneCount}/${task.steps.length}`}
        </span>
        <div className="header-actions">
          <button className="ghost" onClick={toggleMode} title="Toggle Follow / Pin">
            {mode === "follow" ? "Pin" : "Follow"}
          </button>
          <button
            className="ghost"
            onClick={() => setShowSettings((s) => !s)}
            title="Settings"
          >
            {saved ? "Saved" : "Setup"}
          </button>
        </div>
      </header>

      {!showSettings && <nav className="tab-row" aria-label="Nova tools">
        <button className="ghost" aria-pressed={tab === "companion"} onClick={() => setTab("companion")}>Companion</button>
        <button className="ghost" aria-pressed={tab === "tasks"} onClick={() => setTab("tasks")}>Tasks</button>
      </nav>}

      {showSettings ? (
        <div className="settings">
          <label>Task planner provider</label>
          <select
            aria-label="Task planner provider"
            className="task-input"
            value={settings.provider}
            onChange={(e) => pickProvider(e.target.value as Provider)}
          >
            <option value="openai">OpenAI-compatible</option>
            <option value="ollama">Local (Ollama)</option>
          </select>
          <input
            aria-label="Provider endpoint"
            className="task-input"
            placeholder="Endpoint"
            value={settings.base_url}
            onChange={(e) => setSettings({ ...settings, base_url: e.target.value })}
          />
          <input
            aria-label="Provider model"
            className="task-input"
            placeholder="Model"
            value={settings.model}
            onChange={(e) => setSettings({ ...settings, model: e.target.value })}
          />
          {settings.provider === "openai" && (
            <input
              aria-label="Provider API key"
              className="task-input"
              type="password"
              placeholder="API key"
              value={settings.api_key}
              onChange={(e) => setSettings({ ...settings, api_key: e.target.value })}
            />
          )}
          <label>Local quick actions · Ollama</label>
          <input className="task-input" aria-label="Local Ollama endpoint" value={settings.local_base_url}
            onChange={(e) => setSettings({ ...settings, local_base_url: e.target.value })} />
          <input className="task-input" aria-label="Local Ollama model" value={settings.local_model}
            onChange={(e) => setSettings({ ...settings, local_model: e.target.value })} />
          <input className="task-input" aria-label="Local vision model" placeholder="Local vision model"
            value={settings.local_vision_model} onChange={(e) => setSettings({ ...settings, local_vision_model: e.target.value })} />
          <div className="row">
            <button className="secondary" disabled={testingProvider} onClick={() => void checkProvider(false)}>Test Ollama</button>
          </div>
          <label>Cloud reasoning and vision</label>
          <input className="task-input" aria-label="Cloud endpoint" placeholder={settings.provider === "openai" ? settings.base_url : "https://api.openai.com/v1"}
            value={settings.cloud_base_url} onChange={(e) => setSettings({ ...settings, cloud_base_url: e.target.value })} />
          <input className="task-input" aria-label="Cloud model" placeholder={settings.provider === "openai" ? settings.model : "gpt-4o-mini"}
            value={settings.cloud_model} onChange={(e) => setSettings({ ...settings, cloud_model: e.target.value })} />
          <input className="task-input" aria-label="Cloud API key" type="password" placeholder="API key (optional if set by environment)"
            value={settings.cloud_api_key} onChange={(e) => setSettings({ ...settings, cloud_api_key: e.target.value })} />
          <button className="secondary" disabled={testingProvider} onClick={() => void checkProvider(true)}>Test cloud</button>
          {providerTest && <div className="note" role="status">{providerTest}</div>}
          <label>Local push-to-talk · Whisper</label>
          <input className="task-input" aria-label="Whisper executable" placeholder="whisper-cli.exe path (optional)"
            value={settings.whisper_cli} onChange={(e) => setSettings({ ...settings, whisper_cli: e.target.value })} />
          <input className="task-input" aria-label="Whisper model file" placeholder="Whisper model file path"
            value={settings.whisper_model} onChange={(e) => setSettings({ ...settings, whisper_model: e.target.value })} />
          <button className="primary" onClick={saveSettings}>
            Save settings
          </button>
        </div>
      ) : tab === "companion" ? companion.content : finished || task.goal === "" ? (
        <input
          className="task-input"
          aria-label="Task goal"
          autoFocus
          placeholder="What are you putting off right now?"
          value={goalInput}
          onChange={(e) => setGoalInput(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && start()}
          disabled={busy}
        />
      ) : current ? (
        <div className="step-card">
          <div className="task-label">{task.goal}</div>
          <div className="step-text">{busy ? "Nova is thinking..." : current.text}</div>
          <div className="row">
            <button className="primary" onClick={done} disabled={busy}>
              Done
            </button>
            <button className="secondary" onClick={split} disabled={busy}>
              Split smaller
            </button>
          </div>
        </div>
      ) : null}

      {task.note && !showSettings && tab === "tasks" && <div className="note">{task.note}</div>}
      {error && <div className="error" role="alert">{error}</div>}
    </div>
  );
}
