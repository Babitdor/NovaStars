import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { Snip } from "./Screen";
import Overlay from "./Overlay";
import { CardWindow } from "./Card";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import "./styles.css";

function InlineSuggestion() {
  const [suggestion, setSuggestion] = useState<{ text: string; ready: boolean }>();
  useEffect(() => {
    const unlisten = listen<{ text: string; ready: boolean }>("nova-ghost", ({ payload }) => setSuggestion(payload));
    return () => { void unlisten.then((dispose) => dispose()); };
  }, []);
  return suggestion ? <aside className="inline-suggestion">
    <div>{suggestion.text}</div>
    <small>{suggestion.ready ? "Tab to accept · Esc to dismiss" : "Suggesting…"}</small>
  </aside> : null;
}

const label = (window as Window & { __TAURI_INTERNALS__?: { metadata?: unknown } }).__TAURI_INTERNALS__?.metadata
  ? getCurrentWindow().label : "main";
ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {label === "ghost" ? <InlineSuggestion />
      : label === "snip" ? <Snip />
      : label.startsWith("overlay-") ? <Overlay />
      : label.startsWith("card-") ? <CardWindow />
      : <App />}
  </React.StrictMode>
);
