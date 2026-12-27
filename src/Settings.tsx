import { useCallback, useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { playAudio, type Speech } from "./audio";
import { Markdown } from "./markdown";
import { UPDATES } from "./whatsnew";
import { MemoryCards } from "./Memory";
import { ActivityPage } from "./Activity";
import { NovaAvatar } from "./NovaAvatar";
import { Icon, Activity, Download, Save, Plus, X, Trash2, Timer, Bell, Plug, RefreshCw, Eye } from "./icons";

export type Provider = "openai" | "ollama";

export type Settings = {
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
  canary_model: string;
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
  remember_chats: boolean;
  lite_mode: boolean;
  backup_local: boolean;
  morning_briefing: boolean;
  focus_distractions: string;
  mic_device: string;
  user_name: string;
  onboarded: boolean;
  shortcuts: Shortcuts;
  keep_listening: boolean;
  wake_word: boolean;
  live_model: string;
  live_voice: string;
  live_api_key: string;
  personality: string;
  look: string;
  connections: Connection[];
  sync_folder: string;
  sync_passphrase: string;
  route: "ask" | "auto" | "reason";
  pronunciations: string;
  translate_to: string;
  evening_recap: boolean;
  recap_hour: number;
  notice_stuck: boolean;
};

export type Shortcuts = { summon: string; ask: string; snip: string; voice: string; generate: string; live: string };
export type Connection = { name: string; command: string; args: string[]; env: string[]; url: string; enabled: boolean };

// Ids match PERSONAS in companion.rs; the style itself lives there, in the prompt.
export const PERSONALITIES: { id: string; name: string; blurb: string }[] = [
  { id: "nova", name: "Nova", blurb: "Warm and clear. The default." },
  { id: "sage", name: "Sage", blurb: "Calm, precise, fewest words." },
  { id: "spark", name: "Spark", blurb: "Upbeat and playful, still brief." },
  { id: "noir", name: "Noir", blurb: "Dry, deadpan wit. Helpful first." },
  { id: "coach", name: "Coach", blurb: "Warm, direct, next steps." },
];
// A look tints the same sprite; App applies the filter to every avatar.
export const LOOKS: { id: string; name: string; filter: string }[] = [
  { id: "nova", name: "Nova", filter: "none" },
  { id: "ember", name: "Ember", filter: "hue-rotate(-28deg) saturate(1.35)" },
  { id: "aurora", name: "Aurora", filter: "hue-rotate(110deg) saturate(1.1)" },
  { id: "frost", name: "Frost", filter: "hue-rotate(185deg) saturate(0.85) brightness(1.08)" },
  { id: "mono", name: "Mono", filter: "grayscale(1) contrast(1.1)" },
];
const LIVE_VOICES = ["Kore", "Puck", "Charon", "Aoede", "Fenrir", "Leda", "Orus", "Zephyr"];
const SHORTCUT_NAMES: [keyof Shortcuts, string][] = [
  ["summon", "Summon Nova"], ["ask", "Ask about the pointer"], ["snip", "Snip the screen"],
  ["voice", "Push to talk (hold)"], ["generate", "Suggest at the caret"], ["live", "Start or end a Live call"],
];

// Shown until load_settings answers; Rust's Default is the real source.
export const DEFAULT_SETTINGS: Settings = {
  provider: "openai", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini", api_key: "",
  local_base_url: "http://localhost:11434", local_model: "qwen3.5:0.8b", local_vision_model: "qwen3.5:0.8b",
  cloud_base_url: "", cloud_model: "", cloud_api_key: "",
  canary_model: "", speak_replies: false,
  voice_engine: "system", voice_cloud: "openai", voice_name: "", voice_cloud_model: "", voice_api_key: "",
  kokoro_model: "", kokoro_voices_dir: "", voice_local_name: "af_heart",
  custom_actions: [], grounding: true, second_brain: "", allow_actions: false, skip_allow: false,
  remember_chats: true, lite_mode: false, backup_local: true, morning_briefing: true,
  focus_distractions: "", mic_device: "", user_name: "", onboarded: true,
  shortcuts: { summon: "Ctrl+Alt+N", ask: "Ctrl+Alt+A", snip: "Ctrl+Alt+S", voice: "Ctrl+Alt+V", generate: "Ctrl+Alt+G", live: "Ctrl+Alt+L" },
  keep_listening: false, wake_word: false, live_model: "gemini-3.8-live", live_voice: "Kore", live_api_key: "",
  personality: "nova", look: "nova", connections: [], sync_folder: "", sync_passphrase: "", route: "auto", pronunciations: "", translate_to: "English",
  evening_recap: true, recap_hour: 18, notice_stuck: true,
};

type Progress = { step: string; done: number; total: number } | null;
export type Reminder = { id: string; text: string; due: number; repeat: unknown; job: boolean };
export type FocusStatus = { active: boolean; task: string; minutes: number; left_secs: number };
type Skill = { slug: string; name: string; description: string; own: boolean };
type AgentRun = { id: string; title: string; task: string; state: string; result: string };
type ConversationStatus = { count: number; last_at: number | null; enabled: boolean };

const PAGES = ["Home", "Activity", "Memory", "Abilities", "Connections", "Model", "Appearance", "Speaking", "Listening", "Shortcuts", "General", "Second brain", "What's new"] as const;
type Page = typeof PAGES[number];

// The chords the panel and tour show; the Shortcuts page edits the real ones.
export const SHORTCUTS: [string, string][] = [
  ["Ctrl+Alt+N", "Summon Nova: the one-line command pill at the pointer"],
  ["Ctrl+Alt+A", "Ask about whatever is under the pointer"],
  ["Ctrl+Alt+S", "Snip a region of the screen and explain it"],
  ["Ctrl+Alt+V (hold)", "Push to talk · a quick tap listens hands-free"],
  ["Mouse side button 2 (hold)", "Push to talk"],
  ["Ctrl+Alt+G", "Suggest or rewrite text at the caret · Tab accepts"],
  ["Alt (hold and rest)", "Describe the spot under the pointer"],
  ["Alt + scroll over Nova", "Browse recently copied text"],
  ["Esc", "Dismiss the bubble, the menu or the panel"],
];

const repeatLabel = (repeat: unknown) => {
  if (!repeat) return "";
  if (typeof repeat === "string") return ` · ${repeat}`;
  const minutes = (repeat as { minutes?: number }).minutes ?? 0;
  return minutes % 60 === 0 ? ` · every ${minutes / 60} h` : ` · every ${minutes} min`;
};
export const dueLabel = (secs: number) => new Date(secs * 1000).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit", month: "short", day: "numeric" });

function Toggle({ checked, onChange, children }: { checked: boolean; onChange: (value: boolean) => void; children: ReactNode }) {
  return <label className="setting-toggle">
    <input type="checkbox" checked={checked} onChange={(e) => onChange(e.target.checked)} />
    <span>{children}</span>
  </label>;
}

export function SettingsPanel({ settings, setSettings, onSave, onRetour, refreshMemory }: {
  settings: Settings;
  setSettings: (update: Settings | ((current: Settings) => Settings)) => void;
  onSave: () => Promise<void>;
  onRetour: () => void;
  refreshMemory: () => void;
}) {
  const [page, setPage] = useState<Page>("Home");
  const [notice, setNotice] = useState("");
  const [providerTest, setProviderTest] = useState("");
  const [testingProvider, setTestingProvider] = useState(false);
  const [voiceNotice, setVoiceNotice] = useState("");
  const [testingVoice, setTestingVoice] = useState(false);
  const [brainLines, setBrainLines] = useState<string[]>([]);
  const [checkingBrain, setCheckingBrain] = useState(false);
  const [download, setDownload] = useState<Progress>(null);
  const [kokoroDownload, setKokoroDownload] = useState<Progress>(null);
  const [reminders, setReminders] = useState<Reminder[]>([]);
  const [focus, setFocus] = useState<FocusStatus | null>(null);
  const [focusMinutes, setFocusMinutes] = useState(25);
  const [focusTask, setFocusTask] = useState("");
  const [draft, setDraft] = useState({ text: "", due: "in 30m", repeat: "", job: false });
  const [skills, setSkills] = useState<Skill[]>([]);
  const [conversation, setConversation] = useState<ConversationStatus | null>(null);
  const [mics, setMics] = useState<MediaDeviceInfo[]>([]);
  const [agents, setAgents] = useState<AgentRun[]>([]);
  const [agentDraft, setAgentDraft] = useState({ title: "", task: "" });
  const [skillLink, setSkillLink] = useState("");
  // Teach by showing: what to call it, whether Nova is watching, and what it learned.
  const [teachTitle, setTeachTitle] = useState("");
  const [teaching, setTeaching] = useState<{ recording: boolean; steps: number }>({ recording: false, steps: 0 });
  const [taught, setTaught] = useState<{ name: string; description: string; steps: string; recorded: string[] } | null>(null);
  useEffect(() => {
    const off = listen<{ recording: boolean; steps: number }>("nova-teach", (e) => setTeaching(e.payload));
    return () => { void off.then((dispose) => dispose()); };
  }, []);
  const [connectionNotes, setConnectionNotes] = useState<Record<number, string>>({});

  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => setSettings((current) => ({ ...current, [key]: value }));
  const fail = (error: unknown) => setNotice(String(error));

  const refresh = useCallback(() => {
    void invoke<Reminder[] | null>("list_reminders").then((list) => setReminders(list ?? []), () => {});
    void invoke<FocusStatus>("focus_status").then(setFocus, () => {});
    void invoke<AgentRun[] | null>("list_agents").then((list) => setAgents(list ?? []), () => {});
  }, []);

  useEffect(() => {
    refresh();
    const subscriptions = [
      listen<Progress>("nova-canary", (e) => setDownload(e.payload)),
      listen<Progress>("nova-kokoro", (e) => setKokoroDownload(e.payload)),
      listen<{ message: string }>("nova-speech", (e) => setVoiceNotice(e.payload.message)),
      listen("nova-reminder", refresh),
      listen("nova-agent", refresh),
      listen<FocusStatus>("nova-focus-status", (e) => setFocus(e.payload)),
    ];
    // The countdown on Home: one tick a second while a block runs.
    const timer = window.setInterval(() => setFocus((current) => current?.active
      ? { ...current, left_secs: Math.max(0, current.left_secs - 1) } : current), 1000);
    return () => {
      window.clearInterval(timer);
      subscriptions.forEach((s) => void s.then((dispose) => dispose()));
    };
  }, [refresh]);

  useEffect(() => {
    setNotice("");
    if (page === "Abilities") void invoke<Skill[] | null>("list_skills").then((list) => setSkills(list ?? []), fail);
    if (page === "Memory") {
      void invoke<ConversationStatus>("conversation_status").then(setConversation, () => {});
    }
    if (page === "Listening") {
      void navigator.mediaDevices?.enumerateDevices()
        .then((devices) => setMics(devices.filter((device) => device.kind === "audioinput")), () => {});
    }
  }, [page]);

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

  const checkBrain = async (create: boolean, path = settings.second_brain) => {
    setCheckingBrain(true);
    setBrainLines([]);
    try {
      setBrainLines(await invoke<string[]>(create ? "brain_create" : "brain_check", { path }));
    } catch (error) {
      setBrainLines([String(error)]);
    } finally {
      setCheckingBrain(false);
    }
  };

  const createOnDesktop = async () => {
    try {
      const path = await invoke<string>("default_brain_path", { name: settings.user_name });
      set("second_brain", path);
      await checkBrain(true, path);
    } catch (error) {
      setBrainLines([String(error)]);
    }
  };

  // The engine reads settings.json, so the test saves what is on screen first.
  const testVoice = async () => {
    setTestingVoice(true);
    setVoiceNotice("");
    try {
      await invoke("save_settings", { settings });
      // The user's name at the end: the word a voice most often gets wrong is the one that matters.
      const name = settings.user_name.trim();
      playAudio(await invoke<Speech | null>("speak_text", { text: `This is how Nova will read your replies${name ? `, ${name}` : ""}.` }));
    } catch (error) {
      setVoiceNotice(String(error));
    } finally {
      setTestingVoice(false);
    }
  };

  const runDownload = async (command: string, setProgress: (p: Progress) => void, onError: (e: string) => void) => {
    setProgress({ step: "starting", done: 0, total: 0 });
    try {
      // Only what the download set: the rest of the form may hold edits not saved yet.
      const updated = await invoke<Settings>(command);
      setSettings((current) => ({ ...current, canary_model: updated.canary_model, kokoro_model: updated.kokoro_model,
        kokoro_voices_dir: updated.kokoro_voices_dir }));
    } catch (error) {
      onError(String(error));
    } finally {
      setProgress(null);
    }
  };

  const editAction = (index: number, patch: Partial<{ label: string; prompt: string }>) => set("custom_actions",
    settings.custom_actions.map((action, i) => (i === index ? { ...action, ...patch } : action)));

  const setConnection = (index: number, patch: Partial<Connection>) => set("connections",
    settings.connections.map((c, i) => (i === index ? { ...c, ...patch } : c)));
  const testConnection = (index: number) => {
    setConnectionNotes((notes) => ({ ...notes, [index]: "Starting…" }));
    void invoke<{ name: string }[]>("test_connection", { connection: settings.connections[index] }).then(
      (tools) => setConnectionNotes((notes) => ({ ...notes, [index]: `${tools.length} tools: ${tools.map((t) => t.name).join(", ").slice(0, 200)}` })),
      (error) => setConnectionNotes((notes) => ({ ...notes, [index]: String(error) })));
  };

  const left = focus?.active ? `${Math.floor(focus.left_secs / 60)}:${String(focus.left_secs % 60).padStart(2, "0")}` : "";

  const pages: Record<Page, ReactNode> = {
    "Home": <>
      <h2>{settings.user_name ? `Hi, ${settings.user_name}.` : "Hi."} Here's what's on.</h2>
      <label>Focus</label>
      {focus?.active ? <div className="row">
        <span className="focus-clock"><Icon icon={Timer} />{left} left{focus.task && ` · ${focus.task}`}</span>
        <button className="secondary" onClick={() => void invoke<FocusStatus>("stop_focus").then(setFocus, fail)}>Stop</button>
      </div> : <div className="row">
        <input className="task-input narrow" type="number" min={5} max={240} aria-label="Focus minutes"
          value={focusMinutes} onChange={(e) => setFocusMinutes(Number(e.target.value))} />
        <input className="task-input" aria-label="Focus task" placeholder="What are you working on?"
          value={focusTask} onChange={(e) => setFocusTask(e.target.value)} />
        <button className="secondary" onClick={() => void invoke<FocusStatus>("start_focus", { minutes: focusMinutes, task: focusTask }).then(setFocus, fail)}>
          <Icon icon={Timer} />Focus</button>
      </div>}
      <label>Reminders &amp; jobs</label>
      {reminders.length === 0 && <div className="note">Nothing scheduled. Try "remind me in 10 minutes to stretch".</div>}
      <ul className="reminder-list">
        {reminders.map((r) => <li key={r.id}>
          <Icon icon={r.job ? Activity : Bell} />
          <span className="reminder-text">{r.text}</span>
          <span className="note">{dueLabel(r.due)}{repeatLabel(r.repeat)}</span>
          <button className="ghost" aria-label={`Remove ${r.text}`}
            onClick={() => void invoke("cancel_reminder", { id: r.id }).then(refresh, fail)}><Icon icon={X} /></button>
        </li>)}
      </ul>
      <form className="reminder-form" onSubmit={(e) => {
        e.preventDefault();
        void invoke("add_reminder", draft).then(() => { setDraft({ ...draft, text: "" }); refresh(); }, fail);
      }}>
        <input className="task-input" aria-label="Reminder text" placeholder={draft.job ? "What should Nova do?" : "Remind me to…"} required
          value={draft.text} onChange={(e) => setDraft({ ...draft, text: e.target.value })} />
        <input className="task-input narrow" aria-label="When" title='"in 10m", "18:30", "tomorrow 9:00"'
          value={draft.due} onChange={(e) => setDraft({ ...draft, due: e.target.value })} />
        <select className="task-input narrow" aria-label="Repeat" value={draft.repeat} onChange={(e) => setDraft({ ...draft, repeat: e.target.value })}>
          <option value="">Once</option><option value="daily">Daily</option><option value="weekdays">Weekdays</option>
          <option value="weekly">Weekly</option><option value="monthly">Monthly</option>
        </select>
        <button className="secondary"><Icon icon={Plus} />Add</button>
      </form>
      <Toggle checked={draft.job} onChange={(job) => setDraft({ ...draft, job })}>Run it as a job: Nova does the work when it is due</Toggle>
      <label>Background agents</label>
      {agents.length === 0 && <div className="note">Send an agent to research or write something while you carry on.</div>}
      <ul className="reminder-list">
        {agents.map((run) => <li key={run.id}>
          <Icon icon={Activity} /><span className="reminder-text">{run.title}</span>
          <span className={`note agent-${run.state}`}>{run.state === "running" ? "working…" : run.state}</span>
          {(run.state === "running" || run.state === "paused" || run.state === "interrupted") && <>
            <button className="secondary" onClick={() => void invoke("control_agent", { id: run.id, action: run.state === "running" ? "pause" : "resume" }).then(refresh, fail)}
              title={run.state === "interrupted" ? "Nova closed while this agent was working. Resume continues from its saved progress." : undefined}>
              {run.state === "running" ? "Pause" : "Resume"}</button>
            <button className="secondary" onClick={() => void invoke("control_agent", { id: run.id, action: "stop" }).then(refresh, fail)}>Stop</button>
          </>}
        </li>)}
      </ul>
      <form className="reminder-form" onSubmit={(e) => {
        e.preventDefault();
        void invoke("send_agent", agentDraft).then(() => { setAgentDraft({ title: "", task: "" }); refresh(); }, fail);
      }}>
        <input className="task-input narrow" aria-label="Agent title" placeholder="Title" required value={agentDraft.title}
          onChange={(e) => setAgentDraft({ ...agentDraft, title: e.target.value })} />
        <input className="task-input" aria-label="Agent task" placeholder="What should it do? Say everything it needs." required value={agentDraft.task}
          onChange={(e) => setAgentDraft({ ...agentDraft, task: e.target.value })} />
        <button className="secondary">Send</button>
      </form>
    </>,

    "Activity": <ActivityPage />,

    "Memory": <>
      <label>Recent conversation</label>
      <Toggle checked={settings.remember_chats} onChange={(v) => set("remember_chats", v)}>Remember recent conversations on this PC</Toggle>
      <div className="row">
        <span className="note">{conversation ? `${conversation.count} exchanges remembered` : ""}</span>
        <button className="secondary" onClick={() => void invoke("clear_conversation").then(() => {
          setConversation((c) => c && { ...c, count: 0 });
          setNotice("Conversation memory cleared.");
          refreshMemory();
        }, fail)}>Forget conversation</button>
      </div>
      <label>The shape of the day</label>
      <Toggle checked={settings.morning_briefing} onChange={(v) => set("morning_briefing", v)}>Morning: when you sit down, a card with today's reminders and your next step</Toggle>
      <div className="row">
        <Toggle checked={settings.evening_recap} onChange={(v) => set("evening_recap", v)}>Evening: what you finished today (never what you didn't), from</Toggle>
        <select className="task-input narrow" aria-label="Evening card hour" value={settings.recap_hour}
          onChange={(e) => set("recap_hour", Number(e.target.value))}>
          {[16, 17, 18, 19, 20, 21, 22].map((hour) => <option key={hour} value={hour}>{hour}:00</option>)}
        </select>
      </div>
      <Toggle checked={settings.notice_stuck} onChange={(v) => set("notice_stuck", v)}>Notice when I'm stuck: offer help once when an error appears or I've been on one thing a long time</Toggle>
      <label>What Nova knows about you</label>
      <MemoryCards />
    </>,

    "Abilities": <>
      <label>Actions</label>
      <Toggle checked={settings.allow_actions} onChange={(v) => setSettings((c) => ({ ...c, allow_actions: v, skip_allow: v && c.skip_allow }))}>
        Let Nova edit notes and run commands, click, type and schedule jobs</Toggle>
      {settings.allow_actions && <Toggle checked={settings.skip_allow} onChange={(v) => set("skip_allow", v)}>
        Go ahead without asking first (blocked steps stay blocked)</Toggle>}
      <Toggle checked={settings.grounding} onChange={(v) => set("grounding", v)}>Ground answers in the app in front</Toggle>
      <label>Quick actions</label>
      {settings.custom_actions.map((action, index) => <div className="action-editor" key={index}>
        <input className="task-input" aria-label={`Action ${index + 1} label`} placeholder="Chip label" maxLength={24}
          value={action.label} onChange={(e) => editAction(index, { label: e.target.value })} />
        <input className="task-input" aria-label={`Action ${index + 1} prompt`} placeholder="Instruction to send" maxLength={500}
          value={action.prompt} onChange={(e) => editAction(index, { prompt: e.target.value })} />
        <button className="ghost" aria-label={`Remove action ${index + 1}`}
          onClick={() => set("custom_actions", settings.custom_actions.filter((_, i) => i !== index))}><Icon icon={X} /></button>
      </div>)}
      {settings.custom_actions.length < 8 && <button className="secondary add-action"
        onClick={() => set("custom_actions", [...settings.custom_actions, { label: "", prompt: "" }])}><Icon icon={Plus} />Add action</button>}
      <label>Teach Nova by showing</label>
      <div className="note">Start watching, do the thing once in any app, then press Stop. Nova turns what you did into a skill it can repeat with your mouse and keyboard. Password fields and Nova's own shortcuts are never recorded.</div>
      {teaching.recording
        ? <div className="row teach-live">
            <span className="recording-dot" aria-hidden="true" />
            <span className="note">Watching · {teaching.steps} step{teaching.steps === 1 ? "" : "s"}</span>
            <button className="primary" onClick={() => void invoke<NonNullable<typeof taught>>("teach_stop")
              .then((result) => { setTaught(result); void invoke<Skill[] | null>("list_skills").then((list) => setSkills(list ?? [])); }, fail)}>Stop and learn it</button>
          </div>
        : <form className="reminder-form" onSubmit={(e) => {
            e.preventDefault();
            setTaught(null);
            void invoke("teach_start", { title: teachTitle }).then(() => setNotice("Watching. Do it once, then come back and press Stop."), fail);
          }}>
            <input className="task-input" aria-label="What you'll show" placeholder="What you'll show, e.g. export a report as PDF"
              value={teachTitle} onChange={(e) => setTeachTitle(e.target.value)} />
            <button className="secondary"><Icon icon={Eye} />Start watching</button>
          </form>}
      {taught && <div className="taught">
        <strong>Learned: {taught.name}</strong>
        <span className="note">{taught.description}</span>
        <details><summary>What Nova recorded ({taught.recorded.length} steps)</summary>
          <ol>{taught.recorded.map((line, i) => <li key={i}>{line}</li>)}</ol>
        </details>
      </div>}
      <label>Skills</label>
      <form className="reminder-form" onSubmit={(e) => {
        e.preventDefault();
        void invoke<string>("install_skill_link", { source: skillLink }).then((slug) => {
          setNotice(`Installed ${slug}.`);
          setSkillLink("");
          void invoke<Skill[] | null>("list_skills").then((list) => setSkills(list ?? []));
        }, fail);
      }}>
        <input className="task-input" aria-label="Skill link" placeholder="GitHub, skills.sh, owner/repo@skill or a SKILL.md link" required
          value={skillLink} onChange={(e) => setSkillLink(e.target.value)} />
        <button className="secondary"><Icon icon={Download} />Install</button>
      </form>
      {skills.length === 0 && <div className="note">No skills yet. Teach one: "remember how I do my weekly review: …"</div>}
      <ul className="reminder-list">
        {skills.map((skill) => <li key={skill.slug}>
          <span className="reminder-text"><strong>{skill.name}</strong> {skill.description}</span>
          <span className="note">{skill.own ? "Nova's" : "Second Brain"}</span>
          {skill.own && <button className="ghost" aria-label={`Delete ${skill.name}`} onClick={() => void invoke("delete_skill", { slug: skill.slug })
            .then(() => setSkills(skills.filter((s) => s.slug !== skill.slug)), fail)}><Icon icon={Trash2} /></button>}
        </li>)}
      </ul>
    </>,

    "Connections": <>
      <label>MCP servers</label>
      <div className="note">Each server's tools become Nova's. Tools a server marks read-only run freely; the rest need actions allowed and ask first.</div>
      {settings.connections.map((c, index) => <div className="connection" key={index}>
        <div className="row">
          <input className="task-input" aria-label={`Connection ${index + 1} name`} placeholder="Name, e.g. Linear" value={c.name}
            onChange={(e) => setConnection(index, { name: e.target.value })} />
          <Toggle checked={c.enabled} onChange={(v) => setConnection(index, { enabled: v })}>On</Toggle>
        </div>
        <input className="task-input" aria-label={`Connection ${index + 1} program`} placeholder="Program to run, e.g. npx" value={c.command}
          onChange={(e) => setConnection(index, { command: e.target.value })} />
        <textarea className="task-input" rows={2} aria-label={`Connection ${index + 1} arguments`} placeholder="Arguments, one per line"
          value={c.args.join("\n")} onChange={(e) => setConnection(index, { args: e.target.value.split("\n") })} />
        <input className="task-input" aria-label={`Connection ${index + 1} URL`} placeholder="…or an http(s) URL" value={c.url}
          onChange={(e) => setConnection(index, { url: e.target.value })} />
        <textarea className="task-input" rows={2} aria-label={`Connection ${index + 1} environment`} placeholder="KEY=value per line; use KEY=${VAR} to read a secret from the environment"
          value={c.env.join("\n")} onChange={(e) => setConnection(index, { env: e.target.value.split("\n") })} />
        <div className="row">
          <button className="secondary" onClick={() => testConnection(index)}><Icon icon={Plug} />Test</button>
          {c.url && !c.command && <button className="secondary" onClick={() => {
            setConnectionNotes((notes) => ({ ...notes, [index]: "Finish signing in in your browser…" }));
            void invoke("sign_in_connection", { connection: c }).then(
              () => testConnection(index),
              (error) => setConnectionNotes((notes) => ({ ...notes, [index]: String(error) })));
          }}>Sign in</button>}
          <button className="ghost" onClick={() => set("connections", settings.connections.filter((_, i) => i !== index))}><Icon icon={Trash2} />Remove</button>
          {connectionNotes[index] && <span className="note">{connectionNotes[index]}</span>}
        </div>
      </div>)}
      <button className="secondary add-action" onClick={() => set("connections", [...settings.connections,
        { name: "", command: "", args: [], env: [], url: "", enabled: true }])}><Icon icon={Plus} />Add a server</button>
      <div className="note">Or just ask: "connect the memory server" and Nova finds it and asks first.</div>
    </>,

    "Appearance": <>
      <label>Look</label>
      <div className="look-grid" role="radiogroup" aria-label="Look">
        {LOOKS.map((look) => <button key={look.id} role="radio" aria-checked={settings.look === look.id} className="look-option"
          onClick={() => set("look", look.id)}>
          <span className="look-avatar" style={{ filter: look.filter }}><NovaAvatar emotion="happy" /></span>{look.name}
        </button>)}
      </div>
      <label>Personality · how Nova talks</label>
      <div className="ob-choice persona-grid" role="radiogroup" aria-label="Personality">
        {PERSONALITIES.map((p) => <button key={p.id} role="radio" aria-checked={settings.personality === p.id} onClick={() => set("personality", p.id)}>
          <strong>{p.name}</strong><span>{p.blurb}</span>
        </button>)}
      </div>
      <div className="note">Nova's face follows what it says: a grin for good news, a frown when something went wrong.</div>
    </>,

    "Model": <>
      <label>Where Nova thinks</label>
      <div className="ob-choice route-choice" role="radiogroup" aria-label="Where Nova thinks">
        {([["ask", "Local", "Everything stays on this PC. Fast, private, simpler answers."],
          ["auto", "Auto", "Your cloud model whenever one is set up; local otherwise. Images you attach stay local."],
          ["reason", "Cloud", "Always your cloud model. Best for seeing the screen and using apps."]] as const).map(([route, name, blurb]) =>
          <button key={route} role="radio" aria-checked={settings.route === route} onClick={() => set("route", route)}>
            <strong>{name}</strong><span>{blurb}</span>
          </button>)}
      </div>
      <div className="note">Questions, Explain / Translate / Search, and task planning all use this. You can also switch it under the question box.</div>
      <label>Local · Ollama</label>
      <input className="task-input" aria-label="Local Ollama endpoint" value={settings.local_base_url} onChange={(e) => set("local_base_url", e.target.value)} />
      <input className="task-input" aria-label="Local Ollama model" value={settings.local_model} onChange={(e) => set("local_model", e.target.value)} />
      <input className="task-input" aria-label="Local vision model" placeholder="Local vision model" value={settings.local_vision_model}
        onChange={(e) => set("local_vision_model", e.target.value)} />
      <button className="secondary" disabled={testingProvider} onClick={() => void checkProvider(false)}><Icon icon={Activity} />Test Ollama</button>
      <Toggle checked={settings.lite_mode} onChange={(v) => set("lite_mode", v)}>Lite mode: fewer tools and shorter answers, for small local models</Toggle>
      <label>Cloud · any OpenAI-compatible endpoint</label>
      <input className="task-input" aria-label="Cloud endpoint" placeholder="https://api.openai.com/v1"
        value={settings.cloud_base_url} onChange={(e) => set("cloud_base_url", e.target.value)} />
      <input className="task-input" aria-label="Cloud model" placeholder="Model, e.g. gpt-4o-mini"
        value={settings.cloud_model} onChange={(e) => set("cloud_model", e.target.value)} />
      <input className="task-input" aria-label="Cloud API key" type="password" placeholder="API key (optional if set by environment)"
        value={settings.cloud_api_key} onChange={(e) => set("cloud_api_key", e.target.value)} />
      <button className="secondary" disabled={testingProvider} onClick={() => void checkProvider(true)}><Icon icon={Activity} />Test cloud</button>
      <Toggle checked={settings.backup_local} onChange={(v) => set("backup_local", v)}>If the cloud fails, answer with the local model</Toggle>
      {providerTest && <div className="note" role="status">{providerTest}</div>}
    </>,

    "Speaking": <>
      <label>Read-aloud voice</label>
      <Toggle checked={settings.speak_replies} onChange={(v) => set("speak_replies", v)}>Read replies aloud</Toggle>
      <div className="voice-section">
        <select className="task-input" aria-label="Voice engine" value={settings.voice_engine}
          onChange={(e) => set("voice_engine", e.target.value as Settings["voice_engine"])}>
          <option value="system">System · Windows voice</option>
          <option value="cloud">Cloud · OpenAI, Gemini or OpenRouter</option>
          {settings.kokoro_model ? <option value="local">Local · Kokoro 82M, offline</option>
            : <option value="local" disabled>Local · Kokoro, not installed</option>}
        </select>
        {settings.voice_engine === "cloud" && <>
          <select className="task-input" aria-label="Cloud voice provider" value={settings.voice_cloud}
            onChange={(e) => set("voice_cloud", e.target.value as Settings["voice_cloud"])}>
            <option value="openai">OpenAI</option><option value="gemini">Gemini</option><option value="openrouter">OpenRouter</option>
          </select>
          <input className="task-input" aria-label="Cloud voice model" placeholder="Model (blank uses the provider's)"
            value={settings.voice_cloud_model} onChange={(e) => set("voice_cloud_model", e.target.value)} />
          <input className="task-input" aria-label="Cloud voice name" placeholder="Voice (blank uses the provider's)"
            value={settings.voice_name} onChange={(e) => set("voice_name", e.target.value)} />
          <input className="task-input" aria-label="Voice API key" type="password" placeholder="Voice key (blank uses the cloud or provider key)"
            value={settings.voice_api_key} onChange={(e) => set("voice_api_key", e.target.value)} />
        </>}
        {settings.voice_engine === "local" && <select className="task-input" aria-label="Local voice" value={settings.voice_local_name}
          onChange={(e) => set("voice_local_name", e.target.value)}>
          <option value="af_heart">Heart · US female</option>
          <option value="af_bella">Bella · US female</option>
          <option value="am_adam">Adam · US male</option>
        </select>}
        <div className="row">
          <button className="secondary" disabled={testingVoice} onClick={() => void testVoice()}>{testingVoice ? "Testing…" : "Test voice"}</button>
          <span className="note">{settings.kokoro_model ? "Local voice · Kokoro 82M installed" : "Local voice · Kokoro 82M, ≈ 94 MB"}</span>
          <button className="secondary" disabled={kokoroDownload !== null}
            onClick={() => { setVoiceNotice(""); void runDownload("download_kokoro", setKokoroDownload, setVoiceNotice); }}>
            <Icon icon={Download} />
            {kokoroDownload === null ? "Download" : kokoroDownload.total > 0
              ? `${Math.round((kokoroDownload.done / kokoroDownload.total) * 100)}% of ${kokoroDownload.step.endsWith(".bin") ? kokoroDownload.step.replace(".bin", "") : "the model"}`
              : "Downloading…"}
          </button>
        </div>
        {voiceNotice && <div className="note" role="status">{voiceNotice}</div>}
      </div>
      <label>Pronunciations · local voice</label>
      <div className="note">One per line: the word, then how it sounds in plain words. Example: <code>Babitdor = bah bit door</code>.
        Unknown names are already read as words, not spelled; use this when the guess is off. Press Test voice to hear it.</div>
      <textarea className="task-input" rows={4} aria-label="Pronunciations" spellCheck={false}
        placeholder={"Babitdor = bah bit door\nKhonglah = kong la"}
        value={settings.pronunciations} onChange={(e) => set("pronunciations", e.target.value)} />
      <label>Live calls · Gemini</label>
      <div className="note">A two-way voice call: interrupt any time, Esc hangs up. Nova's tools still work through it. Audio goes to Google with your key.</div>
      <input className="task-input" aria-label="Gemini key for Live" type="password" placeholder="Gemini API key (blank uses the Gemini voice key)"
        value={settings.live_api_key} onChange={(e) => set("live_api_key", e.target.value)} />
      <div className="row">
        <input className="task-input" aria-label="Live model" value={settings.live_model} onChange={(e) => set("live_model", e.target.value)} />
        <select className="task-input" aria-label="Live voice" value={settings.live_voice} onChange={(e) => set("live_voice", e.target.value)}>
          {LIVE_VOICES.map((voice) => <option key={voice}>{voice}</option>)}
        </select>
      </div>
    </>,

    "Listening": <>
      <label>Microphone</label>
      <select className="task-input" aria-label="Microphone" value={settings.mic_device} onChange={(e) => set("mic_device", e.target.value)}>
        <option value="">Automatic · system default</option>
        {mics.filter((mic) => mic.deviceId && mic.deviceId !== "default").map((mic, index) =>
          <option key={mic.deviceId} value={mic.deviceId}>{mic.label || `Microphone ${index + 1}`}</option>)}
      </select>
      <label>Local push-to-talk · Canary 180M Flash</label>
      <input className="task-input" aria-label="Canary model folder" placeholder="Folder with encoder, decoder and vocab.txt"
        value={settings.canary_model} onChange={(e) => set("canary_model", e.target.value)} />
      <div className="row">
        <button className="secondary" disabled={download !== null} onClick={() => void runDownload("download_canary", setDownload, fail)}>
          <Icon icon={Download} />
          {download === null ? "Download voice (203 MB)" : download.total > 0
            ? `${Math.round((download.done / download.total) * 100)}% of ${download.step === "vocab" ? "the vocabulary" : `the ${download.step}`}`
            : "Downloading…"}
        </button>
        <span className="note">{settings.canary_model ? "Canary 180M Flash installed" : "Canary 180M Flash, ≈ 203 MB"}</span>
      </div>
      <div className="note">Hold {settings.shortcuts.voice || "Ctrl+Alt+V"} to talk, or tap it to talk hands-free.</div>
      <label>Hands-free</label>
      <Toggle checked={settings.keep_listening} onChange={(v) => set("keep_listening", v)}>Keep listening: after a spoken answer, the mic opens for a follow-up</Toggle>
      <Toggle checked={settings.wake_word} onChange={(v) => set("wake_word", v)}>Wake word: say "Hey Nova" to talk (heard and transcribed on this PC only)</Toggle>
      {settings.wake_word && !settings.canary_model && <div className="note">The wake word needs the Canary download above.</div>}
    </>,

    "Shortcuts": <>
      <label>Your shortcuts</label>
      <div className="note">Click a box and press the keys. Use Ctrl, Alt or Win with a letter, digit, Space or F1–F12. Saved shortcuts apply at once.</div>
      <table className="shortcut-table"><tbody>
        {SHORTCUT_NAMES.map(([key, what]) => <tr key={key}><td>{what}</td><td>
          <input className="task-input shortcut-input" aria-label={`${what} shortcut`} readOnly value={settings.shortcuts[key]}
            onKeyDown={(e) => {
              e.preventDefault();
              if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return;
              if (e.key === "Escape") return;
              const name = e.code.startsWith("Key") ? e.code.slice(3) : e.code.startsWith("Digit") ? e.code.slice(5)
                : e.code === "Space" ? "Space" : /^F\d+$/.test(e.key) ? e.key : "";
              if (!name) { setNotice(`${e.key} can't be a shortcut key.`); return; }
              const combo = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win", name].filter(Boolean).join("+");
              set("shortcuts", { ...settings.shortcuts, [key]: combo });
            }} />
        </td></tr>)}
      </tbody></table>
      <button className="secondary" onClick={() => set("shortcuts", DEFAULT_SETTINGS.shortcuts)}>Reset to defaults</button>
      <label>Also</label>
      <table className="shortcut-table"><tbody>
        {SHORTCUTS.slice(6).map(([keys, what]) => <tr key={keys}><td><kbd>{keys}</kbd></td><td>{what}</td></tr>)}
      </tbody></table>
    </>,

    "General": <>
      <label>You</label>
      <input className="task-input" aria-label="Your name" placeholder="What should Nova call you?" maxLength={40}
        value={settings.user_name} onChange={(e) => set("user_name", e.target.value)} />
      <label>Translate into</label>
      <input className="task-input" aria-label="Translate into" list="nova-languages" placeholder="English"
        value={settings.translate_to} onChange={(e) => set("translate_to", e.target.value)} />
      <datalist id="nova-languages">
        {["English", "Spanish", "French", "German", "Portuguese", "Italian", "Hindi", "Chinese", "Japanese", "Korean", "Arabic", "Russian"]
          .map((language) => <option key={language} value={language} />)}
      </datalist>
      <label>Focus mode distractions</label>
      <textarea className="task-input" aria-label="Distractions" rows={3} placeholder="Blank uses YouTube, Reddit, X, TikTok, Netflix, Steam, Discord…"
        value={settings.focus_distractions} onChange={(e) => set("focus_distractions", e.target.value)} />
      <label>Sync between computers</label>
      <div className="note">Pick a folder both PCs see (OneDrive, Dropbox). Reminders and skills sync every two minutes, encrypted with your passphrase; scheduled jobs stay on one PC.</div>
      <input className="task-input" aria-label="Sync folder" placeholder="e.g. C:\Users\you\OneDrive\Nova" value={settings.sync_folder}
        onChange={(e) => set("sync_folder", e.target.value)} />
      <div className="row">
        <input className="task-input" aria-label="Sync passphrase" type="password" placeholder="Passphrase, same on both PCs (8+ characters)"
          value={settings.sync_passphrase} onChange={(e) => set("sync_passphrase", e.target.value)} />
        <button className="secondary" disabled={!settings.sync_folder.trim() || settings.sync_passphrase.length < 8}
          onClick={() => void invoke("save_settings", { settings }).then(() => invoke<string>("run_sync")).then((m) => setNotice(m), fail)}>
          <Icon icon={RefreshCw} />Sync now</button>
      </div>
      <label>Help</label>
      <div className="row">
        <button className="secondary" onClick={() => void invoke<string>("save_diagnostics").then((path) => setNotice(`Saved ${path}`), fail)}>
          <Icon icon={Download} />Save diagnostics</button>
        <button className="secondary" onClick={onRetour}>Run the welcome tour again</button>
      </div>
    </>,

    "Second brain": <>
      <label>Notes folder</label>
      <input aria-label="Notes folder" className="task-input" placeholder="Path to your notes (blank = off)"
        value={settings.second_brain} onChange={(e) => set("second_brain", e.target.value)} />
      <div className="row">
        <button className="secondary" disabled={checkingBrain || !settings.second_brain.trim()} onClick={() => void checkBrain(false)}>Check</button>
        <button className="secondary" disabled={checkingBrain || !settings.second_brain.trim()} onClick={() => void checkBrain(true)}>Create starter notes</button>
        <button className="secondary" disabled={checkingBrain} onClick={() => void createOnDesktop()}>New one on my Desktop</button>
      </div>
      {brainLines.length > 0 && <div className="note" role="status">{brainLines.join(" · ")}</div>}
      <div className="note">Nova reads your AGENTS.md and _context first, cites _raw but never writes it, and keeps durable memories in _context/agent-memory.json. Skills in .agents/skills are picked up too.</div>
    </>,

    "What's new": <>
      {UPDATES.map((update) => <section key={update.version} className="whatsnew">
        <label>{update.version} · {update.date}</label>
        {update.items.map((item) => <div key={item.title} className="whatsnew-item">
          <span className={`pill ${item.kind}`}>{item.kind}</span><strong>{item.title}</strong> <span>{item.text}</span>
        </div>)}
      </section>)}
    </>,
  };

  return <div className="settings-shell">
    <nav className="settings-nav" aria-label="Setup pages">
      {PAGES.map((name) => <button key={name} className="navi" aria-current={page === name ? "page" : undefined}
        onClick={() => setPage(name)}>{name}</button>)}
    </nav>
    <div className="settings settings-page">
      {pages[page]}
      {notice && <div className="note" role="status">{notice}</div>}
      <button className="primary save-settings" onClick={() => void onSave()}><Icon icon={Save} />Save settings</button>
    </div>
  </div>;
}
