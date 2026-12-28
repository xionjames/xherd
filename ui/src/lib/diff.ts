// Unified diff parsing for the Changes tab, and a small line diff for
// "changed since you approved".

export interface Line {
  kind: 'a' | 'd' | 'c' | 'h';
  old?: number;
  new?: number;
  text: string;
  /** On a hunk header row (or the trailing row after the last hunk): the hidden lines it can reveal. */
  gap?: { id: number; hidden: number | null; up: boolean; down: boolean };
}
export interface FileDiff {
  path: string;
  status: 'added' | 'deleted' | 'modified' | 'renamed' | 'too large';
  /** Git says the contents are binary: no lines, the status is kept. */
  binary?: boolean;
  /** Before a rename. */
  oldPath?: string;
  /** Abbreviated git blob ids of the sides, from the `index` line; absent for a side that does not exist. */
  oldBlob?: string;
  newBlob?: string;
  adds: number;
  dels: number;
  lines: Line[];
  /** Why there is no diff: the daemon's `Not shown: …` line for a file over its size limit. */
  note?: string;
}

/** Lines revealed per click on an expand button. */
export const STEP = 20;

/** First line and length of each side of a hunk header; `null` when `text` is not one.
 *  An empty side (length 0) starts at the line after the one git names. */
export function hunkStart(text: string): { old: number; new: number; oldLen: number; newLen: number } | null {
  const m = text.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
  if (!m) return null;
  const oldLen = m[2] === undefined ? 1 : +m[2];
  const newLen = m[4] === undefined ? 1 : +m[4];
  return { old: +m[1] + (oldLen === 0 ? 1 : 0), new: +m[3] + (newLen === 0 ? 1 : 0), oldLen, newLen };
}

const ESCAPES: Record<string, number> = { a: 7, b: 8, t: 9, n: 10, v: 11, f: 12, r: 13, '"': 34, '\\': 92 };

