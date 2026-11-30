import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Icon, Trash2, Check } from "./icons";

// Memory you can see: every durable memory Nova keeps about the user, as a card they can edit or
// forget. Nothing is hidden: what's here is exactly what Nova reads back.
type Entry = {
  id: string; kind: "note" | "project" | "commitment"; title: string; details: string;
  status: "active" | "open" | "done"; tags: string[]; due: string | null; updated_at: number;
};

const KIND_LABEL: Record<Entry["kind"], string> = { note: "About you", project: "Project", commitment: "Commitment" };

export function MemoryCards() {
  const [cards, setCards] = useState<Entry[] | null>(null);
  const [problem, setProblem] = useState("");
  const [confirming, setConfirming] = useState<string | null>(null);

  const load = () => void invoke<Entry[] | null>("memory_cards").then((list) => { setCards(list ?? []); setProblem(""); }, (error) => setProblem(String(error)));
  useEffect(load, []);

  const edit = (id: string, patch: { title?: string; details?: string; status?: Entry["status"] }) =>
    void invoke<Entry>("memory_edit", { id, ...patch }).then(
      (updated) => setCards((all) => all && all.map((card) => (card.id === id ? updated : card))),
      (error) => setProblem(String(error)));

  const forget = (id: string) => {
    // Two clicks: the first arms the button, so a stray click never deletes a memory.
    if (confirming !== id) { setConfirming(id); return; }
    void invoke("memory_forget", { id }).then(() => {
      setCards((all) => all && all.filter((card) => card.id !== id));
      setConfirming(null);
    }, (error) => setProblem(String(error)));
  };

  if (problem) return <div className="note">{problem}</div>;
  if (!cards) return <div className="note">Loading…</div>;
  if (cards.length === 0) return <div className="note">Nothing saved yet. Tell Nova "remember that I prefer short answers" and it shows up here.</div>;

  return <ul className="memory-cards">
    {cards.map((card) => <li key={card.id} className={`memory-card${card.status === "done" ? " done" : ""}`}>
      <div className="memory-meta">
        <span className="bubble-kind">{KIND_LABEL[card.kind]}</span>
        {card.due && <span className="note">due {card.due}</span>}
        {card.tags.length > 0 && <span className="note">{card.tags.join(" · ")}</span>}
      </div>
      <input className="memory-title" aria-label={`${KIND_LABEL[card.kind]} title`} defaultValue={card.title} key={`t${card.updated_at}`}
        onBlur={(e) => { const title = e.target.value.trim(); if (title && title !== card.title) edit(card.id, { title }); }}
        onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} />
      <textarea className="memory-details" aria-label={`${card.title} details`} rows={2} defaultValue={card.details} key={`d${card.updated_at}`}
        placeholder="Details"
        onBlur={(e) => { if (e.target.value !== card.details) edit(card.id, { details: e.target.value }); }} />
      <div className="row">
        {card.kind === "commitment" && <button className="ghost" aria-pressed={card.status === "done"}
          onClick={() => edit(card.id, { status: card.status === "done" ? "open" : "done" })}>
          <Icon icon={Check} />{card.status === "done" ? "Done" : "Mark done"}</button>}
        <button className={`ghost${confirming === card.id ? " danger" : ""}`} onClick={() => forget(card.id)}
          onBlur={() => confirming === card.id && setConfirming(null)}>
          <Icon icon={Trash2} />{confirming === card.id ? "Forget it for good?" : "Forget"}</button>
      </div>
    </li>)}
  </ul>;
}
