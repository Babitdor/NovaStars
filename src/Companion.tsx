import { useCallback, useEffect, useRef, useState } from "react";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { playAudio, playStreamChunk, stopStream, isPlaying, type Speech } from "./audio";
import { recordVoice, listenSegments } from "./voice";
import { startLive, type LiveState } from "./live";
import type { Settings } from "./Settings";
import { MouseControls, type ScreenImage } from "./Screen";
import { Markdown } from "./markdown";
import type { LucideIcon } from "lucide-react";
// Icons are decoration; the label or aria-label beside them carries the accessible name.
import { Icon, Sparkles, CircleHelp, Languages, SpellCheck, AlignLeft, Copy, Check, Replace, Volume2,
  VolumeX, Pin, ChevronDown, ChevronUp, Maximize2, ArrowUp, LoaderCircle, Eye, EyeOff, ScreenShare,
  ScreenShareOff, Crop, Type, Paperclip, Clipboard, Cpu, Cloud, Keyboard, Mic, FileText,
  ShieldCheck, TriangleAlert, AppWindow, Crosshair, Bell, X, Phone, PhoneOff, ExternalLink, MessageSquare } from "./icons";

type Action = "ask" | "auto" | "explain" | "translate" | "grammar" | "summarize" | "reason" | "search";
// Translate offers these when the text is already in the user's language, or to switch.
const LANGUAGES = ["English", "Spanish", "French", "German", "Portuguese", "Italian", "Hindi", "Chinese", "Japanese", "Korean", "Arabic", "Russian"];
type Reply = { text: string; model: string; local: boolean; spoken: boolean; fallback?: string | null };
type ConversationStatus = { count: number; last_at: number | null; enabled: boolean };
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

