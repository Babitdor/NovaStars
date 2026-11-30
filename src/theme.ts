// The skin's tokens, read live from the stylesheet, for surfaces that paint with canvas or SVG
// (the on-screen drawing overlay, card charts). One source of truth: re-skin styles.css and
// every surface follows.

export type Theme = {
  ground: string; panel: string; text: string; muted: string; rule: string;
  accent: string; proof: string; live: string; body: string; display: string;
  /** Distinct series/branch colours, starting from the accent. */
  series: string[];
};

let cached: Theme | null = null;

export function theme(): Theme {
  if (cached) return cached;
  const style = getComputedStyle(document.documentElement);
  const read = (name: string, fallback: string) => style.getPropertyValue(name).trim() || fallback;
  const accent = read("--accent", "#f7b98a");
  const text = read("--text", "#fad9b6");
  const proof = read("--proof-text", "#d89593");
  const live = read("--live", "#b3a7ac");
  cached = {
    ground: read("--ground", "#030e3e"),
    panel: read("--panel", "#131b5d"),
    text,
    muted: read("--muted", "rgba(250,217,182,.72)"),
    rule: read("--rule", "rgba(250,217,182,.26)"),
    accent,
    proof,
    live,
    body: read("--font-body", "Consolas, monospace"),
    display: read("--font-display", "Georgia, serif"),
    // Within the warm phosphor family, stepped so neighbours stay apart.
    series: [accent, text, live, proof, "#e8a06a", "#c9b8d8"],
  };
  return cached;
}
