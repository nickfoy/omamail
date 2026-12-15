// What Original needs to know before it can lay a message out as its sender
// did: how large each text is against the message's own body text, and how
// wide the columns of a row are. A browser finds both while it draws;
// `toHtml` writes the answer as checked numbers, and Body turns the columns
// into widths once it knows the room there is (`columnWidths`).
import { attributeValue, cellsOf, decodeReferences, type HtmlNode, nameOf, ownRows, pixels, styleValue } from "./tree";

const MAX_DEPTH = 128;

// ================================================================ type size

const DEFAULT_PX = 16;
/** Below this a size is a spacer's, or a container's whose texts set their own. */
const SMALLEST_PX = 6;
/** The sizes `<font size>` names, from 1. */
const FONT_SIZES = [10, 13, 16, 18, 24, 32, 48];
const SIZE_WORDS: Record<string, number> = {
  "xx-small": 9, "x-small": 10, small: 13, medium: 16, large: 18, "x-large": 24, "xx-large": 32,
};
/** A browser's own heading sizes, in em. */
const HEADING_EM: Record<string, number> = { h1: 2, h2: 1.5, h3: 1.17, h4: 1, h5: 0.83, h6: 0.67 };
/** Small print against the body: still read without leaning in. */
const SMALLEST_RATIO = 0.8;
const LARGEST_RATIO = 2.2;

const BLOCKS: Record<string, true> = {
  p: true, div: true, h1: true, h2: true, h3: true, h4: true, h5: true, h6: true, ul: true, ol: true, li: true, dl: true, dt: true, dd: true,
  table: true, thead: true, tbody: true, tfoot: true, tr: true, td: true, th: true, caption: true, blockquote: true, pre: true, hr: true,
  section: true, article: true, header: true, footer: true, main: true, aside: true, nav: true, figure: true, figcaption: true,
  center: true, address: true, details: true, summary: true, body: true,
};

export interface TypeScale {
  /** The element's text size against the message's body text: 1 is the body's. */
  ratio(node: HtmlNode): number;
  /** The size a block's own text is drawn at, or null when it has none of its own. */
  ofBlock(node: HtmlNode): number | null;
}

function ownPx(node: HtmlNode, around: number): number {
  const value = styleValue(node, "font-size").toLowerCase().replace(/\s*!important$/, "");
  const m = /^(\d{1,3}(?:\.\d+)?|\.\d+)(px|pt|em|rem|%)?$/.exec(value);
  if (m) {
    const n = Number(m[1]);
    if (m[2] === "pt") return (n * 4) / 3;
    if (m[2] === "em") return n * around;
    if (m[2] === "rem") return n * DEFAULT_PX;
    if (m[2] === "%") return (n / 100) * around;
    if (m[2] === "px" || n === 0) return n;
  }
  if (SIZE_WORDS[value] !== undefined) return SIZE_WORDS[value];
  const name = nameOf(node);
  if (name === "font") {
    const size = /^[1-7]$/.exec(attributeValue(node, "size").trim());
    if (size) return FONT_SIZES[Number(size[0]) - 1];
  }
  return HEADING_EM[name] !== undefined ? HEADING_EM[name] * around : around;
}

function saysSize(node: HtmlNode): boolean {
  return styleValue(node, "font-size") !== "" || (nameOf(node) === "font" && attributeValue(node, "size") !== "");
}

/**
 * The sizes of a message's texts against its own commonest one. Relative,
 * because the body reads at the app's size whatever the sender wrote: a
 * notification all in 11px reads as the body, while a headline over its
 * text, or the small print under it, stays larger or smaller than it.
 */
