/**
 * Helpers for rendering docs/WHITEPAPER.md: front matter, heading ids, citation links and the
 * legal section. The page renders whatever the file holds, so nothing here knows its contents
 * beyond a few conventions: YAML-style front matter, an optional opening blockquote (the
 * epigraph), "[12]" citations, a "References" numbered list, a "Notes" section whose
 * paragraphs start with a superscript marker ("¹ …") and a "Legal Notices" heading.
 */

export type FrontMatter = Record<string, string>;

/** Split `---` front matter (simple `key: value` lines) from the body. No YAML library needed. */
export function parseFrontMatter(source: string): { meta: FrontMatter; body: string } {
  const text = source.replace(/^﻿/, "");
  const m = /^---[ \t]*\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(text);
  if (!m) return { meta: {}, body: text };
  const meta: FrontMatter = {};
  for (const line of m[1].split(/\r?\n/)) {
    const kv = /^([A-Za-z0-9_-]+)\s*:\s*(.*)$/.exec(line);
    if (!kv) continue;
    let value = kv[2].trim();
    if (value.length >= 2 && ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'")))) {
      const quote = value[0];
      value = value.slice(1, -1);
      value = quote === '"' ? value.replace(/\\"/g, '"').replace(/\\\\/g, "\\") : value.replace(/''/g, "'");
    }
    meta[kv[1].toLowerCase()] = value;
  }
  return { meta, body: text.slice(m[0].length) };
}

/** An SVG's size from its viewBox ("0 0 720 352" -> 720 x 352), or null without one. */
export function figureSize(svg: string): { width: number; height: number } | null {
  const m = /viewBox="\s*[-\d.]+[\s,]+[-\d.]+[\s,]+([\d.]+)[\s,]+([\d.]+)\s*"/.exec(svg);
  return m ? { width: Number(m[1]), height: Number(m[2]) } : null;
}

/** A URL-safe id for a heading: "4.6 Settlement by web witnesses" -> "46-settlement-by-web-witnesses". */
export function slugify(text: string): string {
  const slug = text
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .replace(/[^a-z0-9\s-]/g, "")
    .trim()
    .replace(/[\s-]+/g, "-");
  return slug || "section";
}

/* ------------------------------------------------------------------ a minimal mdast walk */

type MdNode = {
  type: string;
  value?: string;
  url?: string;
  depth?: number;
  ordered?: boolean;
  start?: number | null;
  children?: MdNode[];
  data?: { hName?: string; hProperties?: Record<string, unknown> };
};

function textOf(node: MdNode): string {
  if (typeof node.value === "string") return node.value;
  return (node.children ?? []).map(textOf).join("");
}

function setProps(node: MdNode, props: Record<string, unknown>) {
  node.data = { ...node.data, hProperties: { ...node.data?.hProperties, ...props } };
}

/** The id a reference list item gets, and the one a citation links to. */
export const refId = (n: number | string) => `ref-${n}`;

const CITATION = /\[(\d+(?:\s*[,–-]\s*\d+)*)\]/g;

/** Turn "[12]" or "[12, 14]" in plain text into links to the matching reference. */
function citationNodes(value: string): MdNode[] | null {
  CITATION.lastIndex = 0;
  if (!CITATION.test(value)) return null;
  CITATION.lastIndex = 0;
  const out: MdNode[] = [];
  let last = 0;
  for (let m = CITATION.exec(value); m; m = CITATION.exec(value)) {
    if (m.index > last) out.push({ type: "text", value: value.slice(last, m.index) });
    const parts = m[1].split(/(\s*[,–-]\s*)/);
    if (parts.length === 1) {
      out.push(citeLink(parts[0], `[${parts[0]}]`));
    } else {
      out.push({ type: "text", value: "[" });
      for (const part of parts) out.push(/^\d+$/.test(part) ? citeLink(part, part) : { type: "text", value: part });
      out.push({ type: "text", value: "]" });
    }
    last = m.index + m[0].length;
  }
  if (last < value.length) out.push({ type: "text", value: value.slice(last) });
  return out;
}

function citeLink(n: string, label: string): MdNode {
  return { type: "link", url: `#${refId(n)}`, children: [{ type: "text", value: label }], data: { hProperties: { className: ["cite"], "aria-label": `Reference ${n}` } } };
}

function linkCitations(node: MdNode) {
  if (!node.children || node.type === "link" || node.type === "linkReference" || node.type === "heading") return;
  const next: MdNode[] = [];
  for (const child of node.children) {
    const split = child.type === "text" && child.value ? citationNodes(child.value) : null;
    if (split) next.push(...split);
    else {
      linkCitations(child);
      next.push(child);
    }
  }
  node.children = next;
}

/** The id of a note in the Notes section, and of the marker in the text that points to it. */
export const noteId = (n: number) => `note-${n}`;
export const noteRefId = (n: number) => `note-ref-${n}`;

const SUPERSCRIPT = "⁰¹²³⁴⁵⁶⁷⁸⁹";
const superscriptNumber = (s: string) => Number([...s].map((c) => SUPERSCRIPT.indexOf(c)).join(""));
/** A run of superscript digits not right after a digit ("10⁹" is a power, "[23].¹" a note). */
const NOTE_MARK = /(?<![0-9⁰¹²³⁴⁵⁶⁷⁸⁹])[⁰¹²³⁴⁵⁶⁷⁸⁹]+/g;

/**
 * Footnotes written as plain superscripts: each "¹" in the text links to the note in the
 * Notes section that starts with "¹", and that note's marker links back. Markers without
 * a matching note (or a Notes section) stay as they are.
 */
function linkNotes(top: MdNode[]) {
  const at = top.findIndex((n) => n.type === "heading" && n.depth === 2 && /^notes$/i.test(textOf(n).trim()));
  if (at < 0) return;
  const notes = new Set<number>();
  for (const node of top.slice(at + 1)) {
    if (node.type === "heading") break;
    if (node.type !== "paragraph") continue;
    setProps(node, { className: ["paper-note"] });
    const first = node.children?.[0];
    const m = first?.type === "text" ? /^([⁰¹²³⁴⁵⁶⁷⁸⁹]+)\s*/.exec(first.value ?? "") : null;
    if (!first || !m) continue;
    const n = superscriptNumber(m[1]);
    notes.add(n);
    setProps(node, { id: noteId(n) });
    first.value = (first.value ?? "").slice(m[0].length);
    node.children = [
      { type: "link", url: `#${noteRefId(n)}`, children: [{ type: "text", value: m[1] }], data: { hProperties: { className: ["note-mark"], "aria-label": `Note ${n}: back to the text` } } },
      { type: "text", value: " " },
      ...(node.children ?? []),
    ];
  }
  if (!notes.size) return;
  const linked = new Set<number>();
  const mark = (node: MdNode) => {
    if (!node.children || node.type === "link" || node.type === "linkReference" || node.type === "heading") return;
    const next: MdNode[] = [];
    for (const child of node.children) {
      if (child.type !== "text" || !child.value) {
        mark(child);
        next.push(child);
        continue;
      }
      const value = child.value;
      let last = 0;
      NOTE_MARK.lastIndex = 0;
      for (let m = NOTE_MARK.exec(value); m; m = NOTE_MARK.exec(value)) {
        const n = superscriptNumber(m[0]);
        if (!notes.has(n)) continue;
        if (m.index > last) next.push({ type: "text", value: value.slice(last, m.index) });
        const props: Record<string, unknown> = { className: ["note-mark"], "aria-label": `Note ${n}` };
        if (!linked.has(n)) props.id = noteRefId(n);
        linked.add(n);
        next.push({ type: "link", url: `#${noteId(n)}`, children: [{ type: "text", value: m[0] }], data: { hProperties: props } });
        last = m.index + m[0].length;
      }
      next.push(last ? { type: "text", value: value.slice(last) } : child);
    }
    node.children = next;
  };
  top.slice(0, at).forEach(mark);
}

function walk(node: MdNode, visit: (n: MdNode) => void) {
  visit(node);
  for (const child of node.children ?? []) walk(child, visit);
}

/** The heading that starts the small-print section at the end of the paper. */
export const LEGAL_HEADING = /^legal notices?$/i;

/**
 * remark plugin: ids on every heading, the opening blockquote marked as the epigraph,
 * citations linked to the reference list, ids on reference items, superscript footnote
 * markers linked both ways with their notes, and everything from the
 * "Legal Notices" heading on wrapped in a <section class="paper-legal">.
 */
export function remarkPaper() {
  return (tree: MdNode) => {
    const seen = new Map<string, number>();
    walk(tree, (node) => {
      if (node.type !== "heading") return;
      const base = slugify(textOf(node));
      const count = seen.get(base) ?? 0;
      seen.set(base, count + 1);
      setProps(node, { id: count ? `${base}-${count + 1}` : base });
    });

    const top = tree.children ?? [];
    if (top[0]?.type === "blockquote") setProps(top[0], { className: ["epigraph"] });

    linkCitations(tree);

    top.forEach((node, i) => {
      if (node.type !== "heading" || node.depth !== 2 || !/^references$/i.test(textOf(node).trim())) return;
      const list = top.slice(i + 1).find((n) => n.type === "list" || n.type === "heading");
      if (list?.type !== "list" || !list.ordered) return;
      const start = list.start ?? 1;
      (list.children ?? []).forEach((item, k) => setProps(item, { id: refId(start + k) }));
    });

    linkNotes(top);

    const legal = top.findIndex((n) => n.type === "heading" && n.depth === 2 && LEGAL_HEADING.test(textOf(n).trim()));
    if (legal >= 0) {
      const section: MdNode = { type: "paperLegal", children: top.slice(legal), data: { hName: "section", hProperties: { className: ["paper-legal"] } } };
      tree.children = [...top.slice(0, legal), section];
    }
  };
}
