// What changed, newest first. The panel's "What's new" page reads this list as it is.
export type Update = { version: string; date: string; items: { kind: "new" | "improved" | "fixed"; title: string; text: string }[] };

export const UPDATES: Update[] = [
  {
    version: "0.5.0",
    date: "2026-11-30",
    items: [
      { kind: "new", title: "Teach me by showing", text: "Say \"watch me do this once\" (or Abilities → Teach Nova), do it, press Stop. I turn it into a skill I can repeat with your mouse and keyboard." },
      { kind: "new", title: "I'll sit with you", text: "On a task, press Sit with me: a focus block, a quiet check-in every 10 minutes, and a small celebration when it's done." },
      { kind: "new", title: "A pen, not a panel", text: "Ask how to do something on screen and I draw the answer there, each mark appearing as I say it." },
      { kind: "new", title: "Receipts", text: "Setup → Activity shows everything I did, with what the screen looked like and Undo for notes, reminders, tasks, skills and memories." },
      { kind: "new", title: "I notice when you're stuck — once", text: "An error dialog, or a long stretch on one thing: I offer help one time, then stay quiet." },
      { kind: "new", title: "The shape of the day", text: "A morning card when you sit down, and in the evening what you finished. Never what you didn't." },
      { kind: "new", title: "Memory you can see", text: "Memory shows what I know about you as cards you can edit or forget." },
      { kind: "improved", title: "Explain, Translate and Search answer", text: "In a bubble by your selection, with your model. Search reads long selections and answers with sources." },
      { kind: "improved", title: "One look", text: "Drawings, cards and bubbles share the panel's skin; the dot wears a ring with your task's progress; Ctrl+Alt+1/2/3 press the selection buttons." },
    ],
  },
  {
    version: "0.4.0",
    date: "2026-11-29",
    items: [
      { kind: "improved", title: "No more \"add context\"", text: "Ask anything plainly. When you mean something on screen, I look at what you're pointing at myself instead of asking you to paste it." },
      { kind: "new", title: "I use your computer", text: "Ask me to do something in an app and I move the mouse, click, type, scroll and press keys, checking the screen after each step. I ask once per task; Esc stops me." },
      { kind: "new", title: "Type it here", text: "Point at any text field and say \"type my address here\" — I click into it and type." },
      { kind: "new", title: "I draw to explain", text: "Arrows, highlights, a spotlight, sticky notes, callouts, step lists and flow diagrams, drawn right on your screen." },
    ],
  },
  {
    version: "0.3.0",
    date: "2026-11-29",
    items: [
      { kind: "new", title: "Hey Nova", text: "Turn on the wake word in Listening and just say \"Hey Nova\". It's heard and transcribed on this PC only." },
      { kind: "new", title: "Live calls", text: "A two-way voice call with Gemini: interrupt any time, Esc hangs up, and my tools still work. Ctrl+Alt+L or the phone button." },
      { kind: "new", title: "Keep listening", text: "After I answer out loud, the mic opens for your follow-up. Say nothing and it closes quietly." },
      { kind: "new", title: "Change your shortcuts", text: "Shortcuts lets you press new keys for every chord. They apply the moment you save." },
      { kind: "new", title: "Cards you can use", text: "Checklists you can tick, mind maps with branches to open, charts, quizzes, tables, notes and 3D models. Pin, resize, full screen, or save one as a picture." },
      { kind: "new", title: "Connections", text: "Add MCP servers (Linear, Notion, memory…) and their tools become mine. Or just ask me to connect one; I ask first." },
      { kind: "new", title: "Send an agent", text: "Hand off research or a write-up and keep working. The report opens as a card when it's done." },
      { kind: "new", title: "Skills from a link", text: "Install a skill from GitHub, skills.sh or any SKILL.md link, on the Abilities page or by asking." },
      { kind: "new", title: "Looks and personalities", text: "Five looks and five ways of talking — Nova, Sage, Spark, Noir and Coach — in Appearance. My face follows what I say." },
      { kind: "new", title: "Sync between computers", text: "Share reminders and skills through OneDrive or Dropbox, encrypted with your passphrase." },
    ],
  },
  {
    version: "0.2.0",
    date: "2026-11-29",
    items: [
      { kind: "new", title: "Welcome tour", text: "First launch walks you through your name, model, voice, Second Brain and shortcuts. Run it again from General." },
      { kind: "new", title: "A panel with pages", text: "Setup is now split into Home, Memory, Abilities, Model, Speaking, Listening, Shortcuts, General and Second brain." },
      { kind: "new", title: "Reminders", text: "Say \"remind me in 10 minutes\" or \"every weekday at 8\". They live on this PC and come back after a restart." },
      { kind: "new", title: "Snooze", text: "When one goes off, press Snooze or just say \"snooze 10 minutes\"." },
      { kind: "new", title: "Scheduled jobs", text: "Ask me to do work at set times, like a news summary every weekday at 8. Jobs need actions allowed and ask first." },
      { kind: "new", title: "Focus mode", text: "\"Focus for 30 minutes\" and I nudge you if you drift to YouTube, Reddit, games and the like. Edit the list in General." },
      { kind: "new", title: "Morning briefing", text: "The first time you talk to me each day, I start with what's due." },
      { kind: "new", title: "Skills", text: "Teach me a how-to and I keep it as a skill. Skills in your Second Brain's .agents/skills are picked up too." },
      { kind: "new", title: "Lite mode", text: "A lighter me for small local models: fewer tools, shorter answers. On the Model page." },
      { kind: "new", title: "Backup model", text: "If the cloud model fails, I answer with your local one instead. Never the other way round." },
      { kind: "new", title: "Pick your microphone", text: "Choose which mic I listen on, or leave it on automatic." },
      { kind: "new", title: "Save diagnostics", text: "Something broken? General → Save diagnostics writes a report to Downloads, with keys removed." },
    ],
  },
];
