// The sanitized tree's nodes, and what the serializer (html.ts) and the layout
// measures (layout.ts) both read from them.

const MAX_DEPTH = 128;

/** A node of the backend's sanitized tree (core/src/message/html/tree.rs). */
export interface HtmlNode {
  type: "root" | "element" | "text";
  name?: string;
  attrs?: { name: string; value?: string | null }[];
  children?: HtmlNode[];
  text?: string;
  selfClosing?: boolean;
  raw?: boolean;
}

export function attributeValue(node: HtmlNode | null | undefined, name: string): string {
  const attrs = node?.attrs ?? [];
  for (const attr of attrs) {
    if (attr.name === name) return attr.value === null || attr.value === undefined ? "" : String(attr.value);
  }
  return "";
}

export function hasAttribute(node: HtmlNode, name: string): boolean {
  return (node.attrs ?? []).some((attr) => attr.name === name);
}

// ============================================================== references
//
// src="&#104;ttps://tracker/x.png" is a real https fetch while a check reading
// the raw attribute text sees something that starts with an "&". The named
// references mail actually uses; an unknown one is left as written.
const NAMED_REFERENCES: Record<string, string> = {
  amp: "&", quot: "\"", apos: "'", lt: "<", gt: ">", sol: "/", colon: ":",
  nbsp: " ", ensp: " ", emsp: " ", thinsp: " ",
  mdash: "—", ndash: "–", hellip: "…", bull: "•",
  lsquo: "‘", rsquo: "’", ldquo: "“", rdquo: "”",
  middot: "·", copy: "©", reg: "®", trade: "™",
  deg: "°", times: "×", laquo: "«", raquo: "»",
  euro: "€", pound: "£", yen: "¥", cent: "¢", sect: "§",
};

export function decodeReferences(text: unknown): string {
  return String(text ?? "").replace(/&(#[0-9]+|#[xX][0-9a-fA-F]+|[a-zA-Z]+);?/g, (match, body: string) => {
    if (body.charAt(0) !== "#") {
      const named = NAMED_REFERENCES[body.toLowerCase()];
      return named === undefined ? match : named;
    }
    const code = body.charAt(1) === "x" || body.charAt(1) === "X"
      ? parseInt(body.substring(2), 16)
      : parseInt(body.substring(1), 10);
    if (!isFinite(code) || code < 0 || code > 0x10ffff) return match;
    return String.fromCodePoint(code);
  });
}

const ROW_GROUPS: Record<string, true> = { thead: true, tbody: true, tfoot: true };
export function nameOf(node: HtmlNode): string {
  return node.type === "element" ? String(node.name ?? "").toLowerCase() : "";
}

/** The table's own rows: not those of a table nested in a cell. */
export function ownRows(table: HtmlNode): HtmlNode[] {
  const rows: HtmlNode[] = [];
  for (const child of table.children ?? []) {
    const name = nameOf(child);
    if (name === "tr") rows.push(child);
    else if (ROW_GROUPS[name]) for (const row of child.children ?? []) if (nameOf(row) === "tr") rows.push(row);
  }
  return rows;
}

export function cellsOf(row: HtmlNode): HtmlNode[] {
  return (row.children ?? []).filter((c) => nameOf(c) === "td" || nameOf(c) === "th");
}

export function textOf(node: HtmlNode, depth = 0): string {
  if (depth > MAX_DEPTH) return "";
  if (node.type === "text") return node.raw ? "" : String(node.text ?? "");
  return (node.children ?? []).map((c) => textOf(c, depth + 1)).join("");
}

export function styleValue(node: HtmlNode, property: string): string {
  const style = decodeReferences(attributeValue(node, "style"));
  let found = "";
  for (const declaration of style.split(";")) {
    const at = declaration.indexOf(":");
    if (at < 0) continue;
    if (declaration.substring(0, at).trim().toLowerCase() === property) found = declaration.substring(at + 1).trim();
  }
  return found;
}

export function pixels(value: string, limit: number): number {
  const m = /^(\d{1,4}(?:\.\d+)?)(?:px)?$/i.exec(value.trim());
  return m ? Math.min(limit, Math.round(Number(m[1]))) : 0;
}

/** Whitespace alone: what sits between two elements side by side. */
export function isBlankText(node: HtmlNode): boolean {
  return node.type === "text" && decodeReferences(node.text).trim() === "";
}
