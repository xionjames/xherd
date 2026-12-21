// Mock documents, diff and terminal text for the demo server (scripts/demo/server.mjs).
export const spec = `---
stage: spec
---
# Invoice PDFs

## Problem
Customers ask for a PDF copy of every invoice. Today they can only read it on screen, so finance teams screenshot it.

## Requirements
1. **R1.** Every invoice page has a *Download PDF* button.
2. **R2.** The PDF shows the invoice number, the issue date, the line items, the tax and the total, in the customer's currency.
3. **R3.** A PDF is generated on first request and cached until the invoice changes.
4. **R4.** A customer can only download their own invoices.

## Acceptance
| Requirement | How it is checked |
|---|---|
| R1 | UI test: the button is on the page and downloads a file |
| R2 | Unit test: the template renders every field for a multi-currency invoice |
| R3 | Integration test: two requests, one render; an edit clears the cache |
| R4 | Integration test: another customer's invoice returns 404 |

## Out of scope
- Email delivery of the PDF.
- Custom templates per customer.

## Open questions
- Should the PDF carry the company logo, or only text?
`;

export const design = `---
stage: design
---
# Coupon codes

## Approach
Codes live in a \`coupons\` table (code, percent, expires_at, max_uses). The cart applies at most one coupon and the discount is computed on the server, never in the browser.

## Flow
\`\`\`mermaid
flowchart TD
  A[Customer enters a code] --> B{Code exists?}
  B -- no --> X[Show: unknown code]
  B -- yes --> C{Expired or used up?}
  C -- yes --> Y[Show: code no longer valid]
  C -- no --> D[Apply percent to the cart subtotal]
  D --> E[Store coupon id on the cart]
  E --> F[Recompute the total on every change]
\`\`\`

## Data
| Column | Type | Notes |
|---|---|---|
| code | text | unique, upper-cased |
| percent | int | 1 to 100 |
| expires_at | timestamp | null = never |
| max_uses | int | null = unlimited |
| used | int | incremented when the order is paid |

## Interfaces
- \`POST /cart/coupon\` with \`{code}\`: applies it, returns the cart.
- \`DELETE /cart/coupon\`: removes it.

## Open questions
- Should a coupon stack with the free-shipping threshold?
`;

export const memory = `# Memory

## State
Design written; waiting for approval.

## Decisions
- Discounts are computed on the server.

## Code map
- \`src/cart/\` holds the cart logic.

## Watch out
- The cart total is also used by the tax service.
`;

export const diff = `diff --git a/src/export/csv.ts b/src/export/csv.ts
new file mode 100644
index 0000000..3f2a9c1
--- /dev/null
+++ b/src/export/csv.ts
@@ -0,0 +1,24 @@
+import type { Order } from '../orders';
+
+const COLUMNS = ['id', 'placed_at', 'customer', 'total', 'currency'] as const;
+
+/** One CSV line per order; quotes and commas in values are escaped. */
+export function toCsv(orders: Order[]): string {
+  const lines = [COLUMNS.join(',')];
+  for (const o of orders) {
+    lines.push(COLUMNS.map((c) => escape(String(o[c] ?? ''))).join(','));
+  }
+  return lines.join('\\n') + '\\n';
+}
+
+function escape(v: string): string {
+  return /[",\\n]/.test(v) ? '"' + v.replace(/"/g, '""') + '"' : v;
+}
diff --git a/src/routes/orders.ts b/src/routes/orders.ts
index 91ab2e4..c40d7f8 100644
--- a/src/routes/orders.ts
+++ b/src/routes/orders.ts
@@ -1,9 +1,10 @@
 import { Router } from 'express';
 import { listOrders } from '../orders';
+import { toCsv } from '../export/csv';
 
 export const orders = Router();
 
 orders.get('/orders', async (req, res) => {
   res.json(await listOrders(req.user.id));
 });
+
+orders.get('/orders.csv', async (req, res) => {
+  res.type('text/csv').send(toCsv(await listOrders(req.user.id)));
+});
`;

export const terminal = [
  '\x1b[2m$ xherd task start T03\x1b[0m',
  '',
  '\x1b[1;36m●\x1b[0m Working on \x1b[1mT03: Filter chips on the search page\x1b[0m',
  '',
  '  \x1b[32m✓\x1b[0m read  src/search/filters.ts',
  '  \x1b[32m✓\x1b[0m read  src/search/SearchPage.tsx',
  '  \x1b[33m✎\x1b[0m edit  src/search/FilterChips.tsx \x1b[2m(new, 48 lines)\x1b[0m',
  '  \x1b[33m✎\x1b[0m edit  src/search/SearchPage.tsx \x1b[2m(+12 −3)\x1b[0m',
  '',
  '\x1b[1;36m●\x1b[0m Running the tests for this task',
  '  \x1b[2m$ npm test -- search\x1b[0m',
  '',
  '   \x1b[32mPASS\x1b[0m  src/search/filters.test.ts',
  '   \x1b[32mPASS\x1b[0m  src/search/FilterChips.test.tsx',
  '',
  '   Tests:  \x1b[32m14 passed\x1b[0m, 14 total',
  '',
  '\x1b[1;36m●\x1b[0m All 14 tests pass. Reporting to xherd.',
  '  \x1b[2m$ xherd task done T03 --evidence "npm test -- search: 14 passed"\x1b[0m',
  '  \x1b[32m✓\x1b[0m T03 done. Next: T04 (clear all button)',
  '',
  '\x1b[2m> \x1b[0m',
].join('\r\n');

