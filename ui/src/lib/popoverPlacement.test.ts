// @ts-expect-error The UI has no Node types; vitest runs on Node.
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

// The `.pop` menus open just below their button, on a phone too. The test
// runner has no layout engine, so these check the style rules, not pixels.
const sources = import.meta.glob(['../components/{Bell,OpenMenu}.svelte', '../pages/Job.svelte'], {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

const PHONE = '@media (max-width: 560px)';

/** The declarations `selector` gets from the rules of `css` under `media` ('' = outside any at-rule). */
function declarations(css: string, selector: string, media: string): Record<string, string> {
  const found: Record<string, string> = {};
  const open: string[] = [];
  let text = '';
  for (const char of css.replace(/\/\*[\s\S]*?\*\//g, '')) {
    if (char === '{') {
      open.push(text.trim());
      text = '';
    } else if (char === '}') {
      const rule = open.pop() ?? '';
      if (open.join(' ') === media && rule.split(',').some((s) => s.trim() === selector)) {
        for (const line of text.split(';')) {
          const [name, ...value] = line.split(':');
          if (value.length) found[name.trim()] = value.join(':').trim();
        }
      }
      text = '';
    } else {
      text += char;
    }
  }
  return found;
}

describe('popover menus on a phone', () => {
  // Read from disk (vitest runs in `ui/`): vitest empties imported stylesheets, `?raw` too.
  const css: string = readFileSync('src/app.css', 'utf8');

  it('keeps the menu at its place below the button instead of fixing it to the bottom', () => {
    const phone = declarations(css, '.pop', PHONE);
    expect(phone.position ?? 'absolute').toBe('absolute');
    expect({ top: phone.top, bottom: phone.bottom }).toEqual({ top: 'auto', bottom: 'auto' });
  });

  it("lets the menu span the screen: the button's wrapper is not the positioning box", () => {
    expect(declarations(css, '.anchor', '').position).toBe('relative');
    expect(declarations(css, '.anchor', PHONE).position).toBe('static');
  });

  it.each(['../components/Bell.svelte', '../components/OpenMenu.svelte', '../pages/Job.svelte'])(
    '%s wraps its menu in the shared anchor, with no position of its own',
    (file) => {
      const [markup, style = ''] = sources[file].split('<style>');
      const before = markup.slice(0, markup.indexOf('<div class="pop"'));
      const classes = [...before.matchAll(/<div class="([^"]*)"/g)].at(-1)?.[1].split(' ') ?? [];
      expect(classes).toContain('anchor');
      for (const name of classes) {
        expect(declarations(style.replace('</style>', ''), `.${name}`, '').position).toBeUndefined();
      }
    },
  );
});
