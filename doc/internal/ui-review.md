# UI review: findings and standards

Reviewed on the demo server (`node scripts/demo/server.mjs 4811`, mock data, 17 jobs, 6 agents) in dark theme at 1440×900 and 390×844 (real 390px viewport). Every route was visited: Inbox, Jobs, a job at a docs gate / running / PR / review, Board, Team (Agents, an agent, Flows, Skills), TODOs, Time, Usage, Settings, New job, Welcome, Setup. Before/after shots: `test_plans/ui-shots/{before,after}` (open `compare.html`).

**Verdict:** the system is sound — one nav, one set of components (`PageHead`, `Panel`, `Seg`, `Callout`…), tokens in `app.css`, a clear colour rule (cobalt = action, ember = needs a human), and mobile folds correctly with no horizontal overflow. No refactor is needed. What follows are drift items and the standards that keep them from coming back.

## Findings

Done = fixed on branch `ui-polish-standards`. Open = proposal, not done.

| # | Finding | Where | Status |
|---|---|---|---|
| F1 | `--ink-4` text fails WCAG AA: 2.98:1 (dark) and 2.9:1 (light) on `--pen`/`--pen-2`. Hits the upcoming stage pills and their agent initials (Jobs list, Inbox, New job preview) and placeholders. AGENTS.md says all pairs pass AA. | `app.css` tokens, `.stp`, `.stc i` | Done: `--ink-4` now 4.6–5.4:1 on page/panel/well; upcoming pills use `--ink-3` (5.3–5.4:1 on `--pen-2`) |
| F2 | The "needs you" hand is drawn three ways: the `handSolid` SVG (band, stepper, callout), the ✋ emoji (Board, Team cards, Flows, New job, status pill, flow preview) and the emoji in text badges. The emoji changes shape per OS and ignores the `--gate` colour. | 7 files | Done for all rendered markup. Open: the ✋ in job tab badges (`Job.svelte` `n:`), commit glyphs (`Commits.svelte`) and `<option>` text (`Documents.svelte`) are strings, so they need an icon-or-text badge API |
| F3 | A stray `\|` sits alone on a line in the job header ("Override for this job") whenever the control group wraps under the meta line (desktop at normal widths, mobile always). | `.hctl::before` | Done: removed; gap does the separating |
| F4 | Native `<select>`s keep the OS arrow and look different from the inputs, `Seg` and buttons beside them (Board, Time, Flows, agent form). | `app.css` `.x select` | Done: one chevron drawn from `--ink-3` |
| F5 | Bare empty state: a sentence floating under a heading (Time "Per day", similar on Usage). | `.empty` | Done for `.stack > .empty` (dashed box). Open: give `.empty` an optional title and a next step ("Start a job") |
| F6 | Two page caps in use: `mid` 1120px (Time, Usage, TODOs, Agent) and full width (Jobs, Board, Team, Settings). AGENTS.md says data pages use the full width, yet Time and Usage are data pages. | `PageHead width="mid"` | Open: decide. I would keep `mid` for Time/Usage (charts read badly at 1400px) and change the AGENTS.md wording instead |
| F7 | Page-head height varies from 124px to 175px because some pages have a one-line sub and some two, and tabs add a row. The content start jumps when you move between nav items. | `.phead` | Done: `sub` is one line on wide screens (ellipsis, full text in `title`) |
| F8 | The job page stacks band + header + override row + stepper before any content: about 420px of 900 at a gate. On mobile the first screen has no document. | `Job.svelte` | Done: "Override for this job…" moved into the `…` menu, status pill beside the name, tighter padding and stepper (−64px at a gate). Open: collapse the meta line on mobile |
| F9 | Native checkboxes on Board filters next to custom `Seg` controls. Accent-coloured but 16px squares of a different weight. | `Board.svelte` | Done: filters are toggle chips (checked = wash + border + tick) |
| F10 | Truncated or cropped strips give no hint that they scroll: the global nav on mobile ("Usa…") and the flow strip in Flows (the last card is cut). | `.gnav`, `.flw` | Open: edge fade mask on `overflow-x` strips |
| F11 | Light theme was not reviewed in the shots (headless Chrome follows the system, which is dark). Token contrast was computed for both themes. | — | Open: re-shoot with `data-theme="light"` |

