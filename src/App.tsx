import { useEffect, useRef, useState, useCallback, type DragEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCompanion, type Attachment } from "./Companion";
import { playAudio, type Speech } from "./audio";
import { NovaAvatar, type Emotion } from "./NovaAvatar";
// Icons are decoration; the label beside them is what a screen reader and the smoke test read.
import { Icon, Pin, Crosshair, SettingsIcon, MessageSquare, ListChecks, Check, Scissors, Sparkles,
  Activity, Download, Save, TriangleAlert, Plus, X } from "./icons";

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
  speak_replies: boolean;
  voice_engine: "system" | "local" | "cloud";
  voice_cloud: "openai" | "gemini" | "openrouter";
  voice_name: string;
  voice_cloud_model: string;
  voice_api_key: string;
  kokoro_model: string;
  kokoro_voices_dir: string;
  voice_local_name: string;
  custom_actions: { label: string; prompt: string }[];
  grounding: boolean;
  second_brain: string;
  allow_actions: boolean;
  skip_allow: boolean;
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
    speak_replies: false,
    voice_engine: "system", voice_cloud: "openai", voice_name: "", voice_cloud_model: "", voice_api_key: "",
    kokoro_model: "", kokoro_voices_dir: "", voice_local_name: "af_heart",
    custom_actions: [], grounding: true,
    second_brain: "", allow_actions: false, skip_allow: false,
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
    speak_replies: false,
    voice_engine: "system", voice_cloud: "openai", voice_name: "", voice_cloud_model: "", voice_api_key: "",
    kokoro_model: "", kokoro_voices_dir: "", voice_local_name: "af_heart",
    custom_actions: [], grounding: true,
    second_brain: "", allow_actions: false, skip_allow: false,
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
  // A voice that could not speak says why here, next to the engine that was chosen.
  const [voiceNotice, setVoiceNotice] = useState("");
  const [testingVoice, setTestingVoice] = useState(false);
  // What the notes folder resolves to, shown next to its Check / Create buttons.
  const [brainLines, setBrainLines] = useState<string[]>([]);
  const [checkingBrain, setCheckingBrain] = useState(false);
  // First-run voice download; logs { step, done, total } on "nova-whisper" while it runs.
  const [download, setDownload] = useState<{ step: string; done: number; total: number } | null>(null);
  // Same shape for the local Kokoro voice, on its own event so the two never overwrite each other.
  const [kokoroDownload, setKokoroDownload] = useState<{ step: string; done: number; total: number } | null>(null);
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
  const companion = useCompanion(openCompanion, settings.custom_actions);
  // The arc and the answer bubble share the frozen window. Neither may depend on `busy`: the
  // bubble has to stay put while its own question is being answered.
  // A running answer keeps its window even if you pause; the arc does not.
  const radial = !open && Boolean(companion.selection || companion.bubble)
    && (!paused || Boolean(companion.bubble));
  const width = companion.bubble ? (companion.bubble.wide ? 360 : 300) : radial ? 228 : compact ? 310 : 360;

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
    const progress = listen<{ step: string; done: number; total: number }>("nova-whisper", (e) => {
      setDownload(e.payload);
    });
    const kokoroProgress = listen<{ step: string; done: number; total: number }>("nova-kokoro", (e) => {
      setKokoroDownload(e.payload);
    });
    // A fallback is the only thing the dispatcher announces: by then the Windows voice has spoken.
    const fallback = listen<{ engine: string; message: string }>("nova-speech", (e) => {
      setVoiceNotice(e.payload.message);
    });
    return () => {
      un.then((f) => f());
      progress.then((f) => f());
      kokoroProgress.then((f) => f());
      fallback.then((f) => f());
    };
  }, []);

  // Fetches the model and whisper.cpp itself, so push-to-talk works on a machine with nothing
  // installed. The command writes settings.json, so the panel only has to show the new paths.
  const downloadVoice = useCallback(async () => {
    setDownload({ step: "starting", done: 0, total: 0 });
    setError(null);
    try {
      setSettings(await invoke<Settings>("download_whisper"));
      setSaved(true);
    } catch (e) {
      setError(String(e));
    } finally {
      setDownload(null);
    }
  }, []);

  // Fetches the Kokoro model and voice packs so replies can be read offline. The command writes
  // settings.json; the local engine picks the new paths up from there on its next speak.
  const downloadKokoro = useCallback(async () => {
    setKokoroDownload({ step: "starting", done: 0, total: 0 });
    setVoiceNotice("");
    try {
      setSettings(await invoke<Settings>("download_kokoro"));
      setSaved(true);
    } catch (e) {
      setVoiceNotice(String(e));
    } finally {
      setKokoroDownload(null);
    }
  }, []);

  // The engine reads settings.json, so the test saves what is on screen first: otherwise a freshly
  // typed key would not be the one that speaks. It needs no reply, only the panel.
  const testVoice = useCallback(async () => {
    setTestingVoice(true);
    setVoiceNotice("");
    try {
      await invoke("save_settings", { settings });
      playAudio(await invoke<Speech | null>("speak_text", { text: "This is how Nova will read your replies." }));
      setSaved(true);
    } catch (e) {
      setVoiceNotice(String(e));
    } finally {
      setTestingVoice(false);
    }
  }, [settings]);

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
      speak_replies: current.speak_replies,
      // The voice is a choice of its own: switching chat provider must not silently reset it.
      voice_engine: current.voice_engine,
      voice_cloud: current.voice_cloud,
      voice_name: current.voice_name,
      voice_cloud_model: current.voice_cloud_model,
      voice_api_key: current.voice_api_key,
      kokoro_model: current.kokoro_model,
      kokoro_voices_dir: current.kokoro_voices_dir,
      voice_local_name: current.voice_local_name,
      // The user's own buttons and the grounding switch are theirs, not the provider's.
      custom_actions: current.custom_actions,
      grounding: current.grounding,
      // The notes folder and its safety switches belong to the user too.
      second_brain: current.second_brain,
      allow_actions: current.allow_actions,
      skip_allow: current.skip_allow,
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

  // Check resolves the folder as-is; Create makes the starter layout without ever overwriting.
  // Neither saves: the path itself is saved with the rest of the form.
  const checkBrain = async (create: boolean) => {
    setCheckingBrain(true);
    setBrainLines([]);
    try {
      setBrainLines(await invoke<string[]>(create ? "brain_create" : "brain_check", {
        path: settings.second_brain,
      }));
    } catch (error) {
      setBrainLines([String(error)]);
    } finally {
      setCheckingBrain(false);
    }
  };

  // One row per custom action: edited in place, saved with the rest of the form on Save.
  const editAction = (index: number, patch: Partial<{ label: string; prompt: string }>) => setSettings({
    ...settings,
    custom_actions: settings.custom_actions.map((action, i) => (i === index ? { ...action, ...patch } : action)),
  });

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

  if (radial) return <div className={`selection-arc${companion.bubble ? " bubble-stage" : ""}`} ref={cardRef} {...drag}
    role={companion.bubble ? undefined : "toolbar"}
    aria-label={companion.bubble ? "Nova's answer" : "Actions for selected text"}
    onPointerEnter={() => setHovering(true)} onPointerLeave={() => setHovering(false)}>
    <span className="arc-center" aria-hidden="true"><NovaAvatar emotion={companion.busy ? "thinking" : "listening"} /></span>
    {companion.bubble ? companion.bubbleView : companion.selectionActions.map(([action, label], index) => <button key={action}
      className={`arc-bubble arc-bubble-${index}`}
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
          {task.steps.length > 0 && <span className="status-count">{doneCount}/{task.steps.length}</span>}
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

      {!showSettings && <nav className="tab-row" aria-label="Nova tools">
        <button className="tab" aria-pressed={tab === "companion"} onClick={() => setTab("companion")}>
          <Icon icon={MessageSquare} />Companion
        </button>
        <button className="tab" aria-pressed={tab === "tasks"} onClick={() => setTab("tasks")}>
          <Icon icon={ListChecks} />Tasks
        </button>
      </nav>}

      {showSettings ? (
        <div className="settings">
          <label>Quick actions</label>
          {settings.custom_actions.map((action, index) => (
            <div className="action-editor" key={index}>
              <input
                className="task-input"
                aria-label={`Action ${index + 1} label`}
                placeholder="Chip label"
                maxLength={24}
                value={action.label}
                onChange={(e) => editAction(index, { label: e.target.value })}
              />
              <input
                className="task-input"
                aria-label={`Action ${index + 1} prompt`}
                placeholder="Instruction to send"
                maxLength={500}
                value={action.prompt}
                onChange={(e) => editAction(index, { prompt: e.target.value })}
              />
              <button
                className="ghost"
                aria-label={`Remove action ${index + 1}`}
                onClick={() => setSettings({
                  ...settings,
                  custom_actions: settings.custom_actions.filter((_, i) => i !== index),
                })}
              >
                <Icon icon={X} />
              </button>
            </div>
          ))}
          {settings.custom_actions.length < 8 && (
            <button className="secondary add-action" onClick={() => setSettings({
              ...settings,
              custom_actions: [...settings.custom_actions, { label: "", prompt: "" }],
            })}>
              <Icon icon={Plus} />Add action
            </button>
          )}
          {/* Grounding sends the window in front to the provider in Cloud mode, so it is a switch
              the user can see and turn off rather than a hidden default. */}
          <label className="setting-toggle">
            <input
              type="checkbox"
              checked={settings.grounding}
              onChange={(e) => setSettings({ ...settings, grounding: e.target.checked })}
            />
            Ground answers in the app in front
          </label>
          <label>Second brain · notes folder</label>
          <input
            aria-label="Notes folder"
            className="task-input"
            placeholder="Path to your notes (blank = off)"
            value={settings.second_brain}
            onChange={(e) => setSettings({ ...settings, second_brain: e.target.value })}
          />
          <div className="row">
            <button className="secondary" disabled={checkingBrain || !settings.second_brain.trim()}
              onClick={() => void checkBrain(false)}>
              Check
            </button>
            <button className="secondary" disabled={checkingBrain || !settings.second_brain.trim()}
              onClick={() => void checkBrain(true)}>
              Create starter notes
            </button>
          </div>
          {brainLines.length > 0 && (
            <div className="note" role="status">{brainLines.join(" · ")}</div>
          )}
          <label className="setting-toggle">
            <input
              type="checkbox"
              checked={settings.allow_actions}
              onChange={(e) => setSettings({
                ...settings,
                allow_actions: e.target.checked,
                // Skipping confirmations only means something when actions exist.
                skip_allow: e.target.checked ? settings.skip_allow : false,
              })}
            />
            Let Nova edit notes and run commands
          </label>
          {settings.allow_actions && (
            <label className="setting-toggle">
              <input
                type="checkbox"
                checked={settings.skip_allow}
                onChange={(e) => setSettings({ ...settings, skip_allow: e.target.checked })}
              />
              Go ahead without asking first (blocked steps stay blocked)
            </label>
          )}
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
            <button className="secondary" disabled={testingProvider} onClick={() => void checkProvider(false)}>
              <Icon icon={Activity} />Test Ollama
            </button>
          </div>
          <label>Cloud reasoning and vision</label>
          <input className="task-input" aria-label="Cloud endpoint" placeholder={settings.provider === "openai" ? settings.base_url : "https://api.openai.com/v1"}
            value={settings.cloud_base_url} onChange={(e) => setSettings({ ...settings, cloud_base_url: e.target.value })} />
          <input className="task-input" aria-label="Cloud model" placeholder={settings.provider === "openai" ? settings.model : "gpt-4o-mini"}
            value={settings.cloud_model} onChange={(e) => setSettings({ ...settings, cloud_model: e.target.value })} />
          <input className="task-input" aria-label="Cloud API key" type="password" placeholder="API key (optional if set by environment)"
            value={settings.cloud_api_key} onChange={(e) => setSettings({ ...settings, cloud_api_key: e.target.value })} />
          <button className="secondary" disabled={testingProvider} onClick={() => void checkProvider(true)}>
            <Icon icon={Activity} />Test cloud
          </button>
          {providerTest && <div className="note" role="status">{providerTest}</div>}
          <label>Read-aloud voice</label>
          <div className="voice-section">
            <select className="task-input" aria-label="Voice engine" value={settings.voice_engine}
              onChange={(e) => setSettings({ ...settings, voice_engine: e.target.value as Settings["voice_engine"] })}>
              <option value="system">System · Windows voice</option>
              <option value="cloud">Cloud · OpenAI, Gemini or OpenRouter</option>
              {settings.kokoro_model
                ? <option value="local">Local · Kokoro 82M, offline</option>
                : <option value="local" disabled>Local · Kokoro, not installed</option>}
            </select>
            {settings.voice_engine === "cloud" && <>
              <select className="task-input" aria-label="Cloud voice provider" value={settings.voice_cloud}
                onChange={(e) => setSettings({ ...settings, voice_cloud: e.target.value as Settings["voice_cloud"] })}>
                <option value="openai">OpenAI</option>
                <option value="gemini">Gemini</option>
                <option value="openrouter">OpenRouter</option>
              </select>
              <input className="task-input" aria-label="Cloud voice model" placeholder="Model (blank uses the provider's)"
                value={settings.voice_cloud_model}
                onChange={(e) => setSettings({ ...settings, voice_cloud_model: e.target.value })} />
              <input className="task-input" aria-label="Cloud voice name" placeholder="Voice (blank uses the provider's)"
                value={settings.voice_name}
                onChange={(e) => setSettings({ ...settings, voice_name: e.target.value })} />
              <input className="task-input" aria-label="Voice API key" type="password"
                placeholder="Voice key (blank uses the cloud or provider key)"
                value={settings.voice_api_key}
                onChange={(e) => setSettings({ ...settings, voice_api_key: e.target.value })} />
            </>}
            {settings.voice_engine === "local" && <select className="task-input" aria-label="Local voice"
              value={settings.voice_local_name}
              onChange={(e) => setSettings({ ...settings, voice_local_name: e.target.value })}>
              <option value="af_heart">Heart · US female</option>
              <option value="af_bella">Bella · US female</option>
              <option value="am_adam">Adam · US male</option>
            </select>}
            <div className="row">
              <button className="secondary" disabled={testingVoice} onClick={() => void testVoice()}>
                {testingVoice ? "Testing…" : "Test voice"}
              </button>
              {/* Measured against the pinned files: int8 model_quantized.onnx is 92.4 MB and the
                  three voice packs are 0.5 MB each. */}
              <span className="note">{settings.kokoro_model
                ? "Local voice · Kokoro 82M installed"
                : "Local voice · Kokoro 82M, ≈ 94 MB"}</span>
              <button className="secondary" disabled={kokoroDownload !== null} onClick={() => void downloadKokoro()}>
                <Icon icon={Download} />
                {kokoroDownload === null
                  ? "Download"
                  : kokoroDownload.total > 0
                    ? `${Math.round((kokoroDownload.done / kokoroDownload.total) * 100)}% of ${kokoroDownload.step.endsWith(".bin") ? kokoroDownload.step.replace(".bin", "") : "the model"}`
                    : "Downloading…"}
              </button>
            </div>
            {voiceNotice && <div className="note" role="status">{voiceNotice}</div>}
          </div>
          <label>Local push-to-talk · Whisper</label>
          <input className="task-input" aria-label="Whisper executable" placeholder="whisper-cli.exe path (optional)"
            value={settings.whisper_cli} onChange={(e) => setSettings({ ...settings, whisper_cli: e.target.value })} />
          <input className="task-input" aria-label="Whisper model file" placeholder="Whisper model file path"
            value={settings.whisper_model} onChange={(e) => setSettings({ ...settings, whisper_model: e.target.value })} />
          <div className="row">
            <button className="secondary" disabled={download !== null} onClick={() => void downloadVoice()}>
              <Icon icon={Download} />
              {download === null
                ? "Download voice (83 MB)"
                : download.total > 0
                  ? `${Math.round((download.done / download.total) * 100)}% of ${download.step === "model" ? "the model" : "whisper.cpp"}`
                  : "Downloading…"}
            </button>
          </div>
          <button className="primary" onClick={saveSettings}>
            <Icon icon={Save} />Save settings
          </button>
        </div>
      ) : tab === "companion" ? companion.content : finished || task.goal === "" ? (
        <div className="goal-row">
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
          {/* Enter still works; the button is there so the field does not look like a dead end. */}
          <button className="primary" onClick={start} disabled={busy || !goalInput.trim()}>
            <Icon icon={Sparkles} />Plan
          </button>
        </div>
      ) : current ? (
        <div className="step-card">
          <div className="task-label">{task.goal}</div>
          <div className="step-text">{busy ? "Nova is thinking..." : current.text}</div>
          <div className="row">
            <button className="primary" onClick={done} disabled={busy}>
              <Icon icon={Check} />Done
            </button>
            <button className="secondary" onClick={split} disabled={busy}>
              <Icon icon={Scissors} />Split smaller
            </button>
          </div>
        </div>
      ) : null}

      {task.note && !showSettings && tab === "tasks" && <div className="note">{task.note}</div>}
      {error && <div className="error" role="alert">
        <Icon icon={TriangleAlert} /><span>{error}</span>
      </div>}
    </div>
  );
}
