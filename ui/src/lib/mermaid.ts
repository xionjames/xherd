// Diagrams in agent documents: a ```mermaid block (rendered by marked as
// <pre><code class="language-mermaid">) is drawn as SVG. The source is agent
// text, so untrusted (spec §13): Mermaid runs in its `strict` security level
// with plain SVG labels, its output is sanitised again with DOMPurify's SVG
// profile, and any CSS url() other than an in-document `#marker` reference is
// dropped. Mermaid is loaded only when a document has a diagram.
import DOMPurify from 'dompurify';

type Mermaid = typeof import('mermaid').default;
let loading: Promise<Mermaid> | null = null;
let seq = 0;

/**
 * Colours and font from the app's tokens (`v` reads one), so diagrams follow
 * the theme. `darkMode` tells Mermaid which theme this is; its derived colours
 * depend on it. The ER attribute rows are set from tokens (Mermaid would
 * derive near-white rows under the light text of the dark theme).
 */
export function themeVariables(v: (token: string) => string, dark: boolean): Record<string, unknown> {
  return {
    darkMode: dark,
    rowOdd: v('--pen'),
    rowEven: v('--pen-2'),
    fontFamily: v('--sans'),
    fontSize: '14px',
    background: v('--pen'),
    primaryColor: v('--pen-2'),
    primaryTextColor: v('--ink'),
    primaryBorderColor: v('--fence-strong'),
    secondaryColor: v('--accent-wash'),
    tertiaryColor: v('--well'),
    lineColor: v('--ink-3'),
    textColor: v('--ink'),
    noteBkgColor: v('--accent-wash'),
    noteTextColor: v('--ink'),
    noteBorderColor: v('--fence-strong'),
    actorBkg: v('--pen-2'),
    actorBorder: v('--fence-strong'),
    actorTextColor: v('--ink'),
    signalColor: v('--ink-2'),
    signalTextColor: v('--ink'),
    labelBoxBkgColor: v('--pen-2'),
    labelTextColor: v('--ink'),
  };
}

async function load(): Promise<Mermaid> {
  loading ??= import('mermaid').then((m) => m.default);
  const mermaid = await loading;
  const { isDark } = await import('./theme.svelte');
  const css = getComputedStyle(document.documentElement);
  const token = (name: string) => css.getPropertyValue(name).trim();
  mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', htmlLabels: false, theme: 'base', themeVariables: themeVariables(token, isDark()) });
  return mermaid;
}

function clean(svg: string): string {
  const safe = DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true }, ADD_TAGS: ['style'] });
  return safe.replace(/url\((?!\s*['"]?#)[^)]*\)/gi, 'none');
}

const SKIP_LINE = /^\s*(%%|classDef\b|class\b|style\b|linkStyle\b|click\b|subgraph\b|direction\b|flowchart\b|graph\b)/;
// Node shape openers (longest first) and their closers, as regex source.
const SHAPES: [string, string][] = [
  ['\\(\\(\\(', '\\)\\)\\)'], ['\\[\\[', '\\]\\]'], ['\\[\\(', '\\)\\]'], ['\\[/', '[/\\\\]\\]'], ['\\[\\\\', '[/\\\\]\\]'],
  ['\\(\\(', '\\)\\)'], ['\\(\\[', '\\]\\)'], ['\\{\\{', '\\}\\}'], ['\\[', '\\]'], ['\\(', '\\)'], ['\\{', '\\}'],
];
const NODE = new RegExp(
  SHAPES.map(([open, close]) => `(?<![\\w"])([A-Za-z0-9_]+)(${open})\\s*("[^"]*"|.*?)\\s*(${close})(?=\\s|;|$|&|-|=|~|:)`).join('|'),
  'g',
);

const quote = (label: string) => (/^".*"$/.test(label) ? label : `"${label.replaceAll('"', '#quot;')}"`);

/**
 * Puts double quotes around the labels of a flowchart's nodes and edges, so
 * `{ } ( ) [ ]` or a leading `@` in them are text, not syntax (#226). Other
 * diagram types and already quoted labels are returned as they are.
 */
export function quoteLabels(src: string): string {
  if (!/^\s*(?:%%.*\n\s*)*(flowchart|graph)\b/.test(src)) return src;
  return src
    .split('\n')
    .map((line) => {
      if (SKIP_LINE.test(line)) return line;
      const edges = line.replace(/(?<=[-=>])\|([^|\n]*)\|/g, (_m, label: string) => `|${quote(label.trim())}|`);
      return edges.replace(NODE, (...m: string[]) => {
        // One alternative of NODE matched: its four groups sit at 1+4k.
        const k = SHAPES.map((_s, i) => 1 + 4 * i).find((i) => m[i] !== undefined)!;
        return `${m[k]}${m[k + 1]}${quote(m[k + 2])}${m[k + 3]}`;
      });
    })
    .join('\n');
}

/**
 * Draws every Mermaid block inside `root`, inside its own `<pre>` (the node
 * the page rendered, so it goes away with the document). A drawn diagram
 * keeps its source in `data-src` and is drawn again (for a theme change).
 * A flowchart that fails is tried once more with its labels quoted.
 */
export async function drawDiagrams(root: HTMLElement): Promise<void> {
  for (const code of root.querySelectorAll<HTMLElement>('pre > code.language-mermaid')) {
    const pre = code.parentElement!;
    pre.classList.add('mmd');
    pre.dataset.src = code.textContent ?? '';
  }
  const figs = [...root.querySelectorAll<HTMLElement>('pre.mmd')];
  if (!figs.length) return;
  const mermaid = await load();
  for (const fig of figs) {
    const src = fig.dataset.src ?? '';
    try {
      let svg: string;
      try {
        ({ svg } = await mermaid.render(`mmd-${++seq}`, src));
      } catch (e) {
        const quoted = quoteLabels(src);
        if (quoted === src) throw e;
        ({ svg } = await mermaid.render(`mmd-${++seq}`, quoted));
      }
      fig.innerHTML = clean(svg);
    } catch {
      fig.classList.add('failed');
      fig.replaceChildren(src, Object.assign(document.createElement('span'), { className: 'hint', textContent: 'This diagram could not be drawn.' }));
    }
  }
}
