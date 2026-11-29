import { useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { NovaAvatar, type Emotion } from "./NovaAvatar";
import { SHORTCUTS, LOOKS, PERSONALITIES, type Settings } from "./Settings";
import { Icon, Activity, Download, ArrowLeft, ArrowRight, Check, Eye, MousePointerClick, Sparkles, FileText, ShieldCheck } from "./icons";

// The first-run tour. Every step edits the same settings object; nothing is saved until the
// last step (or Skip), so closing the window halfway leaves the old settings untouched.
export function Onboarding({ settings, setSettings, onFinish }: {
  settings: Settings;
  setSettings: (update: Settings | ((current: Settings) => Settings)) => void;
  onFinish: (settings: Settings) => Promise<void>;
}) {
  const [step, setStep] = useState(0);
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const [about, setAbout] = useState("");
  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => setSettings((current) => ({ ...current, [key]: value }));
  const name = settings.user_name.trim();

  const attempt = async (work: () => Promise<string>) => {
    setBusy(true);
    setStatus("");
    try {
      setStatus(await work());
    } catch (error) {
      setStatus(String(error));
    } finally {
      setBusy(false);
    }
  };
  const testModel = (cloud: boolean) => attempt(async () => {
    const result = await invoke<{ model: string; text: string }>("test_provider", { settings, cloud });
    return `${result.model} replied: ${result.text}`;
  });
  const install = (command: string, label: string) => attempt(async () => {
    // The download commands write settings.json themselves; save first so nothing typed is lost.
    await invoke("save_settings", { settings });
    const updated = await invoke<Settings>(command);
    setSettings((current) => ({ ...current, canary_model: updated.canary_model, kokoro_model: updated.kokoro_model, kokoro_voices_dir: updated.kokoro_voices_dir }));
    return `${label} installed.`;
  });
  const makeBrain = () => attempt(async () => {
    const path = settings.second_brain.trim() || await invoke<string>("default_brain_path", { name });
    set("second_brain", path);
    const lines = await invoke<string[]>("brain_create", { path });
    return lines.join(" · ");
  });

  const steps: { emotion: Emotion; title: string; body: ReactNode; ready?: boolean }[] = [
    {
      emotion: "happy", title: "Hi, I'm Nova.", ready: Boolean(name),
      body: <>
        <p>I live beside your cursor. I see your screen, point and draw on it, click and type when you let me, and remember what matters.</p>
        <label htmlFor="ob-name">What should I call you?</label>
        <input id="ob-name" className="task-input" autoFocus maxLength={40} placeholder="Your name" value={settings.user_name}
          onChange={(e) => set("user_name", e.target.value)} onKeyDown={(e) => e.key === "Enter" && name && setStep(1)} />
      </>,
    },
    {
      emotion: "happy", title: "Make me yours",
      body: <>
        <label>My look</label>
        <div className="look-grid" role="radiogroup" aria-label="Look">
          {LOOKS.map((look) => <button key={look.id} role="radio" aria-checked={settings.look === look.id} className="look-option"
            onClick={() => set("look", look.id)}>
            <span className="look-avatar" style={{ filter: look.filter }}><NovaAvatar emotion="happy" /></span>{look.name}
          </button>)}
        </div>
        <label>How I talk</label>
        <div className="ob-choice persona-grid" role="radiogroup" aria-label="Personality">
          {PERSONALITIES.map((p) => <button key={p.id} role="radio" aria-checked={settings.personality === p.id} onClick={() => set("personality", p.id)}>
            <strong>{p.name}</strong><span>{p.blurb}</span>
          </button>)}
        </div>
      </>,
    },
    {
      emotion: "working", title: "I'm not just a chatbot",
      body: <>
        <div className="ob-grid">
          <div><Icon icon={Eye} size={18} /><strong>I see your screen</strong><span>Snip it, share a window, or hold Alt over something.</span></div>
          <div><Icon icon={MousePointerClick} size={18} /><strong>I work in your apps</strong><span>One approved click or a line of typing at a time.</span></div>
          <div><Icon icon={Sparkles} size={18} /><strong>I draw to explain</strong><span>Rings, arrows and numbered steps right on your screen.</span></div>
          <div><Icon icon={FileText} size={18} /><strong>I remember</strong><span>Reminders, focus blocks, skills and your own notes.</span></div>
        </div>
        <label className="setting-toggle"><input type="checkbox" checked={settings.lite_mode} onChange={(e) => set("lite_mode", e.target.checked)} />
          <span>Lite mode — a lighter me for small local models</span></label>
      </>,
    },
    {
      emotion: "thinking", title: "Give me a brain",
      body: <>
        <p>I think locally with Ollama by default. Add a cloud model for harder questions and vision; if it fails, I fall back to local.</p>
        <label>Local · Ollama</label>
        <div className="row">
          <input className="task-input" aria-label="Local model" value={settings.local_model} onChange={(e) => set("local_model", e.target.value)} />
          <button className="secondary" disabled={busy} onClick={() => void testModel(false)}><Icon icon={Activity} />Test</button>
        </div>
        <label>Cloud (optional) · any OpenAI-compatible endpoint</label>
        <input className="task-input" aria-label="Cloud endpoint" placeholder="https://api.openai.com/v1" value={settings.cloud_base_url}
          onChange={(e) => set("cloud_base_url", e.target.value)} />
        <div className="row">
          <input className="task-input" aria-label="Cloud model" placeholder="Model, e.g. gpt-4o-mini" value={settings.cloud_model}
            onChange={(e) => set("cloud_model", e.target.value)} />
          <input className="task-input" aria-label="Cloud API key" type="password" placeholder="API key" value={settings.cloud_api_key}
            onChange={(e) => set("cloud_api_key", e.target.value)} />
          <button className="secondary" disabled={busy || !settings.cloud_model.trim()} onClick={() => void testModel(true)}><Icon icon={Activity} />Test</button>
        </div>
      </>,
    },
    {
      emotion: "listening", title: "How should I reply?",
      body: <>
        <div className="ob-choice" role="radiogroup" aria-label="Reply style">
          <button role="radio" aria-checked={!settings.speak_replies} onClick={() => set("speak_replies", false)}><strong>Text</strong><span>I answer in a bubble.</span></button>
          <button role="radio" aria-checked={settings.speak_replies} onClick={() => set("speak_replies", true)}><strong>Voice</strong><span>I read answers aloud as they stream.</span></button>
        </div>
        {settings.speak_replies && <select className="task-input" aria-label="Voice engine" value={settings.voice_engine}
          onChange={(e) => set("voice_engine", e.target.value as Settings["voice_engine"])}>
          <option value="system">Windows voice</option>
          <option value="local" disabled={!settings.kokoro_model}>Kokoro, offline{settings.kokoro_model ? "" : " (download below)"}</option>
          <option value="cloud">Cloud voice (set it up later in Speaking)</option>
        </select>}
        <div className="row">
          <button className="secondary" disabled={busy || Boolean(settings.kokoro_model)} onClick={() => void install("download_kokoro", "Kokoro voice")}>
            <Icon icon={Download} />{settings.kokoro_model ? "Offline voice ready" : "Offline voice · 94 MB"}</button>
          <button className="secondary" disabled={busy || Boolean(settings.canary_model)} onClick={() => void install("download_canary", "Dictation")}>
            <Icon icon={Download} />{settings.canary_model ? "Dictation ready" : "Talk to me · 203 MB"}</button>
        </div>
        <p className="note">Dictation runs on your PC. Hold Ctrl+Alt+V to talk.</p>
        <label className="setting-toggle"><input type="checkbox" checked={settings.keep_listening} onChange={(e) => set("keep_listening", e.target.checked)} />
          <span>Auto-listen — after I answer out loud, I listen for your follow-up</span></label>
        <label className="setting-toggle"><input type="checkbox" checked={settings.wake_word} disabled={!settings.canary_model}
          onChange={(e) => set("wake_word", e.target.checked)} />
          <span>Wake word — say "Hey Nova" to talk{settings.canary_model ? "" : " (needs dictation)"}</span></label>
        <p className="note">Live calls with Gemini: add a key later in Speaking, then press Ctrl+Alt+L.</p>
      </>,
    },
    {
      emotion: "thinking", title: "Your second brain",
      body: <>
        <p>Point me at a notes folder and I ground answers in your own files. I read <code>AGENTS.md</code> first, never write <code>_raw</code>, and keep durable memories there.</p>
        <input className="task-input" aria-label="Notes folder" placeholder={`Blank = a new "${name || "Nova"} OS" folder on your Desktop`}
          value={settings.second_brain} onChange={(e) => set("second_brain", e.target.value)} />
        <div className="row">
          <button className="secondary" disabled={busy} onClick={() => void makeBrain()}>
            {settings.second_brain.trim() ? "Use this folder" : "Create a new one"}</button>
          <span className="note">Optional — you can skip this.</span>
        </div>
      </>,
    },
    {
      emotion: "concerned", title: "Risky things start off",
      body: <>
        <p>By default I only read and look. Editing notes, running commands, clicking, typing and scheduled jobs need your OK.</p>
        <label className="setting-toggle"><input type="checkbox" checked={settings.allow_actions}
          onChange={(e) => setSettings((c) => ({ ...c, allow_actions: e.target.checked, skip_allow: false }))} />
          <span>Allow actions — each risky step still asks <em>Allow / Don't allow</em></span></label>
        <p className="note"><Icon icon={ShieldCheck} /> Fixed rules: <code>_raw</code> is never written, credential files are never read, and your data only goes to the model you picked.</p>
      </>,
    },
    {
      emotion: "happy", title: "Your shortcuts",
      body: <table className="shortcut-table"><tbody>
        {SHORTCUTS.slice(0, 6).map(([keys, what]) => <tr key={keys}><td><kbd>{keys}</kbd></td><td>{what}</td></tr>)}
      </tbody></table>,
    },
    {
      emotion: "listening", title: "Getting to know you",
      body: <>
        <p>Tell me a little about yourself — what you do, what you're working on, how you like answers.</p>
        <textarea className="task-input" rows={4} aria-label="About you" maxLength={2000} value={about}
          placeholder="I'm a student building a desktop app in Rust; keep answers short." onChange={(e) => setAbout(e.target.value)} />
        <div className="row">
          <button className="secondary" disabled={busy || !about.trim() || !settings.second_brain.trim()} onClick={() => void attempt(async () => {
            await invoke("save_settings", { settings });
            await invoke("remember_about", { text: about });
            return "Got it — I'll remember that.";
          })}>Remember this</button>
          {!settings.second_brain.trim() && <span className="note">Needs a Second Brain to keep it.</span>}
        </div>
      </>,
    },
    {
      emotion: "happy", title: `Find me by your cursor${name ? `, ${name}` : ""}`,
      body: <>
        <p>I'm the little star that follows your pointer. Click me for the panel, press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>N</kbd> to type, or hold <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> to talk.</p>
        <p>Try: "remind me in 10 minutes to stretch", "focus for 25 minutes", or snip something and ask what it is.</p>
      </>,
    },
  ];
  const current = steps[step];
  const last = step === steps.length - 1;
  const go = (to: number) => { setStatus(""); setStep(to); };

  return <section className="onboarding" aria-label="Welcome to NovaStars">
    <div className="ob-progress" aria-hidden="true">{steps.map((_, i) => <span key={i} className={i <= step ? "on" : ""} />)}</div>
    <div className="ob-head">
      <span className="ob-avatar"><NovaAvatar emotion={current.emotion} /></span>
      <h1>{current.title}</h1>
    </div>
    <div className="ob-body settings">{current.body}</div>
    {status && <div className="note" role="status">{status}</div>}
    <footer className="ob-foot">
      {step > 0 ? <button className="ghost" onClick={() => go(step - 1)}><Icon icon={ArrowLeft} />Back</button>
        : <button className="ghost" onClick={() => void onFinish({ ...settings, onboarded: true })}>Skip setup</button>}
      <span className="note">{step + 1} / {steps.length}</span>
      {last ? <button className="primary" onClick={() => void onFinish({ ...settings, onboarded: true })}><Icon icon={Check} />Let's go</button>
        : <button className="primary" disabled={current.ready === false} onClick={() => go(step + 1)}>Next<Icon icon={ArrowRight} /></button>}
    </footer>
  </section>;
}