Demo-only, not UI bugs: the "Reconnecting to the daemon…" toast (the mock has no websocket); empty Time data; the empty "Pause timeout" field.

## Standards (proposed for `doc/dev/development.md` → UI)

1. **Text colour tokens.** `--ink` body, `--ink-2` secondary, `--ink-3` muted (the floor for any text), `--ink-4` placeholders and non-text marks only, never on `--pen-2`. Any new pair gets a contrast number in the PR; AA is 4.5:1 for text under 18px.
2. **One mark for "needs a human".** `<Icon name="handSolid" solid />` in `--gate` colour. No emoji anywhere in markup. If a string must carry it (option text, a badge), use the word "needs you", not a glyph.
3. **No native chrome in a page.** Selects, checkboxes and radios get their look from `.x` rules; a new control type goes in `app.css` first.
4. **Page shell.** `PageHead` + `.stack` (`mid`/`narrow`) or `.body`. Width by content: `narrow` forms, `mid` charts and lists, full for tables and boards. Write the rule per page in the table below and keep AGENTS.md the same.
5. **Header rhythm.** One-line `sub` at most; tabs below the sub; actions top right in `.pa`.
6. **Empty and loading.** Every list has an `.empty` that says what the list is, and, when the user can fix it, the button that fixes it. Loading is a quiet line, never a spinner over content.
7. **Separators and dividers** are borders or gaps, never characters (`|`, `·` only inside running text).
8. **Scrolling strips** (`overflow-x`) get an edge fade so the cut-off is visible.
9. **Mobile first screen.** At 390px the first screen of a job must show the decision (band) and the start of the content; secondary controls go behind a menu.
10. **Review loop.** `node scripts/demo/server.mjs 4811`, then a headless-Chrome screenshot loop (see "Method") before and after any visual change.

| Page | Cap |
|---|---|
| Jobs, Board, Team, Settings, Inbox | full |
| Time, Usage, TODOs, Agent | `mid` |
| New job, Welcome | `narrow` |

## Method

Headless Chrome (`--headless=new --window-size=1440,900 --virtual-time-budget=6000 --screenshot`) against `http://127.0.0.1:4811/#<route>`. Mobile: a one-line HTML page holding a 390×844 iframe (headless Chrome will not go below about 500px wide; a plain window shot there is cropped, not overflowing). Contrast: WCAG relative luminance on the token values.

## Layout pass (second round)

- Job page: header 64px shorter at a gate; no more third row for the override button.
- Jobs: the "Group by" switch moved from a floating row into the table's own toolbar (with the job count and "Show all"); removes a 50px empty band.
- Board: filters are toggle chips.
- Inbox: on wide screens the list scrolls on its own and both panes stay in view.
- Page heads: one-line subtitles, so the content starts at the same height on every page.
- Left for later: Inbox copy says "coral" but the colour is ember orange; Settings and Team were reviewed and left as they are.

## Third pass

- Permission asks on a phone: Allow, Always allow and Deny are one full-width, 44px row each (`WaitingCard`). The Inbox phone card styled every `.row` as a three-column grid, which is what squeezed the buttons.
- Settings: inside a panel, fields flow into columns of at least 320px (one, two or three across by width). Rows, callouts and tables, and long fields (textareas, paths), span the full width. Toggles sort after the fields, one per row. The notification kinds are a 4-column checklist. Scoped to `.aview .secs`, so other pages' forms are untouched.
- Not done: putting small panels side by side (a 2-column masonry of cards). It packs more but moves the save bar and the restart callout around; say if you want it.
