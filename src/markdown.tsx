import type { ReactNode } from "react";

// Model replies arrive as Markdown. This renders the subset they actually use — fenced
// code, headings, lists, quotes, bold/italic, inline code and links — and stays tolerant
// of half-written markup so the streaming preview can share it.
// Links render as text plus the address: a real <a> would navigate the frameless tray
// window away from the app, and no opener plugin is installed.
// shortcut: no tables, nested lists or images; swap in a real parser if replies need them.

const INLINE = /`([^`\n]+)`|\*\*([^*]+)\*\*|\*([^*\n]+)\*|\[([^\]\n]+)\]\(([^)\s]+)\)/g;

function inline(text: string, key: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let last = 0;
  for (const match of text.matchAll(INLINE)) {
    if (match.index > last) nodes.push(text.slice(last, match.index));
    const id = `${key}-${match.index}`;
    const [, code, bold, italic, label, link] = match;
    if (code !== undefined) nodes.push(<code key={id}>{code}</code>);
    else if (bold !== undefined) nodes.push(<strong key={id}>{bold}</strong>);
    else if (italic !== undefined) nodes.push(<em key={id}>{italic}</em>);
    else nodes.push(<span className="md-link" key={id}>{label} <span className="md-url">{link}</span></span>);
    last = match.index + match[0].length;
  }
  if (last < text.length) nodes.push(text.slice(last));
  return nodes;
}

export function Markdown({ text, className }: { text: string; className?: string }) {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let paragraph: string[] = [];
  const flush = () => {
    if (!paragraph.length) return;
    const key = `p${blocks.length}`;
    blocks.push(<p key={key}>{paragraph.flatMap((line, index) => index === 0
      ? inline(line, `${key}${index}`)
      : [<br key={`${key}b${index}`} />, ...inline(line, `${key}${index}`)])}</p>);
    paragraph = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fence = /^\s*```(\w*)\s*$/.exec(line);
    if (fence) {
      flush();
      const code: string[] = [];
      for (i++; i < lines.length && !/^\s*```/.test(lines[i]); i++) code.push(lines[i]);
      blocks.push(<pre className="md-code" key={`c${blocks.length}`}><code>{code.join("\n")}</code></pre>);
      continue;
    }
    const heading = /^\s*#{1,6}\s+(.*)$/.exec(line);
    const bullet = /^\s*[-*+]\s+(.*)$/.exec(line);
    const numbered = /^\s*\d+[.)]\s+(.*)$/.exec(line);
    if (heading) {
      flush();
      blocks.push(<p className="md-h" key={`h${blocks.length}`}>{inline(heading[1], `h${blocks.length}`)}</p>);
    } else if (bullet || numbered) {
      flush();
      const items: string[] = [];
      for (; i < lines.length; i++) {
        const item = (/^\s*[-*+]\s+(.*)$/.exec(lines[i]) ?? /^\s*\d+[.)]\s+(.*)$/.exec(lines[i]));
        if (!item) break;
        items.push(item[1]);
      }
      i--;
      const List = bullet ? "ul" : "ol";
      blocks.push(<List key={`l${blocks.length}`}>{items.map((item, index) =>
        <li key={index}>{inline(item, `l${blocks.length}${index}`)}</li>)}</List>);
    } else if (/^\s*>\s?/.test(line)) {
      flush();
      const quoted: string[] = [];
      for (; i < lines.length && /^\s*>\s?/.test(lines[i]); i++) quoted.push(lines[i].replace(/^\s*>\s?/, ""));
      i--;
      blocks.push(<blockquote key={`q${blocks.length}`}>{quoted.flatMap((line, index) => index === 0
        ? inline(line, `q${blocks.length}${index}`)
        : [<br key={`q${blocks.length}b${index}`} />, ...inline(line, `q${blocks.length}${index}`)])}</blockquote>);
    } else if (/^\s*([-*_])\1{2,}\s*$/.test(line)) {
      flush();
      blocks.push(<hr key={`r${blocks.length}`} />);
    } else if (line.trim()) {
      paragraph.push(line.trim());
    } else {
      flush();
    }
  }
  flush();
  return <div className={className}>{blocks}</div>;
}
