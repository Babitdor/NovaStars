import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Icon, Undo2 } from "./icons";

// Receipts: everything Nova did, newest first — what it looked at, what it changed, what it
// clicked — with Undo where undo is honest. Trust in computer use comes from being able to look.
type Receipt = {
  id: number; at: number; tool: string; summary: string; result: string;
  thumb: string | null; undo: { kind: string } | null; undone: boolean; background: boolean;
};

const TOOL_LABEL: Record<string, string> = {
  computer: "Used mouse & keyboard", type_into_field: "Typed into a field", screenshot: "Looked at the screen",
  look_at_pointer: "Looked where you pointed", read_screen: "Read the screen", draw: "Drew on the screen",
  web_search: "Searched the web", web_fetch: "Read a web page", write_file: "Wrote a note", run_command: "Ran a command",
  remember: "Remembered", update_memory: "Updated a memory", set_reminder: "Set a reminder", add_task: "Added a task",
  task_step: "Moved a task along", save_skill: "Saved a skill", install_skill: "Installed a skill", show_card: "Opened a card",
  send_agent: "Sent an agent", add_connection: "Connected a server", start_focus: "Started focus", stop_focus: "Ended focus",
};
const label = (tool: string) => TOOL_LABEL[tool] ?? (tool.startsWith("mcp__") ? `Used ${tool.split("__")[1]}` : tool.replace(/_/g, " "));
const when = (at: number) => new Date(at * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });

export function ActivityPage() {
  const [receipts, setReceipts] = useState<Receipt[] | null>(null);
  const [note, setNote] = useState("");
  const load = useCallback(() => void invoke<Receipt[] | null>("receipts_list").then((list) => setReceipts(list ?? []), () => setReceipts([])), []);
  useEffect(() => {
    load();
    const offs = [listen("nova-receipt", load), listen("nova-receipts-changed", load)];
    return () => offs.forEach((off) => void off.then((dispose) => dispose()));
  }, [load]);

  if (!receipts) return <div className="note">Loading…</div>;
  return <>
    <label>Everything Nova did</label>
    <div className="note">Each step Nova takes leaves a receipt. Undo works for notes, reminders, tasks, skills and memories; clicks and typing in other apps can't be taken back automatically.</div>
    {note && <div className="note" role="status">{note}</div>}
    {receipts.length === 0 && <div className="note">Nothing yet.</div>}
    <ol className="receipts">
      {receipts.map((receipt) => <li key={receipt.id} className={`receipt${receipt.undone ? " undone" : ""}`}>
        <div className="receipt-head">
          <span className="bubble-kind">{label(receipt.tool)}</span>
          <span className="note">{when(receipt.at)}{receipt.background ? " · agent" : ""}</span>
        </div>
        {receipt.summary && <div className="receipt-summary">{receipt.summary}</div>}
        {receipt.thumb && <img className="receipt-thumb" alt="The screen right after this step" src={`data:image/png;base64,${receipt.thumb}`} />}
        {receipt.result && <div className="receipt-result">{receipt.result.split("\n")[0].slice(0, 200)}</div>}
        {receipt.undo && !receipt.undone && <button className="ghost" onClick={() => void invoke<string>("receipt_undo", { id: receipt.id })
          .then((said) => { setNote(said); load(); }, (error) => setNote(String(error)))}><Icon icon={Undo2} />Undo</button>}
        {receipt.undone && <span className="note">Undone</span>}
      </li>)}
    </ol>
  </>;
}
