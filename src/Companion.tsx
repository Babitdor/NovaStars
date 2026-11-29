import { useCallback, useEffect, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { recordVoice } from "./voice";
import { MouseControls, type ScreenImage } from "./Screen";
import { Markdown } from "./markdown";

type Action = "ask" | "auto" | "explain" | "translate" | "grammar" | "summarize" | "reason";
type Reply = { text: string; model: string; local: boolean };
export type Attachment = { name: string; text: string; image?: ScreenImage };
type Intake = { Ok: Attachment } | { Err: string };

const ACTIONS: [Action, string][] = [
  ["explain", "Explain"], ["translate", "Translate"],
  ["grammar", "Fix grammar"], ["summarize", "Summarize"],
];

export function useCompanion(onOpen: (compact?: boolean) => void) {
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
  const [sharing, setSharing] = useState(false);
  const [sharedName, setSharedName] = useState("");
  const [screenChanging, setScreenChanging] = useState(false);
  const screenVersion = useRef(0);
  const [selection, setSelection] = useState<string | null>(null);
  const [notice, setNotice] = useState("");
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
    void subscribe<Intake>("nova-inspect", attach);
    void subscribe<string | null>("nova-selection", setSelection);
    void subscribe<string>("nova-process", setNotice);
    void subscribe<string>("nova-desktop-error", (message) => {
      setNotice(message);
    });
    void subscribe<Intake>("nova-voice-context", (payload) => {
      if ("Ok" in payload) voiceContext.current = payload.Ok.text;
    });
    void subscribe<boolean>("nova-voice", (down) => {
      if (down && !pendingVoice && !transcribing && !inFlight.current) {
        voiceContext.current = "";
        setRecording(true);
        pendingVoice = recordVoice();
        void pendingVoice.catch((error) => {
          if (disposed) return;
          pendingVoice = undefined;
          setRecording(false);
          setError(String(error));
          onOpen();
        });
      } else if (!down && pendingVoice) {
        const voice = pendingVoice;
        pendingVoice = undefined;
        transcribing = true;
        setRecording(false);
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
      }
    });
    return () => {
      disposed = true;
      if (pendingVoice) void pendingVoice.then((session) => session.discard(), () => {});
      subscriptions.forEach((unlisten) => unlisten());
    };
  }, [attach, onOpen]);

  const ask = useCallback(async (selected: Action = action, question = prompt, supplied = context, picture = image ?? null) => {
    if (inFlight.current || (!question.trim() && !supplied.trim() && !picture)) return;
    onOpen();
    inFlight.current = true;
    setBusy(true);
    setWorking(selected !== "ask" && selected !== "auto" && selected !== "reason");
    setError("");
    setReply(null);
    setPartial("");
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
      setReply(await invoke<Reply>("ask_companion", { action: selected, prompt: question, context: supplied, image: picture, chunks }));
    } catch (e) {
      setError(String(e));
    } finally {
      inFlight.current = false;
      setBusy(false);
      setWorking(false);
      chunks.onmessage = () => {};
    }
  }, [action, prompt, context, image, onOpen, sharing]);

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
  }, [ask, context, image]);

  const palette = <form className="command-pill" onSubmit={(e) => { e.preventDefault(); void ask(); }}>
        <span aria-hidden="true">✦</span>
        <input ref={input} autoFocus aria-label="Question or instruction" maxLength={8192}
          placeholder="Ask anything, right here…" value={prompt}
          onChange={(e) => setPrompt(e.target.value)} disabled={busy} />
        <button className="send" type="submit" disabled={busy || (!prompt.trim() && !context.trim() && !image)}
          aria-label="Send question">{busy ? "…" : "↑"}</button>
      </form>;

  const content = (
    <section className="companion" aria-label="Ask NovaStars" aria-busy={busy}>
      {palette}
      {recording && <div className="recording-status" role="status">
        <span className="recording-dot" aria-hidden="true" />Recording — release to send
      </div>}
      <div className="screen-controls" aria-label="Screen tools">
        {!sharing && <button className="ghost" disabled={screenChanging || busy} onClick={() => {
          setScreenChanging(true);
          void invoke<string | null>("share_window").then((name) => {
            if (name !== null) {
              screenVersion.current++;
              setSharedName(name || "Selected source");
              setSharing(true);
            }
          }, (error) => setError(String(error))).finally(() => setScreenChanging(false));
        }}>Share a window</button>}
        <button className="ghost" disabled={busy} onClick={() => {
          void invoke("begin_snip", { textOnly: false }).catch((error) => setError(String(error)));
        }}>Snip image</button>
        <button className="ghost" disabled={busy} onClick={() => {
          void invoke("begin_snip", { textOnly: true }).catch((error) => setError(String(error)));
        }}>Snip text</button>
        <button className="ghost share-toggle" aria-pressed={sharing} disabled={screenChanging} onClick={() => {
          const enabled = !sharing;
          screenVersion.current++;
          setScreenChanging(true);
          void invoke("share_screen", { enabled }).then(() => {
            setSharing(enabled);
            setSharedName("");
          }, (error) => setError(String(error)))
            .finally(() => setScreenChanging(false));
        }}>{sharing ? "Stop sharing" : "Share this display"}</button>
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
        <button className="ghost" onClick={() => setShowContext(!showContext)} aria-expanded={showContext}>
          {context || image ? "Context •" : "+ Context"}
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
      {(!!context.trim() || !!image) && <div className="quick-actions" aria-label="Quick actions">
        {ACTIONS.map(([value, label]) => <button key={value} className="secondary" disabled={busy}
          onClick={() => void ask(value)}>{label}</button>)}
      </div>}
      <div className="companion-output" aria-live="polite" aria-atomic="true">
        {recording ? <p className="thinking-label">Listening…</p>
          : busy ? partial ? <Markdown className="reply-text" text={partial} /> : <p className="thinking-label">Nova is thinking…</p>
          : reply ? <><Markdown className="reply-text" text={reply.text} />
            <div className="reply-source">{reply.local ? "Local" : "Cloud"} · {reply.model}</div></>
          : <p className="companion-hint">A little help, wherever you work.<br />
            <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Space</kbd> to summon Nova.<br />
            Hold <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> to talk.<br />
            Drop a text file onto Nova to add context.</p>}
      </div>
      {error && <div className="error" role="alert">{error}</div>}
      {notice && <div className="nova-notice" role="status">{notice} <button className="ghost" onClick={() => setNotice("")}>Dismiss</button></div>}
      <button className="ghost tools-toggle" aria-expanded={tools} onClick={() => setTools(!tools)}>Clipboard &amp; watches</button>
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
      <div className="privacy-note">{action === "reason"
        ? "Cloud mode sends your question and attached context to your configured provider."
        : action === "auto" ? "Auto can send complex text requests to the cloud. Image requests stay local."
        : "Questions and quick actions use local Ollama. No automatic cloud fallback."}</div>
      <MouseControls disabled={busy || recording} />
    </section>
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
  const selectionActions = ACTIONS.filter(([action]) => {
    const text = selection ?? "";
    const code = /[{};]|=>|\b(fn|def|const|import)\b/.test(text);
    if (action === "explain") return code || text.length < 160;
    if (action === "summarize") return text.length >= 160;
    if (action === "grammar") return !code && /\p{L}+\s+\p{L}+/u.test(text);
    return !code && /\p{L}/u.test(text);
  });
  const runSelection = (action: Action) => {
    if (!selection || inFlight.current) return;
    setContext(selection);
    setName("Selected text");
    setImage(undefined);
    setShowContext(true);
    setSelection(null);
    void ask(action, "", selection, null);
  };
  return { content, palette, busy, working, recording, sharing, error, ready: reply !== null, notice,
    attach, selection, selectionActions, runSelection, dismissSelection: () => setSelection(null), cycleClipboard };
}