export function typeScale(tree: HtmlNode): TypeScale {
  const sizes = new Map<HtmlNode, number>();
  const counts = new Map<number, number>();
  // Headings are not the body: their text does not vote.
  const walk = (node: HtmlNode, around: number, depth: number, heading: boolean) => {
    if (depth > MAX_DEPTH) return;
    if (node.type === "text") {
      const length = node.raw || heading ? 0 : decodeReferences(node.text).replace(/\s+/g, " ").trim().length;
      const px = Math.round(around);
      if (length > 0 && px >= SMALLEST_PX) counts.set(px, (counts.get(px) ?? 0) + length);
      return;
    }
    const px = node.type === "element" ? ownPx(node, around) : around;
    sizes.set(node, px);
    const inHeading = heading || HEADING_EM[nameOf(node)] !== undefined;
    for (const child of node.children ?? []) walk(child, px, depth + 1, inHeading);
  };
  walk(tree, DEFAULT_PX, 0, false);
  let body = DEFAULT_PX;
  let most = 0;
  for (const [px, count] of counts) {
    if (count > most) {
      most = count;
      body = px;
    }
  }
  const ratio = (node: HtmlNode): number => {
    const px = sizes.get(node) ?? body;
    if (px < SMALLEST_PX) return 1;
    const r = px / body;
    // 14 beside 16 is the same text to a reader: only a clear difference shows.
    if (r > 0.86 && r < 1.15) return 1;
    return Math.round(Math.max(SMALLEST_RATIO, Math.min(LARGEST_RATIO, r)) * 100) / 100;
  };
  const ofBlock = (node: HtmlNode): number | null => {
    const list = nameOf(node) === "ul" || nameOf(node) === "ol";
    const lengths = new Map<number, number>();
    let said = saysSize(node);
    const collect = (parent: HtmlNode, depth: number) => {
      if (depth > MAX_DEPTH) return;
      for (const child of parent.children ?? []) {
        if (child.type === "text") {
          const length = child.raw ? 0 : decodeReferences(child.text).trim().length;
          if (length > 0) lengths.set(ratio(parent), (lengths.get(ratio(parent)) ?? 0) + length);
          continue;
        }
        const name = nameOf(child);
        if (BLOCKS[name] && !(list && (name === "li" || name === "p"))) continue;
        said = said || saysSize(child);
        collect(child, depth + 1);
      }
    };
    collect(node, 0);
    // A heading the sender gave no size keeps the app's own heading sizes.
    if (lengths.size === 0 || (HEADING_EM[nameOf(node)] !== undefined && !said)) return null;
    // One size a block, the one most of its text is in.
    return [...lengths].reduce((best, next) => (next[1] > best[1] ? next : best))[0];
  };
  return { ratio, ofBlock };
}

// ================================================================== columns

/** One column of a row: how narrow and wide its content goes, and what the sender asked for. */
export interface ColumnSpec {
  /** Points at the body's size: its longest word, and all of it on one line. */
  min: number;
  max: number;
  /** The sender's width: points, or a share of the row; 0 when not given. */
  px: number;
  percent: number;
}

/** An average character, and a full-width one, at the body's 15 points. */
const CHARACTER = 8.2;
const WIDE_CHARACTER = 15;
/** A longer word (an address, a code) breaks rather than holding its column open. */
const LONGEST_WORD = 20;
/** A column of words is never squeezed under this while it has more to say. */
const NARROWEST_TEXT = 72;
const NARROWEST_IMAGE = 64;
/** A picture that does not say its width. */
const UNSIZED_IMAGE = 120;
const WIDEST = 4096;

function isWide(code: number): boolean {
  return (code >= 0x1100 && code <= 0x115f) || (code >= 0x2e80 && code <= 0xd7a3) || (code >= 0xf900 && code <= 0xfaff) || (code >= 0xfe30 && code <= 0xff60) || code >= 0x1f300;
}

function sidePadding(node: HtmlNode): number {
  const all = styleValue(node, "padding").split(/\s+/).filter((p) => p !== "");
  const side = (name: string, at: number) => {
    const own = styleValue(node, "padding-" + name);
    return pixels(own !== "" ? own : (all[at] ?? all[1] ?? all[0] ?? ""), 48);
  };
  return side("left", 3) + side("right", 1);
}