// Output of the demo build action.
// What the Dev server action of search-filters shows (port links, #192).
export const devServer = [
  '\x1b[2m$ npm run dev -- --port 4400\x1b[0m',
  '',
  '> web-store@1.4.0 dev',
  '> vite --port 4400',
  '',
  '  \x1b[32m\x1b[1mVITE\x1b[0m\x1b[32m v5.4.0\x1b[0m  ready in \x1b[1m412\x1b[0m ms',
  '',
  '  \x1b[32m➜\x1b[0m  \x1b[1mLocal\x1b[0m:   \x1b[36mhttp://localhost:4400/\x1b[0m',
  '  \x1b[2m➜  Network: use --host to expose\x1b[0m',
  '',
  '\x1b[2m11:42:07\x1b[0m \x1b[36m[vite]\x1b[0m hmr update \x1b[2m/src/search/FilterChips.tsx\x1b[0m',
  '',
].join('\r\n');

export const actionLog = [
  '> web-store@1.4.0 build',
  '> vite build',
  '',
  'vite v5.4.0 building for production...',
  '✓ 128 modules transformed.',
  'dist/index.html           0.46 kB',
  'dist/assets/index.js    212.31 kB',
  '✓ built in 2.31s',
].join('\n');

// The chat view of search-filters (#202): what `/ws/chat/<job>` replays, then streams.
// `live` events arrive one by one after the replay, ending at a permission card.
const tool = (id, name, summary, status, o = {}) => ({ kind: 'tool', id, name, summary, status, ...o });
export const chat = {
  replay: [
    { kind: 'notice', notice: 'new-session', text: 'New session for T03' },
    { kind: 'user', source: 'xherd', text: '/xherd:next' },
    { kind: 'assistant', text: 'Reading `memory.md` and the tasks. Next ready task: **T03 — Filter chips on the search page** (depends on T01, done).' },
    { kind: 'plan', items: [{ text: 'Read the filter model and the search page', status: 'completed' }, { text: 'Add FilterChips with a remove button per chip', status: 'in-progress' }, { text: 'Wire the chips to the URL params', status: 'pending' }, { text: 'Run the search tests and report', status: 'pending' }] },
    tool('t1', 'Read', 'src/search/filters.ts', 'ok', { path: 'src/search/filters.ts' }),
    tool('t2', 'Read', 'src/search/SearchPage.tsx', 'ok', { path: 'src/search/SearchPage.tsx' }),
    tool('t3', 'Write', 'src/search/FilterChips.tsx', 'ok', { path: 'src/search/FilterChips.tsx', result: '48 lines' }),
    { kind: 'assistant', text: 'Chips render from the active filters; removing one drops its URL param. Now the page itself.' },
  ],
  live: [
    tool('t4', 'Edit', 'src/search/SearchPage.tsx', 'running', { path: 'src/search/SearchPage.tsx' }),
    tool('t4', 'Edit', 'src/search/SearchPage.tsx', 'ok', { path: 'src/search/SearchPage.tsx', result: '+12 −3' }),
    { kind: 'plan', items: [{ text: 'Read the filter model and the search page', status: 'completed' }, { text: 'Add FilterChips with a remove button per chip', status: 'completed' }, { text: 'Wire the chips to the URL params', status: 'completed' }, { text: 'Run the search tests and report', status: 'in-progress' }] },
    { kind: 'assistant', text: 'Both files are in place. Running the search tests before I report the task.' },
    { kind: 'permission', id: 'p1', tool: 'Bash', summary: 'npm test -- search', options: ['allow', 'allow-always', 'deny'], state: { state: 'waiting' } },
  ],
  // Streamed once the permission is answered.
  after: [
    { kind: 'permission', id: 'p1', tool: 'Bash', summary: 'npm test -- search', options: ['allow', 'allow-always', 'deny'], state: { state: 'answered', answer: 'allow', from: 'chat' } },
    tool('t5', 'Bash', 'npm test -- search', 'running'),
    tool('t5', 'Bash', 'npm test -- search', 'ok', { result: 'Tests: 14 passed, 14 total' }),
    { kind: 'assistant', text: 'All 14 tests pass. T03 is done; next is **T04 — Clear all button**.' },
  ],
};

// The log tail of cart-rounding's failing check (`GET /jobs/<job>/checks/log`).
export const checkLog = [
  'Run npm test -- --ci',
  '',
  ' FAIL  src/cart/total.test.ts',
  '  ● cart total › rounds once after the discount',
  '',
  '    expect(received).toBe(expected)',
  '',
  '    Expected: 19.99',
  '    Received: 20',
  '',
  '      41 |   const cart = makeCart([9.995, 9.995]);',
  '    > 42 |   expect(total(cart, { discount: 0.1 })).toBe(19.99);',
  '         |                                          ^',
  '',
  'Tests:       1 failed, 37 passed, 38 total',
  'Error: Process completed with exit code 1.',
].join('\n');