export function useCompanion(onOpen: (compact?: boolean) => void, customActions: CustomAction[] = [], settings?: Settings,
  onRoute: (route: Action) => void = () => {}) {
  const [prompt, setPrompt] = useState("");
  const [context, setContext] = useState("");
  const [name, setName] = useState("");
  const [image, setImage] = useState<Attachment["image"]>();
  const [showContext, setShowContext] = useState(false);
  const [reply, setReply] = useState<Reply | null>(null);
  const [replyId, setReplyId] = useState(0);
  const [partial, setPartial] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [working, setWorking] = useState(false);
  // The saved routing choice. The command pill, voice, the wake word and jobs all use it, so a
  // request never silently goes to a different model than the one picked in the panel.
  const [action, setAction] = useState<Action>((settings?.route as Action) || "auto");
  useEffect(() => {
    if (settings?.route) setAction(settings.route as Action);
  }, [settings?.route]);
  const routeNow = useRef<Action>(action);
  routeNow.current = action;
  const [recording, setRecording] = useState(false);
  const [handsFree, setHandsFree] = useState(false);
  const [sharing, setSharing] = useState(false);
  const [sharedName, setSharedName] = useState("");
  const [screenChanging, setScreenChanging] = useState(false);
  const screenVersion = useRef(0);
  const [selection, setSelection] = useState<Selected | null>(null);
  // The answer bubble: one or two lines, quick actions, gone on its own unless you keep it.
  const [bubble, setBubble] = useState<
    { text: string; source: string; pinned: boolean; wide: boolean; failed: boolean; copied: boolean; reminder?: string;
      // What a selection action produced: Search's distilled query, Translate's target language,
      // and whether the text was already in it (then the bubble offers other languages).
      kind?: "explain" | "translate" | "search"; query?: string; target?: string; already?: boolean;
      // The app the selection came from, for the bubble's header.
      app?: string;
      // A check-in (body doubling) or other prompt: a header and its own buttons.
      title?: string; choices?: { label: string; run: () => void }[] } | null
  >(null);
  const selectionKey = useRef<(index: number) => void>(() => {});
  // A Search that couldn't run through a model still opens the browser with the selection.
  const searchFallback = useRef<string | null>(null);
  // A reminder or a focus nudge arrives from the scheduler; the ref keeps the listener stable.
  const onReminder = useRef<(reminder: { id: string; text: string; job: boolean }) => void>(() => {});
  // Settings the listeners read at the moment they fire, without re-subscribing.
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  // A spoken question's answer may reopen the mic (keep listening); the wake word does too.
  const fromVoice = useRef(false);
  const followUp = useRef<() => void>(() => {});
  const [live, setLive] = useState<LiveState>("closed");
  const [liveCaption, setLiveCaption] = useState("");
  const liveCall = useRef<{ stop: () => void } | null>(null);
  const [wakeOn, setWakeOn] = useState(false);
  const busyRef = useRef(false);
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
  // Conversation memory: Rust owns the bounded store; the panel only reports the count and can
  // forget it. `enabled` is read from settings so a stale panel cannot imply memory is on.
  const [memory, setMemory] = useState<ConversationStatus | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const inFlight = useRef(false);
  const voiceContext = useRef<Attachment | null>(null);
  const scrollPosition = useRef(0);
  const submit = useRef<(text: string, attachment?: Attachment | null) => void>(() => {});
  // A snip started from the global hotkey answers itself; a ref keeps the listener below from
  // being re-subscribed every time the palette changes.
  const autoExplain = useRef<(attachment: Attachment) => void>(() => {});
  // The first Alt-hover in a hold asks the agent to describe the crop; later points only attach.
  const autoDescribe = useRef<(attachment: Attachment) => void>(() => {});
  // The mic button in the panel uses the same start/finish path as the global voice chord.
  const manualVoice = useRef<() => void>(() => {});

  const refreshMemory = useCallback(() => {
    void invoke<ConversationStatus>("conversation_status").then(setMemory, () => {});
  }, []);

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
    void subscribe<Intake>("nova-inspect-auto", (payload) => {
      if ("Ok" in payload) {
        autoDescribe.current(payload.Ok);
      } else {
        setError(payload.Err);
        setBubble({ text: payload.Err, source: "", pinned: false, wide: false, failed: true, copied: false });
      }
    });
    // Ctrl+Alt+A: the desktop thread inspected the pointer; open with the marked crop attached,
    // and put the caret in the question box.
    void subscribe<Intake>("nova-ask-pointer", (payload) => {
      if ("Ok" in payload) {
        attach(payload);
        requestAnimationFrame(() => input.current?.focus());
      } else {
        onOpen();
        setError(payload.Err);
      }
    });
    void subscribe<Selected | null>("nova-selection", setSelection);
    void invoke<boolean>("speech_enabled").then((enabled) => {
      if (disposed) return;
      setSpeaks(enabled);
      speaksNow.current = enabled;
    }, () => {});
    void invoke<string>("live_state").then((state) => {
      if (!disposed) setGrounding(state);
    }, () => {});
    void invoke<ConversationStatus>("conversation_status").then((status) => {
      if (!disposed) setMemory(status);
    }, () => {});
    void subscribe<{ state: string; requests: number }>("nova-watch", setWatch);
    // Esc arrives from the desktop thread: the window is never focusable, so it cannot see the key.
    void subscribe("nova-dismiss", () => {
      liveCall.current?.stop();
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
    // A permission question has to be seen: it opens the panel, where Allow / Don't allow live.
    void subscribe<{ id: string; summary: string; detail: string }>("nova-ask", (ask) => {
      onOpen();
      setPermission(ask);
    });
    void subscribe<string>("nova-process", setNotice);
    void subscribe<string>("nova-desktop-error", (message) => {
      setNotice(message);
    });
    void subscribe<{ id: string; text: string; job: boolean }>("nova-reminder", (reminder) => onReminder.current(reminder));
    // Ctrl+Alt+1/2/3 press the arc's buttons while a selection is showing.
    void subscribe<number>("nova-selection-key", (index) => selectionKey.current(index));
    void subscribe("nova-live-toggle", () => toggleLive.current());
    void subscribe<{ title: string; state: string }>("nova-agent", (run) => {
      if (run.state !== "running") setNotice(`Agent "${run.title}" ${run.state === "done" ? "finished — its report is open as a card" : "stopped"}.`);
    });
    void subscribe<string>("nova-sync", (message) => { if (message.startsWith("Sync failed")) setNotice(message); });
    void subscribe<{ kind: string; text: string }>("nova-focus", (event) => {
      setNotice(event.text);
      setBubble({ text: event.text, source: "", pinned: false, wide: false, failed: false, copied: false });
      if (speaksNow.current) void invoke<Speech | null>("speak_text", { text: event.text }).then(playAudio).catch(() => {});
    });
    void subscribe<Intake>("nova-voice-context", (payload) => {
      voiceContext.current = "Ok" in payload ? payload.Ok : null;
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
      const attachment = voiceContext.current;
      void voice.then(async (session) => {
        const wav = await session.stop();
        if (disposed) return;
        const text = await invoke<string>("transcribe_voice", { wav });
        if (!disposed) submit.current(text, attachment);
      }).catch((error) => {
        if (disposed) return;
        setError(String(error));
        setBubble({ text: String(error), source: "", pinned: false, wide: false, failed: true, copied: false });
      })
        .finally(() => {
          transcribing = false;
          if (!disposed) setRecording(false);
        });
    };
    const cancelVoice = () => {
      const voice = pendingVoice;
      pendingVoice = undefined;
      handsFreeTake = false;
      setRecording(false);
      setHandsFree(false);
      if (voice) void voice.then((session) => session.discard(), () => {});
    };
    const startVoice = (manual: boolean, giveUp?: number) => {
      if (pendingVoice || transcribing || inFlight.current) return;
      voiceContext.current = null;
      handsFreeTake = manual;
      voiceStartedAt = performance.now();
      setHandsFree(manual);
      setRecording(true);
      const recording = recordVoice({
        // A follow-up or wake take that hears nothing closes quietly instead of saying "I didn't catch that".
        onSilence: (heard) => { if (!handsFreeTake) return; if (heard) finishVoice(); else cancelVoice(); },
        deviceId: settingsRef.current?.mic_device ?? "",
        giveUpMs: giveUp,
      });
      pendingVoice = recording;
      void recording.catch((error) => {
        if (disposed || pendingVoice !== recording) return;
        pendingVoice = undefined;
        handsFreeTake = false;
        setRecording(false);
        setHandsFree(false);
        setError(String(error));
        setBubble({ text: String(error), source: "", pinned: false, wide: false, failed: true, copied: false });
      });
    };
    followUp.current = () => startVoice(true, 6000);
    manualVoice.current = () => {
      if (pendingVoice) {
        finishVoice();
      } else {
        startVoice(true);
      }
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
        startVoice(false);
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
      setReplyId((id) => id + 1);
      // The cloud failed and the local model answered: say so, or it looks like Nova got worse.
      if (answer.fallback) setNotice(`Cloud model failed, so your local model answered: ${answer.fallback}`);
      // A conversational reply may have been appended to memory; refresh the count so the line
      // appears (or grows) without another round trip on the next open.
      refreshMemory();
      setBubble((current) => {
        if (!current) return current;
        let text = answer.text;
        let query: string | undefined;
        const line = /^\s*Query:\s*(.+)\n+/i.exec(text);
        if (current.kind === "search" && line) {
          query = line[1].trim();
          text = text.slice(line[0].length);
        }
        const already = current.kind === "translate" && text.trim().replace(/[."']/g, "").toUpperCase() === "ALREADY";
        if (already) text = `This is already in ${current.target}. Translate it into:`;
        // Language choices wait for a pick instead of fading out under the pointer.
        return { ...current, text, query, already, pinned: current.pinned || already, wide: /\`\`\`|\n\s*\|/.test(text) };
      });
      if (fromVoice.current && settingsRef.current?.keep_listening) {
        void (async () => {
          // Two quiet checks in a row: the streamed voice may still be synthesizing its last sentence.
          for (let quiet = 0, i = 0; quiet < 2 && i < 480; i++) {
            await new Promise((resolve) => window.setTimeout(resolve, 250));
            quiet = !isPlaying() && !(await invoke<boolean>("is_speaking").catch(() => false)) ? quiet + 1 : 0;
          }
          if (!inFlight.current) followUp.current();
        })();
      }
      // Fire and forget: a missing voice or device costs the audio, never the answer. A cloud
      // voice comes back as audio for the element here; the system voice has already spoken.
      if (speaksNow.current && !answer.spoken) {
        void invoke<Speech | null>("speak_reply", { text: answer.text }).then(playAudio).catch(() => {});
      }
    } catch (e) {
      speechNow.current = null;
      stopStream();
      void invoke("stop_speaking").catch(() => {});
      const source = searchFallback.current;
      if (source !== null) {
        // The model couldn't search (no tools, offline): the browser still can.
        void invoke("search_text", { text: source }).catch(() => {});
        setBubble((current) => current && { ...current, text: "Nova couldn't search this itself, so it's open in your browser.", failed: false });
      } else {
        setError(String(e));
        setBubble((current) => current && { ...current, text: String(e), failed: true });
      }
    } finally {
      searchFallback.current = null;
      fromVoice.current = false;
      inFlight.current = false;
      setBusy(false);
      setWorking(false);
      chunks.onmessage = () => {};
    }
  }, [action, prompt, context, image, onOpen, sharing, refreshMemory]);

  busyRef.current = busy || recording;

  // "Hey Nova": short speech segments go to Canary on this PC; nothing is sent anywhere. Paused
  // while Nova talks, listens or answers, and during a Live call.
  useEffect(() => {
    if (!settings?.wake_word || !settings.canary_model) { setWakeOn(false); return; }
    let stop: (() => void) | undefined;
    let disposed = false;
    let checking = false;
    void listenSegments(async (wav) => {
      if (checking || busyRef.current || liveCall.current || isPlaying()) return;
      checking = true;
      try {
        if (await invoke<boolean>("is_speaking")) return;
        const rest = await invoke<string | null>("wake_check", { wav });
        if (rest === null || busyRef.current) return;
        if (rest.trim()) submit.current(rest, null);
        else followUp.current();
      } catch { /* a failed segment is just not a wake */ } finally { checking = false; }
    }, () => busyRef.current || Boolean(liveCall.current), settings.mic_device).then((dispose) => {
      if (disposed) dispose(); else { stop = dispose; setWakeOn(true); }
    }, (error) => setNotice(`Wake word is off: ${error}`));
    return () => { disposed = true; stop?.(); setWakeOn(false); };
  }, [settings?.wake_word, settings?.canary_model, settings?.mic_device]);

  // A Live call: Gemini speaks and listens directly; tool work goes to the full agent.
  const toggleLive = useRef<() => void>(() => {});
  toggleLive.current = () => {
    if (liveCall.current) { liveCall.current.stop(); return; }
    const s = settingsRef.current;
    if (!s) return;
    speechNow.current = null;
    stopStream();
    void invoke("stop_speaking").catch(() => {});
    const key = s.live_api_key || (s.voice_cloud === "gemini" ? s.voice_api_key : "");
    const name = s.user_name.trim();
    const system = `You are Nova, ${name ? `${name}'s` : "the user's"} desktop companion, in a live voice call. Speak naturally and briefly, in the language the user speaks. For anything that needs tools — their notes and memory, reminders, focus, the screen or apps, the web, cards or background agents — call nova_agent with the full request, then say the result in your own words. Never claim something happened unless nova_agent said so.`;
    setLiveCaption("");
    void startLive({
      key, model: s.live_model, voice: s.live_voice, system, deviceId: s.mic_device,
      runAgent: async (request) => {
        const reply = await invoke<Reply>("ask_companion", { action: "auto", prompt: request, context: "", image: null, chunks: new Channel<string>() });
        return reply.text;
      },
      on: {
        state: (state) => { setLive(state); if (state === "closed") liveCall.current = null; },
        caption: (who, text) => setLiveCaption(`${who === "you" ? "You" : "Nova"}: ${text}`),
        error: (message) => { setError(message); setNotice(message); },
      },
    }).then((call) => { liveCall.current = call; }, (error) => { setLive("closed"); setError(String(error)); });
  };
  useEffect(() => () => liveCall.current?.stop(), []);

  const forgetConversation = useCallback(() => {
    void invoke("clear_conversation").then(() => {
      setMemory((current) => current && { ...current, count: 0, last_at: null });
    }, (error) => setError(String(error)));
  }, []);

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
    submit.current = (text, attachment) => {
      setPrompt(text);
      if (attachment) {
        // The pointer inspection carries both the line/paragraph and a marked crop. Keep them
        // together; a text-only model drops the image later with a clear note.
        setContext(attachment.text);
        setName(attachment.name);
        setImage(attachment.image);
        setShowContext(Boolean(attachment.text || attachment.image));
      }
      const supplied = attachment ? attachment.text : context;
      const picture = attachment ? attachment.image ?? null : image ?? null;
      if (!text.trim() && !picture) {
        const message = "I didn't catch that. Try again.";
        setError(message);
        setBubble({ text: message, source: "", pinned: false, wide: false, failed: true, copied: false });
        return;
      }
      fromVoice.current = true;
      // Voice answers use the compact cloud too; the panel is not opened by the answer.
      setBubble({ text: "", source: "", pinned: false, wide: false, failed: false, copied: false });
      void ask(action, text, supplied, picture, false);
    };
    onReminder.current = (reminder) => {
      // A job is a request Nova makes of itself: same agent, same confirmations. If an answer is
      // already running it would be dropped, so it shows as a reminder instead.
      if (reminder.job && !inFlight.current) {
        setBubble({ text: "", source: "", pinned: true, wide: false, failed: false, copied: false });
        void ask(action, `Scheduled job: ${reminder.text}\n\nNobody is waiting at the screen. Do the work, then report the result briefly.`, "", null, false);
        return;
      }
      const text = `${reminder.job ? "Scheduled job waiting" : "Reminder"}: ${reminder.text}`;
      setNotice(text);
      setBubble({ text, source: "", pinned: true, wide: false, failed: false, copied: false, reminder: reminder.id });
      if (speaksNow.current) void invoke<Speech | null>("speak_text", { text: reminder.text }).then(playAudio).catch(() => {});
    };
    autoExplain.current = (attachment) => {
      setContext(attachment.text);
      setName(attachment.name);
      setImage(attachment.image);
      setShowContext(true);
      void ask("explain", "", attachment.text, attachment.image ?? null);
    };
    autoDescribe.current = (attachment) => {
      setPrompt("");
      setContext(attachment.text);
      setName(attachment.name);
      setImage(attachment.image);
      setShowContext(Boolean(attachment.text || attachment.image));
      if (inFlight.current) {
        setError("Wait for the current answer, then Alt-hover again.");
        return;
      }
      // A compact cloud, not the panel: thinking dots first, then a short answer.
      setBubble({ text: "", source: "", pinned: false, wide: false, failed: false, copied: false });
      void ask(
        "ask",
        "Describe what is shown in this image in one short sentence, under 20 words. Only add what it means if that is useful.",
        attachment.text,
        attachment.image ?? null,
        false,
      );
    };
  }, [ask, action, context, image]);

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
      {live !== "closed" && <div className="live-status" role="status">
        <span className={`live-dot ${live}`} aria-hidden="true" />
        Live · {live}{liveCaption && <span className="live-caption"> — {liveCaption.slice(-140)}</span>}
      </div>}
      {wakeOn && live === "closed" && !recording && <div className="wake-status">Listening for "Hey Nova"</div>}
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
        <button className="ghost watch-toggle" aria-pressed={watch?.state === "watching"}
          disabled={busy || (!sharing && watch?.state !== "watching")}
          title={!sharing && watch?.state !== "watching" ? "Share this display or a window first" : undefined}
          onClick={() => {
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
          onChange={(e) => {
            const route = e.target.value as Action;
            setAction(route);
            onRoute(route);
          }}>
          <option value="ask">Local · quick answer</option>
          <option value="auto">Auto · cloud when set up</option>
          <option value="reason">Cloud · always</option>
        </select>
        <button className="ghost speak-toggle" aria-pressed={speaks} disabled={busy} onClick={() => {
          const enabled = !speaks;
          setSpeaks(enabled);
          speaksNow.current = enabled;
          void invoke("set_speech", { enabled }).catch((error) => setError(String(error)));
        }}><Icon icon={speaks ? Volume2 : VolumeX} />Read replies aloud</button>
        {/* Manual dictation: click to listen hands-free, click again to send. */}
        <button className="ghost mic-toggle" aria-pressed={recording} disabled={busy}
          aria-label={recording ? "Stop voice input" : "Voice input"}
          title={recording ? "Stop and send" : "Voice input"}
          onClick={() => manualVoice.current()}>
          <Icon icon={Mic} />
        </button>
        <button className={`ghost live-toggle${live !== "closed" ? " on" : ""}`} aria-pressed={live !== "closed"}
          aria-label={live !== "closed" ? "End Live call" : "Start Live call"} title={live !== "closed" ? "End the call (Esc)" : "Live call with Gemini"}
          onClick={() => toggleLive.current()}><Icon icon={live !== "closed" ? PhoneOff : Phone} /></button>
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
          onClick={() => void ask(routeNow.current, action.prompt)} aria-label={action.label} title={action.label}>
          {action.label}</button>)}
      </div>}
      <div className="companion-output" aria-live="polite" aria-atomic="true">
        {recording ? <p className="thinking-label">Listening…</p>
          : busy ? <>
            {toolLine && <p className="tool-line" role="status"><Icon icon={FileText} />{toolLine}</p>}
            {partial ? <Markdown className="reply-text" text={partial} /> : !toolLine && <p className="thinking-label">Nova is thinking…</p>}
          </>
          : reply ? <><Markdown className="reply-text" text={reply.text} />
            <div className="reply-source" title={reply.fallback ?? undefined}><Icon icon={reply.local ? Cpu : Cloud} />
              {reply.local ? (reply.fallback ? "Local (cloud failed)" : "Local") : "Cloud"} · {reply.model}</div></>
          : <p className="companion-hint">
            <span><Icon icon={Sparkles} />A little help, wherever you work.</span>
            <span><Icon icon={Keyboard} /><kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>N</kbd> to summon Nova</span>
            <span><Icon icon={Crosshair} /><kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>A</kbd> to ask about the pointer</span>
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
          : action === "auto" ? "Auto uses your cloud model when one is set up, including screenshots Nova takes to see or use your screen. Images you attach stay local."
          : "Questions use local Ollama. Seeing the screen and using apps work best with a cloud model."}</span>
      </div>
      {memory?.enabled && memory.count > 0 && <div className="memory-note" role="status">
        <Icon icon={Sparkles} size={11} />
        <span>Nova remembers {memory.count} recent {memory.count === 1 ? "exchange" : "exchanges"}.</span>
        <button className="ghost" disabled={busy} onClick={forgetConversation}>Forget</button>
      </div>}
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
      {(bubble.kind || bubble.reminder || bubble.title) && <div className="bubble-head">
        <span className="bubble-kind">{bubble.title ? bubble.title : bubble.reminder ? "Reminder" : bubble.kind === "translate" ? `Translate → ${bubble.target}`
          : bubble.kind === "search" ? (bubble.query ? `Search · ${bubble.query}` : "Search") : "Explain"}</span>
        {bubble.app && <span className="bubble-app">{bubble.app}</span>}
      </div>}
      {bubble.text || (busy && partial)
        ? <div ref={bubbleText} className={`answer-text${expanded ? " expanded" : ""}`}>
          {bubble.text || partial.replace(/^\s*Query:[^\n]*\n*/i, "")}</div>
        : <div className="thinking-dots" role="status" aria-label="Nova is thinking">
          <span /><span /><span />
        </div>}
      {bubble.choices && <div className="answer-actions language-chips" role="group" aria-label="Choices">
        {bubble.choices.map((choice) => <button key={choice.label} className="ghost" onClick={() => { choice.run(); setBubble(null); }}>{choice.label}</button>)}
      </div>}
      {bubble.already && bubble.source && <div className="answer-actions language-chips" role="group" aria-label="Translate into">
        {LANGUAGES.filter((language) => language !== bubble.target).slice(0, 8).map((language) =>
          <button key={language} className="ghost" onClick={() => translateInto(bubble.source, language)}>{language}</button>)}
      </div>}
      {bubble.reminder && <div className="answer-actions reminder-actions">
        <Icon icon={Bell} size={12} />
        {["10m", "1h", "tomorrow"].map((until) => <button key={until} className="ghost" onClick={() => {
          void invoke("snooze_reminder", { id: bubble.reminder, until }).then(() => setBubble(null), (error) => setError(String(error)));
        }}>{until === "tomorrow" ? "Tomorrow" : `Snooze ${until}`}</button>)}
        <button className="ghost" aria-label="Done" title="Done" onClick={() => setBubble(null)}><Icon icon={X} size={12} /></button>
      </div>}
      {!!bubble.text && !bubble.reminder && !bubble.choices && <div className="answer-actions">
        <button className="ghost" onClick={() => {
          // The bubble has to say it worked: the panel's notice is not on screen here.
          void invoke("clipboard_copy", { text: bubble.text, format: "plain", pattern: "" }).then(() => {
            setBubble((current) => current && { ...current, copied: true });
            window.setTimeout(() => setBubble((current) => current && { ...current, copied: false }), 1500);
          }, (error) => setError(String(error)));
        }} aria-label={bubble.copied ? "Copied" : "Copy"} title={bubble.copied ? "Copied" : "Copy"}>
          <Icon icon={bubble.copied ? Check : Copy} size={12} />
        </button>
        {/* Only a translation replaces the selection: an explanation or search result never does. */}
        {bubble.source && bubble.kind === "translate" && !bubble.already && <button className="ghost" onClick={() => {
          void invoke("replace_selection", { expected: bubble.source, text: bubble.text })
            .then(() => setBubble(null), (error) => setError(String(error)));
        }} aria-label="Replace" title="Type the translation over the selection"><Icon icon={Replace} size={12} /></button>}
        {bubble.kind === "translate" && !bubble.already && bubble.source && <select className="bubble-select" aria-label="Translate into"
          value={bubble.target} onChange={(e) => translateInto(bubble.source, e.target.value)}>
          {LANGUAGES.map((language) => <option key={language}>{language}</option>)}
        </select>}
        {bubble.kind === "search" && <button className="ghost" onClick={() => {
          void invoke("search_text", { text: bubble.query || bubble.source }).catch((error) => setError(String(error)));
        }} aria-label="Open in browser" title={`Search the web for “${bubble.query || bubble.source.slice(0, 60)}”`}>
          <Icon icon={ExternalLink} size={12} /></button>}
        {bubble.source && <button className="ghost" aria-label="Ask more" title="Ask a follow-up about this" onClick={() => {
          setContext(bubble.source);
          setName("Selected text");
          setImage(undefined);
          setShowContext(true);
          setPrompt("");
          setBubble(null);
          onOpen();
          requestAnimationFrame(() => input.current?.focus());
        }}><Icon icon={MessageSquare} size={12} /></button>}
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
  // Fixed on purpose: these three work on any selection, and all three answer in the bubble.
  const selectionActions: [Action | "search", string][] = [
    ["translate", "Translate"], ["search", "Search"], ["explain", "Explain"],
  ];
  // Translate the same selection into another language (from the bubble's language picker).
  const translateInto = (text: string, target: string) => {
    if (inFlight.current) return;
    setBubble({ text: "", source: text, pinned: false, wide: false, failed: false, copied: false, kind: "translate", target });
    void ask("translate", `Translate into ${target}.`, text, null, false);
  };
  const runSelection = (action: Action | "search") => {
    if (!selection || inFlight.current) return;
    const text = selection.text;
    // The app in front is where the text was selected; grounding off says nothing, which is right.
    void invoke<string>("live_state").then((state) => {
      const app = state.split(" · ")[0]?.replace(/\.exe$/i, "");
      if (app && !/^\w{3} \d/.test(app)) setBubble((current) => current && current.source === text ? { ...current, app } : current);
    }, () => {});
    setContext(text);
    setName("Selected text");
    setImage(undefined);
    setShowContext(true);
    setExpanded(false);
    setSelection(null);
    if (action === "translate") {
      translateInto(text, settingsRef.current?.translate_to?.trim() || "English");
      return;
    }
    const kind = action === "search" ? "search" : "explain";
    setBubble({ text: "", source: text, pinned: false, wide: false, failed: false, copied: false, kind });
    if (action === "search") searchFallback.current = text;
    void ask(action === "search" ? "search" : "explain", "", text, null, false);
  };
  selectionKey.current = (index) => {
    const pick = selectionActions[index];
    if (pick && selection && !bubble) runSelection(pick[0]);
  };
  // A gentle prompt by the dot with its own buttons (body doubling's check-ins, the day's shape,
  // "you seem stuck"). It stays until answered or dismissed, and is spoken if read-aloud is on.
  const nudge = (title: string, text: string, choices: { label: string; run: () => void }[] = [], speak = true) => {
    setBubble({ text, source: "", pinned: true, wide: false, failed: false, copied: false, title, choices });
    if (speak && speaksNow.current) void invoke<Speech | null>("speak_text", { text }).then(playAudio).catch(() => {});
  };
  // Another tab (Tasks' "Help me") asks through the same path as typing it here.
  const send = (text: string) => {
    setPrompt(text);
    setBubble(null);
    void ask(routeNow.current, text, "", null, true);
  };
  return { content, palette, bubble, bubbleView, busy, working, recording, sharing, error, ready: reply !== null, send, nudge,
    live, wakeOn, lastReply: reply?.text ?? "",
    replyId, notice, attach, watch, selection, selectionActions, runSelection, toolLine,
    dismissSelection: () => setSelection(null), cycleClipboard, refreshMemory };
}