interface Extent {
  min: number;
  max: number;
}

/** How narrow and how wide a node's content can go, as a browser measures a cell. */
function extentOf(node: HtmlNode, scale: TypeScale, depth = 0): Extent {
  const out: Extent = { min: 0, max: 0 };
  let line = 0;
  const flush = () => {
    out.max = Math.max(out.max, line);
    line = 0;
  };
  const block = (extent: Extent) => {
    flush();
    out.min = Math.max(out.min, extent.min);
    out.max = Math.max(out.max, extent.max);
  };
  const walk = (parent: HtmlNode, level: number) => {
    if (level > MAX_DEPTH) return;
    for (const child of parent.children ?? []) {
      if (child.type === "text") {
        const size = scale.ratio(parent);
        const text = child.raw ? "" : decodeReferences(child.text).replace(/[ \t\r\n\f]+/g, " ");
        let word = 0;
        let letters = 0;
        for (const character of text) {
          const wide = isWide(character.codePointAt(0) ?? 0);
          const width = (wide ? WIDE_CHARACTER : CHARACTER) * size;
          line += width;
          if (character === " " || wide) word = letters = 0;
          if (character !== " " && ++letters <= LONGEST_WORD) word += width;
          out.min = Math.max(out.min, word);
        }
        continue;
      }
      const name = nameOf(child);
      if (name === "br") flush();
      else if (name === "img") {
        const width = pixels(attributeValue(child, "width"), WIDEST) || UNSIZED_IMAGE;
        line += width;
        out.min = Math.max(out.min, Math.min(width, NARROWEST_IMAGE));
      } else if (name === "table") {
        const own = tableExtent(child, scale, level + 1);
        block({ min: own.min, max: Math.max(own.max, pixels(styleValue(child, "width") || attributeValue(child, "width"), WIDEST)) });
      } else {
        const breaks = BLOCKS[name] === true && !/^inline/i.test(styleValue(child, "display"));
        const padding = sidePadding(child);
        if (breaks) {
          const inner = extentOf(child, scale, level + 1);
          block({ min: inner.min + padding, max: inner.max + padding });
        } else {
          line += padding;
          walk(child, level + 1);
        }
      }
    }
  };
  walk(node, depth);
  flush();
  return out;
}

function tableExtent(table: HtmlNode, scale: TypeScale, depth: number): Extent {
  const out: Extent = { min: 0, max: 0 };
  if (depth > MAX_DEPTH) return out;
  for (const row of ownRows(table)) {
    let min = 0;
    let max = 0;
    for (const cell of cellsOf(row)) {
      const own = extentOf(cell, scale, depth + 2);
      const padding = sidePadding(cell);
      min += own.min + padding;
      max += own.max + padding;
    }
    out.min = Math.max(out.min, min);
    out.max = Math.max(out.max, max);
  }
  return out;
}

function percentOf(value: string): number {
  const m = /^(\d{1,3}(?:\.\d+)?)%$/.exec(value.trim());
  return m ? Math.min(100, Number(m[1])) : 0;
}

/** The columns of rows with as many cells each, sized together so they line up. */
export function columnSpecs(rows: HtmlNode[][], scale: TypeScale): ColumnSpec[] {
  const columns: ColumnSpec[] = (rows[0] ?? []).map(() => ({ min: 0, max: 0, px: 0, percent: 0 }));
  for (const row of rows) {
    row.forEach((cell, i) => {
      const column = columns[i];
      const own = extentOf(cell, scale);
      const padding = sidePadding(cell);
      const text = own.max > NARROWEST_TEXT ? Math.max(own.min, NARROWEST_TEXT) : own.min;
      column.min = Math.max(column.min, Math.ceil(text + padding));
      column.max = Math.max(column.max, Math.ceil(own.max + padding));
      const width = styleValue(cell, "width") || attributeValue(cell, "width");
      column.percent = Math.max(column.percent, percentOf(width));
      column.px = Math.max(column.px, pixels(width, WIDEST));
    });
  }
  return columns;
}

