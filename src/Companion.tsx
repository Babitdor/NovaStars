import { useCallback, useEffect, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { playAudio, playStreamChunk, stopStream, type Speech } from "./audio";
import { recordVoice } from "./voice";
import { MouseControls, type ScreenImage } from "./Screen";
import { Markdown } from "./markdown";
import type { LucideIcon } from "lucide-react";
// Icons are decoration; the label or aria-label beside them carries the accessible name.
import { Icon, Sparkles, CircleHelp, Languages, SpellCheck, AlignLeft, Copy, Check, Replace, Volume2,
  VolumeX, Pin, ChevronDown, ChevronUp, Maximize2, ArrowUp, LoaderCircle, Eye, EyeOff, ScreenShare,
  ScreenShareOff, Crop, Type, Paperclip, Clipboard, Cpu, Cloud, Keyboard, Mic, FileText,
  ShieldCheck, TriangleAlert, AppWindow } from "./icons";

type Action = "ask" | "auto" | "explain" | "translate" | "grammar" | "summarize" | "reason";
type Reply = { text: string; model: string; local: boolean; spoken: boolean };
export type Attachment = { name: string; text: string; image?: ScreenImage };
type Intake = { Ok: Attachment } | { Err: string };
export type Selected = { text: string; x: number; y: number; width: number; height: number };

// Mirrors the request cap in screen.rs, so the panel can say when the session will stop.
const WATCH_LIMIT = 20;

// Glyphs on purpose: four labels at 11px would wrap the row, and a title names each one.
const ACTIONS: [Action, string, LucideIcon][] = [
  ["explain", "Explain", CircleHelp], ["translate", "Translate", Languages],
  ["grammar", "Fix grammar", SpellCheck], ["summarize", "Summarize", AlignLeft],
];

// A chip the user wrote in Setup. It rides the ordinary ask path, so nothing here knows what
// the instruction means — only which text to send.
export type CustomAction = { label: string; prompt: string };

export function useCompanion(onOpen: (compact?: boolean) => void, customActions: CustomAction[] = []) {
  const [prompt, setPrompt] = useState("");
  const [context, setContext] = useState("");
  const [name, setName] = useState("");
  const [image, setImage] = useState<Attachment["image"]>();
  const [showContext, setShowContext] = useState(false);
  const [reply, setReply] = useState<Reply | null>(null);
  const [partial, setPartial] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [working, setWorking] = useState(false);
  const [action, setAction] = useState<Action>("ask");
  const [recording, setRecording] = useState(false);
  const [handsFree, setHandsFree] = useState(false);
  const [sharing, setSharing] = useState(false);
  const [sharedName, setSharedName] = useState("");
  const [screenChanging, setScreenChanging] = useState(false);
  const screenVersion = useRef(0);
  const [selection, setSelection] = useState<Selected | null>(null);
  // The answer bubble: one or two lines, quick actions, gone on its own unless you keep it.
  const [bubble, setBubble] = useState<
    { text: string; source: string; pinned: boolean; wide: boolean; failed: boolean; copied: boolean } | null
  >(null);
  const [bubbleHover, setBubbleHover] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [overflowing, setOverflowing] = useState(false);
  const bubbleText = useRef<HTMLDivElement | null>(null);
  // "Watch" session: Rust owns the loop and the caps, so this only mirrors its events.
  const [watch, setWatch] = useState<{ state: string; requests: number } | null>(null);
  // Read-aloud is opt-in; Rust re-checks the saved flag, so a stale panel cannot make it talk.
  const [speaks, setSpeaks] = useState(false);
  const speaksNow = useRef(false);
  // Rust assigns the id and announces it with the first streamed delta; chunks from any other
  // reply are stale and never reach the sequencer.
  const speechNow = useRef<number | null>(null);
  const [notes, setNotes] = useState<string[]>([]);
  const [notice, setNotice] = useState("");
  // Agent-loop mirrors: Rust owns the loop, the panel only shows what it is doing and answers
  // its permission asks. A stale panel cannot grant anything — the loop waits on Rust's map.
  const [toolLine, setToolLine] = useState("");
  const [permission, setPermission] = useState<{ id: string; summary: string; detail: string } | null>(null);
  // What the next request is grounded in. Rust decides whether there is anything to show, so a
  // stale panel cannot display a window title the request would not send.
  const [grounding, setGrounding] = useState("");
  const [tools, setTools] = useState(false);
  const [pid, setPid] = useState("");
  const [download, setDownload] = useState("");
  const [history, setHistory] = useState<string[]>([]);
  const [clipIndex, setClipIndex] = useState(0);
  const [format, setFormat] = useState("plain");
  const [pattern, setPattern] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const inFlight = useRef(false);
  const voiceContext = useRef("");
  const scrollPosition = useRef(0);
  const submit = useRef<(text: string, context: string) => void>(() => {});
  // A snip started from the global hotkey answers itself; a ref keeps the listener below from
  // being re-subscribed every time the palette changes.
  const autoExplain = useRef<(attachment: Attachment) => void>(() => {});

  const attach = useCallback((payload: Intake) => {
    onOpen();
    if (inFlight.current) {
      setError("Wait for the current answer, then add context again.");
    } else if ("Err" in payload) {
      setError(payload.Err);
    } else {
      setContext(payload.Ok.text);
      setName(payload.Ok.name);
      setImage(payload.Ok.image);
      setShowContext(true);
      setError("");
    }
  }, [onOpen]);

  useEffect(() => {
    let disposed = false;
    const subscriptions: (() => void)[] = [];
    let pendingVoice: ReturnType<typeof recordVoice> | undefined;
    let transcribing = false;
    const subscribe = async <T,>(event: string, handler: (payload: T) => void) => {
      try {
        const unlisten = await listen<T>(event, (e) => handler(e.payload));
        if (disposed) unlisten();
        else subscriptions.push(unlisten);
      } catch (e) {
        if (!disposed) setError(String(e));
      }
    };
    void subscribe("nova-command", () => {
      onOpen(true);
      requestAnimationFrame(() => input.current?.focus());
    });
    void subscribe<Intake>("nova-attachment", attach);
    // Ctrl+Alt+S sends the crop here instead: attach it and answer without a click.
    void subscribe<Intake>("nova-snip", (payload) => {
      if ("Ok" in payload) {
        onOpen();
        autoExplain.current(payload.Ok);
      } else {
        setError(payload.Err);
      }
    });
    void subscribe<Intake>("nova-inspect", attach);
    void subscribe<Selected | null>("nova-selection", setSelection);
    void invoke<boolean>("speech_enabled").then((enabled) => {
      if (disposed) return;
      setSpeaks(enabled);
      speaksNow.current = enabled;
    }, () => {});
    void invoke<string>("live_state").then((state) => {
      if (!disposed) setGrounding(state);
    }, () => {});
    void subscribe<{ state: string; requests: number }>("nova-watch", setWatch);
    // Esc arrives from the desktop thread: the window is never focusable, so it cannot see the key.
    void subscribe("nova-dismiss", () => {
      setBubble(null);
      setSelection(null);
    });
    void subscribe<string>("nova-watch-note", (note) => setNotes((all) => [...all, note]));
    void subscribe<{ name: string; summary: string }>("nova-tool", (event) => setToolLine(event.summary));
    void subscribe<{ id: number; text: string }>("nova-reply", (event) => {
      speechNow.current = event.id;
    });
    void subscribe<{ id: number; seq: number; mime: string; base64: string }>("nova-speech-chunk", (event) => {
      if (speechNow.current === event.id) playStreamChunk(event);
    });
    void subscribe<{ id: string; summary: string; detail: string }>("nova-ask", setPermission);
    void subscribe<string>("nova-process", setNotice);
    void subscribe<string>("nova-desktop-error", (message) => {
      setNotice(message);
    });
    void subscribe<Intake>("nova-voice-context", (payload) => {
      if ("Ok" in payload) voiceContext.current = payload.Ok.text;
    });
    let handsFreeTake = false;
    let voiceStartedAt = 0;
    const finishVoice = () => {
      const voice = pendingVoice;
      if (!voice || transcribing) return;
      pendingVoice = undefined;
      handsFreeTake = false;
      transcribing = true;
      setRecording(false);
      setHandsFree(false);
      const screen = voiceContext.current;
      onOpen();
      void voice.then(async (session) => {
        const wav = await session.stop();
        if (disposed) return;
        const text = await invoke<string>("transcribe_voice", { wav });
        if (!disposed) submit.current(text, screen);
      }).catch((error) => { if (!disposed) setError(String(error)); })
        .finally(() => {
          transcribing = false;
          if (!disposed) setRecording(false);
        });
    };
    void subscribe<boolean>("nova-voice", (down) => {
      if (down) {
        // Opening the microphone always interrupts Nova, even when a reply is still in flight.
        speechNow.current = null;
        stopStream();
        void invoke("stop_speaking").catch(() => {});
      }
      if (down && pendingVoice && handsFreeTake) {
        finishVoice();
      } else if (down && !pendingVoice && !transcribing && !inFlight.current) {
        voiceContext.current = "";
        handsFreeTake = false;
        voiceStartedAt = performance.now();
        setHandsFree(false);
        setRecording(true);
        const recording = recordVoice({
          onSilence: () => { if (handsFreeTake) finishVoice(); },
        });
        pendingVoice = recording;
        void recording.catch((error) => {
          if (disposed || pendingVoice !== recording) return;
          pendingVoice = undefined;
          handsFreeTake = false;
          setRecording(false);
          setHandsFree(false);
          setError(String(error));
          onOpen();
        });
      } else if (!down && pendingVoice && !handsFreeTake) {
        if (performance.now() - voiceStartedAt < 300) {
          handsFreeTake = true;
          setHandsFree(true);
        } else {
          finishVoice();
        }
      }
    });
    return () => {
      disposed = true;
      if (pendingVoice) void pendingVoice.then((session) => session.discard(), () => {});
      subscriptions.forEach((unlisten) => unlisten());
    };
  }, [attach, onOpen]);

  // `open` is false for the arc: an answer picked there stays in the bubble instead of expanding
  // the panel over the text you were reading.
  const ask = useCallback(async (selected: Action = action, question = prompt, supplied = context, picture = image ?? null, open = true) => {
    if (inFlight.current || (!question.trim() && !supplied.trim() && !picture)) return;
    if (open) onOpen();
    inFlight.current = true;
    setBusy(true);
    setWorking(selected !== "ask" && selected !== "auto" && selected !== "reason");
    setError("");
    setReply(null);
    setPartial("");
    setToolLine("");
    setPermission(null);
    speechNow.current = null;
    stopStream();
    // Refresh what this answer will be grounded in, so the line matches the request in flight.
    void invoke<string>("live_state").then(setGrounding, () => {});
    const chunks = new Channel<string>();
    chunks.onmessage = (text) => setPartial((previous) => previous + text);
    try {
      if (sharing && ["ask", "reason", "auto"].includes(selected)) {
        const version = screenVersion.current;
        const frame = await invoke<Attachment>("capture_screen");
        if (screenVersion.current !== version) return;
        if (!frame.image) throw new Error("The shared display returned no image.");
        picture = frame.image;
      }
      const answer = await invoke<Reply>("ask_companion", { action: selected, prompt: question, context: supplied, image: picture, chunks });
      setReply(answer);
      setBubble((current) => current && { ...current, text: answer.text, wide: /\`\`\`|\n\s*\|/.test(answer.text) });
      // Fire and forget: a missing voice or device costs the audio, never the answer. A cloud
      // voice comes back as audio for the element here; the system voice has already spoken.
      if (speaksNow.current && !answer.spoken) {
        void invoke<Speech | null>("speak_reply", { text: answer.text }).then(playAudio).catch(() => {});
      }
    } catch (e) {
      speechNow.current = null;
      stopStream();
      void invoke("stop_speaking").catch(() => {});
      setError(String(e));
      setBubble((current) => current && { ...current, text: String(e), failed: true });
    } finally {
      inFlight.current = false;
      setBusy(false);
      setWorking(false);
      chunks.onmessage = () => {};
    }
  }, [action, prompt, context, image, onOpen, sharing]);

  // Stays while you hover it or pin it; otherwise it leaves on its own.
  useEffect(() => {
    if (!bubble || bubble.pinned || bubbleHover || busy) return;
    const timer = window.setTimeout(() => setBubble(null), 6000);
    return () => window.clearTimeout(timer);
  }, [bubble, bubbleHover, busy]);

  // "More" only when the two-line clamp actually hides something.
  useEffect(() => {
    const element = bubbleText.current;
    if (!element || expanded) return;
    setOverflowing(element.scrollHeight > element.clientHeight + 1);
  }, [bubble, expanded]);

  // The loop resolves every ask (allow, deny, or its own timeout) before the answer lands, so a
  // bubble that outlives the request is stale by definition.
  useEffect(() => {
    if (!busy) setPermission(null);
  }, [busy]);

  useEffect(() => {
    submit.current = (text, screen) => {
      setPrompt(text);
      if (screen) {
        setContext(screen);
        setName("Screen text");
        setImage(undefined);
        setShowContext(true);
      }
      void ask("ask", text, screen || context, screen ? null : image ?? null);
    };
    autoExplain.current = (attachment) => {
      setContext(attachment.text);
      setName(attachment.name);
      setImage(attachment.image);
      setShowContext(true);
      void ask("explain", "", attachment.text, attachment.image ?? null);
    };
  }, [ask, context, image]);

  const palette = <form className="command-pill" onSubmit={(e) => { e.preventDefault(); void ask(); }}>
        <Icon icon={Sparkles} size={14} className="pill-icon" />
        <input ref={input} autoFocus aria-label="Question or instruction" maxLength={8192}
          placeholder="Ask anything, right here…" value={prompt}
          onChange={(e) => setPrompt(e.target.value)} disabled={busy} />
        <button className="send" type="submit" disabled={busy || (!prompt.trim() && !context.trim() && !image)}
          aria-label="Send question" title="Send">
          <Icon icon={busy ? LoaderCircle : ArrowUp} size={15} className={busy ? "spin" : undefined} />
        </button>
      </form>;

  const content = (
    <section className="companion" aria-label="Ask NovaStars" aria-busy={busy}>
      {palette}
      {/* One line, dim: what this request is grounded in. Rust sends "" when you turn it off. */}
      {grounding && <div className="grounding" title={grounding}>
        <Icon icon={AppWindow} size={11} /><span>Grounded in {grounding}</span>
      </div>}
      {recording && <div className="recording-status" role="status">
        <span className="recording-dot" aria-hidden="true" />
        {handsFree ? "Listening hands-free — pause or tap to send" : "Recording — release to send"}
      </div>}
      <div className="screen-controls" role="toolbar" aria-label="Screen tools">
        {!sharing && <button className="ghost" disabled={screenChanging || busy} onClick={() => {
          setScreenChanging(true);
          void invoke<string | null>("share_window").then((name) => {
            if (name !== null) {
              screenVersion.current++;
              setSharedName(name || "Selected source");
              setSharing(true);
            }
          }, (error) => setError(String(error))).finally(() => setScreenChanging(false));
        }}><Icon icon={Maximize2} />Share a window</button>}
        <button className="ghost" disabled={busy} onClick={() => {
          void invoke("begin_snip", { textOnly: false }).catch((error) => setError(String(error)));
        }}><Icon icon={Crop} />Snip image</button>
        <button className="ghost" disabled={busy} onClick={() => {
          void invoke("begin_snip", { textOnly: true }).catch((error) => setError(String(error)));
        }}><Icon icon={Type} />Snip text</button>
        {/* No model and no upload: this reads the display under the pointer and copies it. */}
        <button className="ghost copy-screen-text" disabled={busy} onClick={() => {
          void invoke<string>("copy_screen_text")
            .then((count) => setNotice(`Copied ${count} characters`), (error) => setError(String(error)));
        }}><Icon icon={Clipboard} />Copy text</button>
        <button className="ghost watch-toggle" aria-pressed={watch?.state === "watching"} disabled={busy} onClick={() => {
          void invoke("watch_screen", { enabled: watch?.state !== "watching" })
            .catch((error) => setError(String(error)));
        }}><Icon icon={watch?.state === "watching" ? EyeOff : Eye} />
          {watch?.state === "watching" ? "Stop watching" : "Watch"}</button>
        <button className="ghost share-toggle" aria-pressed={sharing} disabled={screenChanging} onClick={() => {
          const enabled = !sharing;
          screenVersion.current++;
          setScreenChanging(true);
          void invoke("share_screen", { enabled }).then(() => {
            setSharing(enabled);
            setSharedName("");
          }, (error) => setError(String(error)))
            .finally(() => setScreenChanging(false));
        }}><Icon icon={sharing ? ScreenShareOff : ScreenShare} />
          {sharing ? "Stop sharing" : "Share this display"}</button>
      </div>
      {sharing && <div className="sharing-status" role="status">
        {sharedName ? `Sharing ${sharedName}` : "Display sharing on"}
        {action === "reason" ? " · Your next question sends a screenshot to the cloud."
          : " · Nova takes a fresh local screenshot for each question."}
      </div>}
      <div className="companion-controls">
        <select aria-label="Model routing" value={action} disabled={busy}
          onChange={(e) => setAction(e.target.value as Action)}>
          <option value="ask">Local · quick answer</option>
          <option value="auto">Auto · may use cloud</option>
          <option value="reason">Cloud · reasoning / code</option>
        </select>
        <button className="ghost speak-toggle" aria-pressed={speaks} disabled={busy} onClick={() => {
          const enabled = !speaks;
          setSpeaks(enabled);
          speaksNow.current = enabled;
          void invoke("set_speech", { enabled }).catch((error) => setError(String(error)));
        }}><Icon icon={speaks ? Volume2 : VolumeX} />Read replies aloud</button>
        <button className="ghost" onClick={() => setShowContext(!showContext)} aria-expanded={showContext}>
          <Icon icon={Paperclip} />{context || image ? "Context •" : "Context"}
        </button>
      </div>
      {showContext && <div className="context-editor">
        <div className="context-heading">
          <label htmlFor="nova-context">{name || "Text or link context"}</label>
          {(context || image) && <button className="ghost" disabled={busy} onClick={() => { setContext(""); setName(""); setImage(undefined); }}>Clear</button>}
        </div>
        {image && <img className="context-image" src={`data:${image.mime};base64,${image.data}`} alt="Attached image" />}
        <textarea id="nova-context" value={context} maxLength={65536} disabled={busy}
          onChange={(e) => { setContext(e.target.value); setName(""); }}
          placeholder="Paste text or drop a text file, image, or link." />
      </div>}
      {(!!context.trim() || !!image) && <div className="quick-actions" role="group" aria-label="Quick actions">
        {/* Glyphs with an aria-label each: four words would wrap this row at 360px. */}
        {ACTIONS.map(([value, label, glyph]) => <button key={value} className="quick" disabled={busy}
          onClick={() => void ask(value)} aria-label={label} title={label}>
          <Icon icon={glyph} size={14} /></button>)}
        {/* The user's own chips sit in the same row: they act on the context, so they hide with it. */}
        {customActions.map((action) => <button key={action.label + action.prompt} className="quick custom" disabled={busy}
          onClick={() => void ask("ask", action.prompt)} aria-label={action.label} title={action.label}>
          {action.label}</button>)}
      </div>}
      <div className="companion-output" aria-live="polite" aria-atomic="true">
        {recording ? <p className="thinking-label">Listening…</p>
          : busy ? <>
            {toolLine && <p className="tool-line" role="status"><Icon icon={FileText} />{toolLine}</p>}
            {partial ? <Markdown className="reply-text" text={partial} /> : !toolLine && <p className="thinking-label">Nova is thinking…</p>}
          </>
          : reply ? <><Markdown className="reply-text" text={reply.text} />
            <div className="reply-source"><Icon icon={reply.local ? Cpu : Cloud} />{reply.local ? "Local" : "Cloud"} · {reply.model}</div></>
          : <p className="companion-hint">
            <span><Icon icon={Sparkles} />A little help, wherever you work.</span>
            <span><Icon icon={Keyboard} /><kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> to summon Nova</span>
            <span><Icon icon={Mic} />Hold <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> to talk</span>
            <span><Icon icon={FileText} />Drop a text file onto Nova to add context</span>
          </p>}
      </div>
      {permission && <div className="ask-bubble" role="alertdialog" aria-label="Nova asks for permission">
        <Icon icon={ShieldCheck} />
        <div className="ask-text">
          <strong>{permission.summary}</strong>
          {permission.detail && permission.detail !== permission.summary && <span>{permission.detail}</span>}
        </div>
        <div className="ask-actions">
          <button className="secondary" onClick={() => {
            void invoke("resolve_ask", { id: permission.id, allow: true }).catch(() => {});
            setPermission(null);
          }}>Allow</button>
          <button className="ghost" onClick={() => {
            void invoke("resolve_ask", { id: permission.id, allow: false }).catch(() => {});
            setPermission(null);
          }}>Don't allow</button>
        </div>
      </div>}
      {(watch || notes.length > 0) && <div className="watch-feed" aria-live="polite">
        {watch && <div className="watch-status">
          {watch.state === "watching" ? "Watching" : "Watch stopped"} · {watch.requests}/{WATCH_LIMIT} · local model only
        </div>}
        {notes.map((note, index) => <div key={index} className="watch-note"><Markdown text={note} /></div>)}
      </div>}
      {error && <div className="error" role="alert"><Icon icon={TriangleAlert} /><span>{error}</span></div>}
      {notice && <div className="nova-notice" role="status">
        <Icon icon={Clipboard} /><span>{notice}</span>
        <button className="ghost" onClick={() => setNotice("")}>Dismiss</button>
      </div>}
      <button className="ghost tools-toggle" aria-expanded={tools} onClick={() => setTools(!tools)}>
        <Icon icon={Clipboard} />Clipboard &amp; watches
      </button>
      {tools && <div className="desktop-tools">
        <form onSubmit={(e) => {
          e.preventDefault();
          void invoke("watch_process", { pid: Number(pid) }).then(() => {
            setNotice(`Watching process ${pid}.`);
            setPid("");
          }, (error) => setError(String(error)));
        }}>
          <input className="task-input" aria-label="Process ID" placeholder="Process ID (PID)" inputMode="numeric"
            pattern="[0-9]+" required value={pid} onChange={(e) => setPid(e.target.value)} />
          <button className="secondary">Watch</button>
        </form>
        <form onSubmit={(e) => {
          e.preventDefault();
          void invoke("watch_download", { temporary: download }).then(() => {
            setNotice("Watching download.");
            setDownload("");
          }, (error) => setError(String(error)));
        }}>
          <input className="task-input" aria-label="Partial download path" placeholder=".crdownload or .part path"
            required value={download} onChange={(e) => setDownload(e.target.value)} />
          <button className="secondary">Watch</button>
        </form>
        <div className="note">Alt + scroll over Nova to browse recent copied text.</div>
        {history.length > 0 && <>
          <select aria-label="Clipboard item" value={clipIndex} onChange={(e) => { const index = Number(e.target.value); scrollPosition.current = index; setClipIndex(index); }}>
            {history.map((text, index) => <option key={text} value={index}>{index + 1}. {text.slice(0, 55)}</option>)}
          </select>
          <div className="clipboard-preview">{history[clipIndex]}</div>
          <form onSubmit={(e) => {
            e.preventDefault();
            void invoke("clipboard_copy", { text: history[clipIndex], format, pattern })
              .then(() => setNotice("Copied. Paste it into your app."), (error) => setError(String(error)));
          }}>
            <select aria-label="Clipboard transform" value={format} onChange={(e) => setFormat(e.target.value)}>
              <option value="plain">Plain text</option><option value="json">Format JSON</option><option value="regex">Extract regex matches</option>
            </select>
            {format === "regex" && <input className="task-input" aria-label="Regex pattern"
              placeholder="Pattern" maxLength={512} required value={pattern} onChange={(e) => setPattern(e.target.value)} />}
            <button className="secondary">Copy</button>
          </form>
        </>}
      </div>}
      <div className="privacy-note">
        <Icon icon={ShieldCheck} />
        <span>{action === "reason"
          ? "Cloud mode sends your question and attached context to your configured provider."
          : action === "auto" ? "Auto can send complex text requests to the cloud. Image requests stay local."
          : "Questions and quick actions use local Ollama. No automatic cloud fallback."}</span>
      </div>
      <MouseControls disabled={busy || recording} />
    </section>
  );
  const bubbleView = bubble && (
    <div
      className={`answer-bubble${bubble.wide ? " wide" : ""}${bubble.pinned ? " pinned" : ""}${bubble.failed ? " failed" : ""}`}
      role="group"
      aria-label="Nova's answer"
      onPointerEnter={() => setBubbleHover(true)}
      onPointerLeave={() => setBubbleHover(false)}
    >
      {bubble.text
        ? <div ref={bubbleText} className={`answer-text${expanded ? " expanded" : ""}`}>{bubble.text}</div>
        : <div className="thinking-dots" role="status" aria-label="Nova is thinking">
          <span /><span /><span />
        </div>}
      {!!bubble.text && <div className="answer-actions">
        <button className="ghost" onClick={() => {
          // The bubble has to say it worked: the panel's notice is not on screen here.
          void invoke("clipboard_copy", { text: bubble.text, format: "plain", pattern: "" }).then(() => {
            setBubble((current) => current && { ...current, copied: true });
            window.setTimeout(() => setBubble((current) => current && { ...current, copied: false }), 1500);
          }, (error) => setError(String(error)));
        }} aria-label={bubble.copied ? "Copied" : "Copy"} title={bubble.copied ? "Copied" : "Copy"}>
          <Icon icon={bubble.copied ? Check : Copy} size={12} />
        </button>
        <button className="ghost" onClick={() => {
          void invoke("replace_selection", { expected: bubble.source, text: bubble.text })
            .then(() => setBubble(null), (error) => setError(String(error)));
        }} aria-label="Replace" title="Type this over the selection"><Icon icon={Replace} size={12} /></button>
        <button className="ghost" onClick={() => {
          void invoke<Speech | null>("speak_text", { text: bubble.text })
            .then(playAudio, (error) => setError(String(error)));
        }} aria-label="Speak" title="Read it aloud"><Icon icon={Volume2} size={12} /></button>
        <button className="ghost" aria-pressed={bubble.pinned} aria-label="Pin" title={bubble.pinned ? "Let it close" : "Keep it open"}
          onClick={() => setBubble((current) => current && { ...current, pinned: !current.pinned })}>
          <Icon icon={Pin} size={12} />
        </button>
        {(overflowing || expanded) && <button className="ghost" aria-expanded={expanded} aria-label="More"
          title={expanded ? "Show less" : "Show more"} onClick={() => setExpanded(!expanded)}>
          <Icon icon={expanded ? ChevronUp : ChevronDown} size={12} />
        </button>}
        {bubble.text.length > 600 && <button className="ghost" aria-label="Panel" title="Open the panel"
          onClick={() => {
            setBubble(null);
            onOpen();
          }}><Icon icon={Maximize2} size={12} /></button>}
      </div>}
    </div>
  );
  const cycleClipboard = async (direction: number) => {
    onOpen();
    setTools(true);
    try {
      const items = await invoke<string[]>("clipboard_history");
      setHistory(items);
      if (!items.length) { setNotice("Copy some text to start your clipboard history."); return; }
      const index = history.length ? (scrollPosition.current + direction + items.length) % items.length : 0;
      scrollPosition.current = index;
      setClipIndex(index);
    } catch (error) {
      setError(String(error));
    }
  };
  // Fixed on purpose: these three work on any selection, and Search never reaches a model.
  const selectionActions: [Action | "search", string][] = [
    ["translate", "Translate"], ["search", "Search"], ["explain", "Explain"],
  ];
  const runSelection = (action: Action | "search") => {
    if (!selection || inFlight.current) return;
    if (action === "search") {
      void invoke("search_text", { text: selection.text }).catch((error) => setError(String(error)));
      setSelection(null);
      return;
    }
    const text = selection.text;
    setContext(text);
    setName("Selected text");
    setImage(undefined);
    setShowContext(true);
    setBubble({ text: "", source: text, pinned: false, wide: false, failed: false, copied: false });
    setExpanded(false);
    setSelection(null);
    void ask(action, "", text, null, false);
  };
  return { content, palette, bubble, bubbleView, busy, working, recording, sharing, error, ready: reply !== null,
    notice, attach, watch, selection, selectionActions, runSelection,
    dismissSelection: () => setSelection(null), cycleClipboard };
}
