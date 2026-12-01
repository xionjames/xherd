// @vitest-environment jsdom
// #226: a flowchart whose unquoted labels hold `{ } ( ) [ ]` or start an edge
// label with `@` does not parse. `mermaid.render` needs CSS APIs jsdom lacks,
// so this checks `mermaid.parse`.
import { describe, expect, it } from 'vitest';
import mermaid from 'mermaid';
import * as mod from './mermaid';

// Read through the namespace so the file compiles before `quoteLabels` exists.
const quoteLabels = (src: string): string => (mod as { quoteLabels?: (s: string) => string }).quoteLabels?.(src) ?? src;

const PATH = 'flowchart LR\n  C --> W[/ws/chat/{id}/] --> UI[Chat view]';
const EDGE = 'flowchart LR\n  D -->|@Async, lock ai:diag| E';
const CALL = 'flowchart TD\n  A --> D[run(x)]';

const parses = (src: string) => mermaid.parse(src).then(() => true, () => false);

describe('flowchart labels with special characters (#226)', () => {
  it.each([
    ['a path with braces', PATH],
    ['an edge label starting with @', EDGE],
    ['a call with parentheses', CALL],
  ])('draws %s once its labels are quoted', async (_name, src) => {
    expect(await parses(src)).toBe(false);
    expect(await parses(quoteLabels(src))).toBe(true);
  });

  it('keeps the label text', () => {
    expect(quoteLabels(PATH)).toContain('W[/"ws/chat/{id}"/]');
    expect(quoteLabels(EDGE)).toContain('|"@Async, lock ai:diag"|');
    expect(quoteLabels(CALL)).toContain('D["run(x)"]');
  });

  it('turns an inner double quote into #quot;', () => {
    expect(quoteLabels('flowchart LR\n  A[say "hi"] --> B')).toContain('A["say #quot;hi#quot;"]');
  });

  it('leaves quoted labels and other diagram types as they are', () => {
    const quoted = 'flowchart LR\n  A["run(x)"] -->|"@x"| B';
    const seq = 'sequenceDiagram\n  A->>B: call(x) {id}';
    expect(quoteLabels(quoted)).toBe(quoted);
    expect(quoteLabels(seq)).toBe(seq);
  });
});