/**
 * A block the sender put beside others with `display`: its column, or null
 * when it takes a line of its own. MJML says the desktop width in a class
 * (`mj-column-per-50`) over an inline `width:100%` meant for phones.
 */
export function inlineColumn(node: HtmlNode, scale: TypeScale): ColumnSpec | null {
  if (!/^(inline-block|inline-table|table-cell)\b/i.test(styleValue(node, "display"))) return null;
  const spec = columnSpecs([[node]], scale)[0];
  const share = /(?:^|\s)mj-column-per-(\d{1,3})(?:-(\d{1,3}))?(?:\s|$)/.exec(attributeValue(node, "class"));
  if (share) spec.percent = Math.min(100, Number(share[1] + "." + (share[2] ?? "0")));
  if (spec.percent >= 100) return null;
  if (spec.percent > 0) spec.px = 0;
  else if (spec.px === 0) spec.px = pixels(styleValue(node, "max-width"), WIDEST);
  return spec;
}

/** The columns as an attribute: four numbers each, as `parseColumns` reads them. */
export function columnsAttribute(columns: ColumnSpec[]): string {
  return columns.map((c) => [c.min, c.max, c.px, c.percent].join(" ")).join(",");
}

export function parseColumns(value: string | undefined): ColumnSpec[] {
  return String(value ?? "").split(",").filter((part) => part !== "").map((part) => {
    const [min = 0, max = 0, px = 0, percent = 0] = part.split(" ").map((n) => (Number(n) > 0 ? Math.min(WIDEST, Number(n)) : 0));
    return { min, max: Math.max(min, max), px, percent };
  });
}

/**
 * The width of each column in `available` points, as a browser lays a table
 * out: the sender's widths first, the rest shared by what each column holds.
 * `fill` takes all the room; otherwise the row is as wide as its content.
 * `scale` is the body's size against 15 points. Null when the columns do not
 * fit side by side without squeezing words: they are stacked then.
 */
export function columnWidths(columns: ColumnSpec[], available: number, fill: boolean, scale = 1): number[] | null {
  const sum = (values: number[]) => values.reduce((total, v) => total + v, 0);
  const min = columns.map((c) => c.min * scale);
  const max = columns.map((c) => Math.max(c.min, c.max) * scale);
  if (columns.length === 0 || sum(min) > available) return null;
  const shares = columns.some((c) => c.percent > 0);
  const natural = sum(columns.map((c, i) => (c.px > 0 ? Math.max(c.px, min[i]) : max[i])));
  const total = fill || shares ? available : Math.min(available, natural);
  const asked = columns.map((c, i) => {
    if (c.percent > 0) return Math.max(min[i], (c.percent / 100) * total);
    return c.px > 0 ? Math.max(min[i], c.px) : 0;
  });
  const free = columns.map((c) => c.percent === 0 && c.px === 0);
  const freeMin = sum(min.filter((_, i) => free[i]));
  const freeMax = sum(max.filter((_, i) => free[i]));
  let room = total - sum(asked);
  if (room < freeMin) {
    // The sender's widths do not fit: each gives up what it has over its longest word.
    const slack = asked.map((w, i) => (free[i] ? 0 : w - min[i]));
    const give = Math.min(1, (freeMin - room) / Math.max(1, sum(slack)));
    asked.forEach((w, i) => (asked[i] = w - slack[i] * give));
    room = freeMin;
  }
  if (freeMax === 0) {
    // Nothing else to take what is left: the asked widths grow into it.
    const grow = room > 0 && sum(asked) > 0 ? total / sum(asked) : 1;
    return asked.map((w) => w * grow);
  }
  return asked.map((w, i) => {
    if (!free[i]) return w;
    if (room >= freeMax) return max[i] + (room - freeMax) * (max[i] / freeMax);
    return min[i] + (room - freeMin) * ((max[i] - min[i]) / Math.max(1, freeMax - freeMin));
  });
}