/** The text of a path git quoted (without its quotes): escapes, with non-ASCII as octal UTF-8 bytes. */
function unquote(s: string): string {
  const bytes: number[] = [];
  const utf8 = new TextEncoder();
  for (const [, octal, esc, plain] of s.matchAll(/\\([0-7]{3})|\\(.)|([^\\]+)/g)) {
    if (octal) bytes.push(parseInt(octal, 8));
    else if (esc) bytes.push(ESCAPES[esc]);
    else bytes.push(...utf8.encode(plain));
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

/** A path as a `rename` line shows it: quoted by git, or as it is. */
const gitPath = (s: string) => (s.startsWith('"') ? unquote(s.slice(1, -1)) : s);

export function parseUnified(diff: string): FileDiff[] {
  const files: FileDiff[] = [];
  let f: FileDiff | null = null;
  let o = 0, n = 0;
  for (const raw of diff.split('\n')) {
    if (raw.startsWith('diff --git ')) {
      // Git quotes each side on its own.
      const m = raw.match(/^diff --git (?:"a\/(?:[^"\\]|\\.)*"|a\/.*) (?:"b\/((?:[^"\\]|\\.)*)"|b\/(.*))$/);
      // Unquoted and not renamed, both sides are the same: that splits a path containing " b/".
      const same = raw.match(/^diff --git a\/(.*) b\/\1$/);
      f = { path: same ? same[1] : m ? (m[1] !== undefined ? unquote(m[1]) : m[2]) : raw.slice(11), status: 'modified', adds: 0, dels: 0, lines: [] };
      files.push(f);
      continue;
    }
    if (!f) continue;
    if (raw.startsWith('new file mode')) f.status = 'added';
    else if (raw.startsWith('deleted file mode')) f.status = 'deleted';
    else if (raw.startsWith('rename from ')) f.oldPath = gitPath(raw.slice(12));
    else if (raw.startsWith('rename to ')) { f.status = 'renamed'; f.path = gitPath(raw.slice(10)); }
    else if (raw.startsWith('Binary files')) f.binary = true;
    else if (raw.startsWith('index ') && f.lines.length === 0) {
      const m = raw.match(/^index ([0-9a-f]+)\.\.([0-9a-f]+)/);
      if (m) {
        if (!/^0+$/.test(m[1])) f.oldBlob = m[1];
        if (!/^0+$/.test(m[2])) f.newBlob = m[2];
      }
    }
    else if (raw.startsWith('Not shown: ')) { f.status = 'too large'; f.note = raw; }
    else if (raw.startsWith('@@')) {
      const m = raw.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
      o = m ? +m[1] : 0;
      n = m ? +m[2] : 0;
      f.lines.push({ kind: 'h', text: raw });
    } else if (raw.startsWith('+++') || raw.startsWith('---') || raw.startsWith('index ')) continue;
    else if (raw.startsWith('+')) { f.adds++; f.lines.push({ kind: 'a', new: n++, text: raw.slice(1) }); }
    else if (raw.startsWith('-')) { f.dels++; f.lines.push({ kind: 'd', old: o++, text: raw.slice(1) }); }
    else if (raw.startsWith(' ')) f.lines.push({ kind: 'c', old: o++, new: n++, text: raw.slice(1) });
  }
  return files;
}

/** A hash of what a file's diff shows, to tell whether it changed (the "Viewed" mark, expansion).
 *  A binary file has no lines, so its blob ids count too. */
export function fingerprint(f: { lines: { kind: string; text: string }[]; binary?: boolean; oldBlob?: string; newBlob?: string }): string {
  let h = 5381;
  for (const l of f.lines) for (const c of l.kind + l.text + '\n') h = ((h * 33) ^ c.charCodeAt(0)) >>> 0;
  if (f.binary) for (const c of `${f.oldBlob ?? ''}..${f.newBlob ?? ''}`) h = ((h * 33) ^ c.charCodeAt(0)) >>> 0;
  return String(h);
}

/** The files whose path contains `q`, ignoring case and surrounding spaces (R16). */
export function filterFiles<T extends { path: string }>(files: T[], q: string): T[] {
  const s = q.trim().toLowerCase();
  return s ? files.filter((f) => f.path.toLowerCase().includes(s)) : files;
}

/** Line diff (LCS) of two texts; context lines kept so the result reads in full. */
export function lineDiff(before: string, after: string): Line[] {
  const a = before.split('\n'), b = after.split('\n');
  if (a.length * b.length > 4_000_000) {
    return [...a.map((t, i) => ({ kind: 'd' as const, old: i + 1, text: t })), ...b.map((t, i) => ({ kind: 'a' as const, new: i + 1, text: t }))];
  }
  const L: number[][] = Array.from({ length: a.length + 1 }, () => new Array(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      L[i][j] = a[i] === b[j] ? L[i + 1][j + 1] + 1 : Math.max(L[i + 1][j], L[i][j + 1]);
  const out: Line[] = [];
  let i = 0, j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) { out.push({ kind: 'c', old: i + 1, new: j + 1, text: a[i] }); i++; j++; }
    else if (i < a.length && (j >= b.length || L[i + 1][j] >= L[i][j + 1])) { out.push({ kind: 'd', old: i + 1, text: a[i] }); i++; }
    else { out.push({ kind: 'a', new: j + 1, text: b[j] }); j++; }
  }
  return out;
}

/** Hidden new-side lines before hunk `id` (index of its header among the file's
 *  hunks), or after the last hunk (`id` = hunk count). `from`/`to` are new line
 *  numbers, inclusive; `to` is null at the end of the file until the source is
 *  known. Inside the gap, old = new + `delta`. */
export interface Gap { id: number; from: number; to: number | null; delta: number }
/** Lines shown at each end of a gap: `down` continues the hunk above, `up` leads into the hunk below. */
export interface Reveal { up: number; down: number }

/** The gaps of a text file's diff; empty ones are left out. */
export function gaps(f: FileDiff): Gap[] {
  const out: Gap[] = [];
  let k = 0, end = 0, delta = 0;
  for (const l of f.lines) {
    if (l.kind !== 'h') continue;
    const h = hunkStart(l.text);
    if (!h) continue;
    if (h.new - 1 >= end + 1) out.push({ id: k, from: end + 1, to: h.new - 1, delta: h.old - h.new });
    end = h.new + h.newLen - 1;
    delta = h.old + h.oldLen - (h.new + h.newLen);
    k++;
  }
  if (k > 0) out.push({ id: k, from: end + 1, to: null, delta });
  return out;
}

/** The text's lines; a final newline does not start another line. */
export function sourceLines(text: string): string[] {
  const a = text.split('\n');
  if (a[a.length - 1] === '') a.pop();
  return a;
}

/** Whether `src` is the file the diff was made against: every context and added line is in place. */
export function matches(f: FileDiff, src: string[]): boolean {
  return f.lines.every((l) => (l.kind !== 'c' && l.kind !== 'a') || (l.new !== undefined && src[l.new - 1] === l.text));
}

/** The file's lines with the revealed ones merged in as context. Without `src`
 *  nothing is revealed, only the controls (`gap`) are set. */
export function expand(f: FileDiff, src: string[] | null, reveal: Record<number, Reveal>): Line[] {
  const byId = new Map(gaps(f).map((g) => [g.id, g]));
  const rows = (g: Gap, a: number, b: number): Line[] => {
    const r: Line[] = [];
    for (let n = a; n <= b; n++) r.push({ kind: 'c', old: n + g.delta, new: n, text: src![n - 1] });
    return r;
  };
  const out: Line[] = [];
  let k = 0;
  for (const l of f.lines) {
    if (l.kind !== 'h') { out.push(l); continue; }
    const g = byId.get(k);
    if (g) {
      const size = g.to! - g.from + 1;
      const r = reveal[k];
      const down = src && k > 0 ? Math.min(r?.down ?? 0, size) : 0;
      const up = src ? Math.min(r?.up ?? 0, size - down) : 0;
      const hidden = size - down - up;
      out.push(...rows(g, g.from, g.from + down - 1));
      if (hidden > 0) {
        out.push({ ...l, gap: { id: k, hidden, up: true, down: k > 0 } });
        out.push(...rows(g, g.to! - up + 1, g.to!));
      } else {
        out.push(...rows(g, g.from + down, g.to!));
      }
    } else out.push(l);
    k++;
  }
  const g = byId.get(k);
  if (g) {
    const size = src ? Math.max(0, src.length - g.from + 1) : null;
    const down = size === null ? 0 : Math.min(reveal[k]?.down ?? 0, size);
    out.push(...rows(g, g.from, g.from + down - 1));
    const hidden = size === null ? null : size - down;
    if (hidden === null || hidden > 0) out.push({ kind: 'h', text: '', gap: { id: k, hidden, up: false, down: true } });
  }
  return out;
}

/** `lineDiff` cut into hunks with `context` unchanged lines around each change, for `expand`. */
export function hunkDiff(before: string, after: string, context = 3): FileDiff {
  const trim = (s: string) => s.replace(/\n$/, '');
  let all = lineDiff(trim(before), trim(after));
  // A new file has no old lines, not one empty line.
  if (!before) all = all.filter((l) => l.kind !== 'd');
  const changed = all.flatMap((l, i) => (l.kind === 'c' ? [] : [i]));
  const spans: [number, number][] = [];
  for (const i of changed) {
    const last = spans[spans.length - 1];
    if (last && i - context <= last[1]) last[1] = i + context + 1;
    else spans.push([Math.max(0, i - context), i + context + 1]);
  }
  const lines: Line[] = [];
  let o = 0, n = 0, at = 0;
  for (const [from, to] of spans) {
    for (; at < from; at++) { o++; n++; }
    const hunk = all.slice(from, to);
    const olds = hunk.filter((l) => l.kind !== 'a').length;
    const news = hunk.filter((l) => l.kind !== 'd').length;
    // As git does, an empty side names the line before the hunk.
    lines.push({ kind: 'h', text: `@@ -${olds ? o + 1 : o},${olds} +${news ? n + 1 : n},${news} @@` }, ...hunk);
    o += olds;
    n += news;
    at += hunk.length;
  }
  return { path: '', status: 'modified', adds: all.filter((l) => l.kind === 'a').length, dels: all.filter((l) => l.kind === 'd').length, lines };
}
