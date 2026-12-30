#!/usr/bin/env node
// A mock xherd API for screenshots and videos: serves ui/dist and fake data (generic agents,
// five flows, eighteen jobs in three repositories). No daemon, no tmux, nothing real.
//   pnpm -C ui build && node scripts/demo/server.mjs [port]      (default 4811)
// The chat of search-filters streams once per start (restart for a new take); a cookie `xherd_device=1`
// makes the browser a paired phone; cart-rounding has a failing check with a log; sku-import waits on
// choices written as text, profile-settings on a question dialog (R-518).
import http from 'node:http'; import fs from 'node:fs'; import path from 'node:path'; import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url'; import zlib from 'node:zlib';
import * as C from './content.mjs';

const DIST = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../ui/dist');
const PORT = Number(process.argv[2] ?? 4811);
const now = Date.now(); const ago = (min) => now - min * 60000;

// ---- flows (the stage ids and roles of each) ----
const st = (id, role, label) => ({ id, role, class: 'default', gate: true, ...(label ? { label } : {}) });
const FLOWS = {
  feature: ['spec', 'design', 'tasks', 'implement', 'review', 'ship', 'pr-review', 'pr'].map((i) => st(i, i === 'implement' ? 'implement' : i === 'pr-review' ? 'pr' : i)),
  bugfix: [st('analysis', 'spec'), st('reproduce', 'implement'), st('implement', 'implement', 'Fix'), st('review', 'review'), st('ship', 'ship'), st('pr-review', 'pr'), st('pr', 'pr')],
  refactor: [st('analysis', 'spec'), st('plan', 'tasks'), st('implement', 'implement'), st('review', 'review'), st('ship', 'ship'), st('pr', 'pr')],
  docs: [st('outline', 'spec'), st('write', 'implement', 'Write'), st('review', 'review'), st('publish', 'ship', 'Publish')],
  hotfix: [st('reproduce', 'implement'), st('fix', 'implement', 'Fix'), st('ship', 'ship')],
  auto: [st('triage', 'explore', 'Triage')],
};
const DESC = { feature: 'New behaviour that needs a spec and a design', bugfix: 'Something broken that a failing test can show', refactor: 'Change the structure, keep the behaviour', docs: 'Write or update documentation', hotfix: 'An urgent fix, straight to a commit' };
const flows = Object.entries(FLOWS).map(([flow, stages]) => ({ pack: 'xherd', flow, stages, ...(DESC[flow] ? { description: DESC[flow] } : {}) }));

// ---- agents (generic personas) ----
const AG = [
  ['planner', 'Turns a ticket into a spec, a design and a task list', 'claude-code', 'opus', 'working', 1, 1, 'WS-142', 212000],
  ['builder', 'Implements one task at a time and proves it with tests', 'claude-code', 'sonnet', 'working', 3, 3, 'WS-155', 538000],
  ['reviewer', 'Reads the diff, files findings, checks the fixes', 'codex', 'gpt-5', 'working', 1, 2, 'BIL-70', 127000],
  ['shipper', 'Writes the pull request and follows it until it merges', 'opencode', '', 'idle', 0, 2, 'WS-138', 41000],
  ['triager', 'Reproduces a bug and finds the root cause before any fix', 'claude-code', 'sonnet', 'working', 1, 1, 'BIL-77', 96000],
  ['docs-writer', 'Keeps the docs and the changelog in step with the code', 'opencode', '', 'working', 1, 1, 'WS-160', 33000],
].map(([name, description, runtime, model, status, liveJobs, maxLiveJobs, lastJob, tokensToday], i) => ({
  id: `ag${i + 1}`, name, description, version: 2 + (i % 3), runtime, models: model ? { [runtime]: model } : {}, provider: name === 'builder' ? 'openrouter' : undefined, tier: ['high', 'medium', 'high', 'low', 'medium', 'low'][i], status, liveJobs, maxLiveJobs, lastJob, tokensToday, skills: [],
}));
const byName = Object.fromEntries(AG.map((a) => [a.name, a]));
const ASSIGN = {
  feature: ['planner', 'planner', 'planner', 'builder', 'reviewer', 'shipper', 'reviewer', 'shipper'],
  bugfix: ['triager', 'triager', 'builder', 'reviewer', 'shipper', 'reviewer', 'shipper'],
  refactor: ['planner', 'planner', 'builder', 'reviewer', 'shipper', 'shipper'],
  docs: ['planner', 'docs-writer', 'reviewer', 'shipper'],
  hotfix: ['triager', 'builder', 'shipper'],
  auto: ['triager'],
};

// ---- jobs ----
const REPOS = { 'web-store': '/work/web-store', 'billing-api': '/work/billing-api', 'mobile-app': '/work/mobile-app' };
const T = (id, title, status, extra = {}) => ({ id, title, status, depends: [], files: [], ...extra });
function job(o) {
  const stages = FLOWS[o.flow]; const idx = o.stage ? stages.findIndex((s) => s.id === o.stage) : -1;
  const agents = {}; const stageAgents = {};
  stages.forEach((s, i) => { const a = byName[ASSIGN[o.flow][i]]; agents[a.id] = { id: a.id, name: a.name, version: a.version, runtime: a.runtime, provider: a.provider }; stageAgents[s.id] = { agent: a.id, human: false }; });
  const cur = idx >= 0 ? byName[ASSIGN[o.flow][idx]] : byName[ASSIGN[o.flow][0]];
  const [ticketKey] = [o.ticket];
  return {
    id: o.name, name: o.name, ticket: { key: ticketKey }, branch: `${ticketKey}-${o.name}`, status: o.status, createdAt: ago(400), statusSince: ago(o.ago), lastActivity: ago(o.last ?? o.ago),
    repo: REPOS[o.repo], workdir: `${REPOS[o.repo]}/worktrees/${o.name}`, base: 'origin/main', pack: 'xherd', flow: o.flow, stage: o.stage,
    visitedStages: idx >= 0 ? stages.slice(0, idx + 1).map((s) => s.id) : [], agents, stageAgents, currentAgent: cur.id,
    runtime: cur.runtime, model: cur.models[cur.runtime], autonomy: 'ask', permissionMode: 'edits', tasks: o.tasks ?? [], commits: o.commits ?? [], ...o.extra,
  };
}
const docsGate = (stage, role, file, extra = {}) => ({ kind: 'docs', stage, role, files: [{ path: file, sha256: 'a'.repeat(64) }], ...extra });
const JOBS = [
  job({ name: 'coupon-codes', ticket: 'WS-142', repo: 'web-store', flow: 'feature', stage: 'design', status: 'waiting-input', ago: 6, extra: { gate: docsGate('design', 'design', '.xherd/spec/design.md', { questions: ['Should a coupon stack with the free-shipping threshold?'] }), lastMessage: 'Design ready for review' } }),
  job({ name: 'order-export-csv', ticket: 'WS-151', repo: 'web-store', flow: 'feature', stage: 'implement', status: 'waiting-input', ago: 14, tasks: [T('T01', 'CSV writer', 'done', { evidence: 'npm test -- export: 6 passed' }), T('T02', 'Export endpoint', 'done'), T('T03', 'Download button', 'todo', { depends: ['T02'] })], commits: [{ id: 'C01', subject: 'Add the CSV writer', files: ['src/export/csv.ts'], status: 'done', tasks: ['T01'], sha: '8c1d2e4' }], extra: { gate: { kind: 'commit', id: 'C02', subject: 'Add CSV export endpoint', message: 'Add CSV export endpoint\n\nGET /orders.csv returns the signed-in customer\'s orders.', files: ['src/export/csv.ts', 'src/routes/orders.ts'], status: 'proposed', tasks: ['T02'] } } }),
  job({ name: 'search-filters', ticket: 'WS-155', repo: 'web-store', flow: 'feature', stage: 'implement', status: 'running', ago: 55, last: 0, tasks: [T('T01', 'Filter model and URL params', 'done', { evidence: 'npm test: 9 passed' }), T('T02', 'Facet counts from the API', 'done'), T('T03', 'Filter chips on the search page', 'doing', { depends: ['T01'] }), T('T04', 'Clear all button', 'todo', { depends: ['T03'] }), T('T05', 'Keyboard support', 'todo', { depends: ['T03'] })], commits: [{ id: 'C01', subject: 'Add the filter model', files: ['src/search/filters.ts'], status: 'done', tasks: ['T01'], sha: '5e7a1b9', pushed: false }] }),
  job({ name: 'cart-rounding', ticket: 'WS-138', repo: 'web-store', flow: 'bugfix', stage: 'pr', status: 'watching', ago: 40, commits: [{ id: 'C01', subject: 'Round the cart total once', files: ['src/cart/total.ts'], status: 'done', tasks: ['T01'], sha: '2b4c6d8', pushed: false }], extra: { prUrl: 'https://github.com/acme/web-store/pull/412', prState: 'open', prCi: 'failing', prMergeable: 'yes', prBase: 'main', prChecks: [{ name: 'build', bucket: 'pass', workflow: 'CI' }, { name: 'unit-tests', bucket: 'fail', workflow: 'CI' }, { name: 'lint', bucket: 'pass', workflow: 'CI' }], prReviewers: [{ name: 'maria', state: 'approved' }, { name: 'devon', state: 'pending' }] } }),
  job({ name: 'inventory-sync', ticket: 'WS-171', repo: 'web-store', flow: 'feature', stage: 'pr', status: 'watching', ago: 75, commits: [{ id: 'C01', subject: 'Sync stock levels nightly', files: ['src/inventory/sync.ts'], status: 'done', tasks: ['T01'], sha: '9f3e1a2', pushed: true }], extra: { prUrl: 'https://github.com/acme/web-store/pull/419', prState: 'open', prCi: 'passing', prConflict: true, prMergeable: 'no', prBase: 'main', prChecks: [{ name: 'build', bucket: 'pass', workflow: 'CI' }, { name: 'unit-tests', bucket: 'pass', workflow: 'CI' }], prReviewers: [{ name: 'maria', state: 'commented' }] } }),
  job({ name: 'api-docs-refresh', ticket: 'WS-160', repo: 'web-store', flow: 'docs', stage: 'write', status: 'running', ago: 25, last: 1 }),
  job({ name: 'dark-mode', ticket: 'WS-120', repo: 'web-store', flow: 'feature', stage: 'pr', status: 'done', ago: 300, extra: { prUrl: 'https://github.com/acme/web-store/pull/398', prState: 'merged' } }),
  job({ name: 'invoice-pdf', ticket: 'BIL-81', repo: 'billing-api', flow: 'feature', stage: 'spec', status: 'waiting-input', ago: 21, extra: { gate: docsGate('spec', 'spec', '.xherd/spec/spec.md', { questions: ['Should the PDF carry the company logo, or only text?'] }), lastMessage: 'Spec ready for review' } }),
  job({ name: 'checkout-timeout', ticket: 'BIL-77', repo: 'billing-api', flow: 'bugfix', stage: 'reproduce', status: 'running', ago: 18, last: 0 }),
  job({ name: 'tax-rounding', ticket: 'BIL-70', repo: 'billing-api', flow: 'refactor', stage: 'review', status: 'waiting-input', ago: 9, tasks: [T('T01', 'Extract a rounding module', 'done'), T('T02', 'Move the callers', 'done'), T('T03', 'Remove the old helpers', 'done')], extra: { gate: docsGate('review', 'review', '.xherd/spec/review.md'), lastMessage: 'Review ready' } }),
  job({ name: 'rate-limits', ticket: 'BIL-84', repo: 'billing-api', flow: 'feature', stage: 'tasks', status: 'waiting-input', ago: 33, extra: { gate: docsGate('tasks', 'tasks', '.xherd/spec/tasks.md') } }),
  job({ name: 'sdk-split', ticket: 'BIL-64', repo: 'billing-api', flow: 'refactor', stage: 'analysis', status: 'queued', ago: 4, extra: { currentAgent: 'ag1' } }),
  job({ name: 'webhook-retries', ticket: 'BIL-59', repo: 'billing-api', flow: 'bugfix', stage: 'pr', status: 'done', ago: 1500, extra: { prUrl: 'https://github.com/acme/billing-api/pull/233', prState: 'merged' } }),
  job({ name: 'push-prefs', ticket: 'APP-203', repo: 'mobile-app', flow: 'feature', stage: 'tasks', status: 'running', ago: 12, last: 0 }),
  job({ name: 'login-crash', ticket: 'APP-207', repo: 'mobile-app', flow: 'hotfix', stage: 'fix', status: 'waiting-input', ago: 8, extra: { gate: { kind: 'question', text: 'The crash only happens on Android 9. Should the fix target all versions or only 9?' } } }),
  job({ name: 'offline-sync', ticket: 'APP-198', repo: 'mobile-app', flow: 'feature', stage: 'implement', status: 'paused', ago: 130, tasks: [T('T01', 'Local queue', 'done'), T('T02', 'Retry with backoff', 'doing')] }),
  job({ name: 'refund-emails', ticket: 'BIL-92', repo: 'billing-api', flow: 'auto', stage: 'triage', status: 'waiting-input', ago: 3, extra: { gate: { kind: 'flow-pick', pack: 'xherd', flow: 'bugfix', reason: 'Refund emails go out twice when a webhook is retried: a defect a failing test can show.' }, lastMessage: 'Triage picked bugfix' } }),
  job({ name: 'onboarding-tour', ticket: 'APP-210', repo: 'mobile-app', flow: 'feature', stage: 'spec', status: 'queued', ago: 2 }),
  job({ name: 'sku-import', ticket: 'WS-175', repo: 'web-store', flow: 'feature', stage: 'implement', status: 'waiting-input', ago: 5, extra: { lastMessage: 'The import can treat duplicate SKUs in two ways. Which one do you want?\n\n1. Keep the first row and report the others\n2. Let the last row win\n\nAnd where should the report go?\n\na) The job log\nb) A CSV next to the upload', choices: [
    { question: 'Which one do you want?', options: [{ marker: '1.', text: 'Keep the first row and report the others' }, { marker: '2.', text: 'Let the last row win' }] },
    { question: 'And where should the report go?', options: [{ marker: 'a)', text: 'The job log' }, { marker: 'b)', text: 'A CSV next to the upload' }] },
  ] } }),
  job({ name: 'profile-settings', ticket: 'APP-214', repo: 'mobile-app', flow: 'feature', stage: 'implement', status: 'blocked', ago: 2 }),
];
const jobById = Object.fromEntries(JOBS.map((j) => [j.name, j]));
// Repo profile setup (#340): one job installing, one whose install failed.
jobById['push-prefs'].setup = { state: 'running', step: 'pnpm install', index: 2, total: 3, warnings: ['.env.local is not in the source checkout'] };
Object.assign(jobById['onboarding-tour'], { status: 'error', setup: { state: 'failed', step: 'pnpm install', index: 2, total: 2, output: ' ERR_PNPM_FETCH_404  GET https://registry.npmjs.org/@acme%2Ftour: Not Found - 404\n\nexit status: 1' } });
// Repo profile teardown (#362): one job tearing down, one whose teardown failed.
jobById['dark-mode'].teardown = { state: 'running', step: 'dropdb --if-exists "app_$XHERD_JOB_ID"', index: 2, total: 2 };
jobById['webhook-retries'].teardown = { state: 'failed', step: 'docker compose down --volumes', index: 1, total: 2, output: 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n\nexit status: 1' };
// A runtime usage limit (#280): offline-sync waits for the reset; api-docs-refresh moved to its fallback.
jobById['offline-sync'].limitWait = { runtime: 'claude-code', retryAt: now + 42 * 60000, resetFromBanner: true };
jobById['api-docs-refresh'].limitMove = { from: 'claude-code', to: 'opencode', at: ago(20) };

// ---- actions: services and tasks a job runs next to the agent ----
const act = (id, label, kind, run, o = {}) => ({ def: { id, label, description: o.description ?? '', run, cwd: o.cwd ?? '', kind, icon: '' }, source: o.source ?? 'job', ...(o.approved === false ? {} : { approved: 'a'.repeat(64) }), ...(o.last ? { last: o.last } : {}), succeeded: o.succeeded ?? false });
const running = { startedAt: ago(20), state: 'running' };
const okRun = { startedAt: ago(45), endedAt: ago(44), state: 'exited', exit: 0 };
const ACTIONS = {
  'search-filters': [
    act('dev', 'Dev server', 'service', 'npm run dev -- --port $PORT_BASE', { description: 'Vite dev server for the search page', source: 'profile', last: running }),
    act('storybook', 'Storybook', 'service', 'npm run storybook', { source: 'profile' }),
    act('build', 'Build', 'task', 'npm run build', { last: okRun, succeeded: true }),
    act('seed', 'Seed the database', 'task', 'node scripts/seed.js --reset', { approved: false }),
  ],
  'dark-mode': [
    act('build', 'Build', 'task', 'npm run build', { last: okRun, succeeded: true }),
    act('e2e', 'End-to-end tests', 'task', 'npx playwright test', { last: { startedAt: ago(60), endedAt: ago(52), state: 'exited', exit: 0 }, succeeded: true, source: 'profile' }),
    act('preview', 'Preview', 'service', 'npm run preview', { last: { startedAt: ago(70), endedAt: ago(65), state: 'stopped' } }),
  ],
};
for (const [n, a] of Object.entries(ACTIONS)) jobById[n].actions = a;
jobById['search-filters'].portBase = 4400;
// A permission the agent waits on, shown in the chat, the Inbox and above the terminal (#202).
const PERM = { id: 'p1', kind: 'permission', since: ago(1), tool: 'Bash', summary: 'npm test -- search', options: ['allow', 'allow-always', 'deny'], answerable: true };
jobById['search-filters'].waiting = [PERM];
// Claude's question dialog with two questions, one of them multi-select: toggles and one Send button (R-518).
const opt = (label, description = '') => ({ label, description });
jobById['profile-settings'].waiting = [{ id: 'q1', kind: 'question', since: ago(2), summary: 'Where should the theme setting live?', answerable: true, questions: [
  { header: 'Theme', question: 'Where should the theme setting live?', multiSelect: false, options: [opt('On the device', 'Each phone keeps its own theme'), opt('In the account', 'The theme follows the user')] },
  { header: 'Screens', question: 'Which screens get the new settings?', multiSelect: true, options: [opt('Profile'), opt('Notifications'), opt('Privacy')] },
] }];
const actionsView = (n) => { const a = ACTIONS[n] ?? []; return { actions: a, portBase: n === 'search-filters' ? 4400 : undefined, saveOffer: a.filter((x) => x.succeeded && x.source === 'job').map((x) => x.def.id), hasProfile: true }; };

const plugins = [
  { name: 'claude-code', kind: 'runtime', version: '1.0.0', builtin: true, settings: [], enabled: true, login: true, chat: true, chooseModel: true, tierModels: { high: 'opus', medium: 'sonnet', low: 'haiku' }, slashCommands: ['/xherd:next', '/xherd:status', '/xherd:ask'] },
  { name: 'opencode', kind: 'runtime', version: '1.0.0', builtin: true, settings: [], enabled: true, login: false, chooseModel: true, tierModels: { high: 'opencode/big-pickle', medium: 'opencode/deepseek-v4.1-flash-free', low: 'opencode/mimo-v2.6-flash-free' } },
  { name: 'codex', kind: 'runtime', version: '1.0.0', builtin: true, settings: [], enabled: true, login: true, experimental: true, chooseModel: true, tierModels: { high: 'gpt-6.2-sol', medium: 'gpt-6.1-terra', low: 'gpt-6-luna' } },
  { name: 'github', kind: 'host', version: '1.0.0', builtin: true, settings: [], enabled: true, login: true },
  { name: 'gitea', kind: 'host', version: '0.2.0', builtin: false, settings: [], enabled: true, login: false, source: { url: 'https://github.com/acme/xherd-gitea', ref: null, path: null, sha: '3f2a9c1d0b7e4a5c8d9e1f2a3b4c5d6e7f8a9b0c', digest: 'a'.repeat(64), installedAt: '2026-11-01T10:00:00Z' } },
];
const pluginsList = () => ({ plugins: plugins.map(({ name, kind, version, builtin, source }) => ({ name, kind, version, builtin, source })), restartNeeded: false, installEnabled: true });
const pluginPreview = (url) => ({ url, ref: null, path: null, sha: '9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b4a3f2e1d0c', name: 'forgejo', kind: 'host', version: '0.1.0', label: 'Forgejo', description: 'Pull requests on a Forgejo server', compatible: true, digest: 'b'.repeat(64), files: 6, bytes: 5400, replaces: null, settings: [{ key: 'token', label: 'Access token', secret: true, required: true }], runs: [{ what: 'pr.create', argv: ['./bin/forgejo', 'pr', 'create'] }], warning: 'A plugin runs commands as you, with your environment. Install only code you trust.' });
const state = { version: '0.4.0', buildVersion: '0.4.0', platform: 'linux', config: { maxConcurrentJobs: 12, welcomed: true }, jobs: JOBS, agents: AG, plugins, trackerLinks: [], brokenPlugins: [], flows, sandbox: false };
const todos = [
  { id: 't1', title: 'Check the release branch is green', status: 'due', due: ago(30), repeatMinutes: 0 },
  { id: 't2', title: 'Ask Maria about the invoice template', status: 'open', due: now + 3 * 3600000, repeatMinutes: 0 },
];
const reviews = [
  { jobId: 'tax-rounding', at: ago(70), gate: 'commit C03', files: ['src/tax/round.ts', 'src/tax/round.test.ts'], reason: 'under autonomy important', seen: false },
  { jobId: 'push-prefs', at: ago(120), gate: 'spec', files: ['.xherd/spec/spec.md'], seen: false },
  { jobId: 'checkout-timeout', at: ago(200), gate: 'analysis', files: ['.xherd/spec/spec.md'], seen: false },
];
const skills = [
  { name: 'code-review', description: 'Checklist for reviewing a diff', files: 3, bytes: 4200, usedBy: ['reviewer'] },
  { name: 'write-tests', description: 'How to write a failing test first', files: 2, bytes: 2600, usedBy: ['builder', 'triager'] },
  { name: 'api-docs', description: 'House style for API reference pages', files: 4, bytes: 5100, usedBy: ['docs-writer'] },
  { name: 'db-migrations', description: 'Forward-only schema changes', files: 2, bytes: 2100, usedBy: [] },
];
const sub = (n) => ({ id: n, name: n });
const flowView = (flow) => ({ pack: 'xherd', flow, stages: FLOWS[flow].map((s, i) => ({ id: s.id, role: s.role, class: 'default', gate: true, label: s.label, assigned: true, agent: ASSIGN[flow][i], human: s.role === 'ship' || s.role === 'pr', broken: undefined })) });

// The review gate of tax-rounding: one finding to fix by default, a minor one and a left one.
const FINDINGS = [
  { id: 'F01', title: 'Credit notes still round per line', severity: 'major', location: 'src/tax/credit.ts:42', resolved: false },
  { id: 'F02', title: 'The rounding mode has no doc comment', severity: 'minor', location: 'src/tax/round.ts:8', resolved: false },
  { id: 'F03', title: 'Old invoices keep their totals', severity: 'major', left: 'a backfill is out of scope', resolved: false },
];
const reviewText = `# Review\n\n## Findings\n\n${FINDINGS.map((f) => `### ${f.id}: ${f.title}\n- severity: ${f.severity}\n${f.location ? `- location: \`${f.location}\`\n` : ''}${f.left ? `- left: ${f.left}\n` : ''}`).join('\n')}`;
const docsOf = (j) => (j.name === 'tax-rounding' ? ['review.md', 'memory.md'] : j.name === 'coupon-codes' ? ['design.md', 'memory.md'] : j.name === 'invoice-pdf' ? ['spec.md', 'memory.md'] : []);
const textOf = (p) => (p.endsWith('design.md') ? C.design : p.endsWith('spec.md') ? C.spec : p.endsWith('memory.md') ? C.memory : p.endsWith('review.md') ? reviewText : '');
const sha = (t) => crypto.createHash('sha256').update(t).digest('hex');
// Image fixtures for the by-hand check of the image preview: a 1x1 PNG per colour and an SVG, each with its blob id.
const png = (rgb) => { const crc = (b) => { let c, x = ~0; for (const v of b) { c = (x ^ v) & 255; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; x = (x >>> 8) ^ c; } return ~x >>> 0; };
  const ch = (t, d) => { const b = Buffer.concat([Buffer.from(t), d]); const o = Buffer.alloc(4), c = Buffer.alloc(4); o.writeUInt32BE(d.length); c.writeUInt32BE(crc(b)); return Buffer.concat([o, b, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(1, 0); ihdr.writeUInt32BE(1, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), ch('IHDR', ihdr), ch('IDAT', zlib.deflateSync(Buffer.from([0, ...rgb]))), ch('IEND', Buffer.alloc(0))]); };
const IMAGES = {
  'docs/img/logo.png': { type: 'image/png', old: png([30, 90, 200]), new: png([240, 120, 30]) },
  'docs/img/chart.png': { type: 'image/png', new: png([40, 160, 90]) },
  'docs/img/banner.png': { type: 'image/png', old: png([120, 120, 120]), new: png([120, 120, 120]) },
  'docs/img/mark.svg': { type: 'image/svg+xml', new: Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><circle cx="32" cy="32" r="28" fill="#1e5ac8"/></svg>') },
};
const blobOf = (b) => crypto.createHash('sha1').update(b).digest('hex').slice(0, 7);
const imageOf = (p, side) => { const i = IMAGES[p.replace(/^\.\//, '')]; return i && (i[side] ?? (side === 'old' ? undefined : i.new)); };
const imageDiff = () => {
  const l = IMAGES['docs/img/logo.png'], c = IMAGES['docs/img/chart.png'], b = IMAGES['docs/img/banner.png'];
  return `diff --git a/docs/img/logo.png b/docs/img/logo.png
index ${blobOf(l.old)}..${blobOf(l.new)} 100644
Binary files a/docs/img/logo.png and b/docs/img/logo.png differ
diff --git a/docs/img/chart.png b/docs/img/chart.png
new file mode 100644
index 0000000..${blobOf(c.new)}
Binary files /dev/null and b/docs/img/chart.png differ
diff --git a/docs/img/old-banner.png b/docs/img/banner.png
similarity index 100%
rename from docs/img/old-banner.png
rename to docs/img/banner.png
index ${blobOf(b.old)}..${blobOf(b.new)}
diff --git a/docs/README.md b/docs/README.md
new file mode 100644
index 0000000..1a2b3c4
--- /dev/null
+++ b/docs/README.md
@@ -0,0 +1,5 @@
+# Export
+
+![Local logo](img/logo.png)
+
+![Remote image](https://example.com/remote.png)
`;
};
const README = '# Export\n\n![Local logo](img/logo.png)\n\n![Remote image](https://example.com/remote.png)\n';
const events = [['stage.enter', { stage: 'implement' }], ['task.start', { task: 'T03' }], ['commit.propose', { id: 'C02' }], ['gate.open', { stage: 'design' }], ['approval', { gate: 'spec', actor: 'user' }], ['stage.enter', { stage: 'spec' }]].map(([kind, payload], i) => ({ id: i + 1, kind, payload, at: ago(5 + i * 9) }));

let packResolved = false;
const packFiles = [{ runtime: 'claude-code', path: '~/.claude/commands/xherd/design.md', state: 'edited', edited: true }, { runtime: 'claude-code', path: '~/.claude/commands/xherd/old-notes.md', state: 'obsolete', edited: true }];
const installingCheck = { id: 'plugin:opencode:requires:opencode', group: 'plugins', label: 'opencode · requires:opencode', required: false, ok: false, detail: 'Installing opencode 1.19.0…', installing: true };
const packChecks = () => ({ checks: [installingCheck, ...(packResolved ? [] : [{ id: 'pack-files:claude-code', group: 'runtime', label: 'Pack files (claude-code)', required: true, ok: false, detail: '2 files need a decision', fix: { kind: 'review', label: 'Review files' } }])] });
const catalogEntries = [
  { name: 'xherd-forgejo', owner: 'acme', description: 'Forgejo host plugin: pull requests and reviews', url: 'https://github.com/acme/xherd-forgejo', stars: 42, pushedAt: '2026-11-02T09:30:00Z', source: 'github', installed: [] },
  { name: 'linear', owner: 'tools', description: 'Linear tracker', url: 'https://github.com/tools/xherd-plugins', path: 'plugins/linear', ref: 'v1.2.0', kind: 'tracker', source: 'https://tools.example.com/xherd-index.json', installed: [] },
  { name: 'xherd-gitea', owner: 'acme', description: 'Gitea host plugin', url: 'https://github.com/acme/xherd-gitea', stars: 7, source: 'github', installed: ['gitea'] },
];
const catalogSources = [
  { source: 'github', fetchedAt: Date.now() },
  { source: 'https://tools.example.com/xherd-index.json', fetchedAt: Date.now(), skipped: 1 },
  { source: 'https://down.example.com/index.json', fetchedAt: null, error: 'could not be fetched (HTTP 503)' },
];
// Git access: one saved host, one implicit row from the github plugin; the account and the
// import answer fixed data (any host but github.com / gitlab.com has no provider).
const gitHosts = [{ host: 'git.acme.dev', protocols: ['https', 'ssh'], credential: 'xherd', username: 'ci-bot', caFile: '/etc/ssl/acme-ca.pem', preferHttps: false, preferSsh: false, hasToken: true }];
const gitView = () => ({
  hosts: [...gitHosts, { host: 'github.com', protocols: ['https', 'ssh'], credential: 'provider', provider: 'github', preferHttps: false, preferSsh: false, hasToken: false, from: 'github' }],
  providers: [{ name: 'github', hosts: ['github.com'], helper: true, login: true, account: true }, { name: 'gitea', hosts: ['*.gitea.io'], helper: false, login: false, account: false }],
  sandbox: false, gitconfig: '/home/demo/.local/share/xherd/gitconfig',
});
const GIT_ACCOUNTS = { 'github.com': { provider: 'github', login: 'mlopez', name: 'Maria Lopez', email: 'maria@acme.dev' }, 'gitlab.com': { provider: 'gitlab', login: 'mlopez', name: 'Maria Lopez', email: '' } };
const gitDoctor = (host) => ({ findings: [
  { id: 'dns', label: `${host} resolves`, ok: true, detail: '140.82.121.4' },
  { id: 'https', label: 'HTTPS access', ok: true, detail: 'token accepted for mlopez' },
  { id: 'ssh', label: 'SSH access', ok: false, detail: 'Permission denied (publickey)', fix: { kind: 'action', label: 'Log in' } },
] });
const gitImport = (source) => ({
  source, includesManaged: source === 'global' ? false : null,
  identity: { name: 'Maria Lopez', email: 'maria@acme.dev' },
  rules: source === 'global' ? [{ scope: 'github.com/acme', name: 'Maria Lopez', email: 'maria.lopez@acme.com', from: '~/.gitconfig-acme' }] : [],
  hosts: [{ host: 'github.com', protocols: ['https', 'ssh'], credential: 'provider', provider: 'github', preferHttps: false, preferSsh: false, from: 'credential.https://github.com.helper' }, { host: 'git.acme.dev', protocols: ['https', 'ssh'], credential: 'none', caFile: '/etc/ssl/acme-ca.pem', preferHttps: true, preferSsh: false, from: 'url.https://git.acme.dev/.insteadOf' }],
  skipped: [{ item: 'user.signingkey', reason: 'signing is not imported' }, { item: 'credential.helper osxkeychain', reason: 'not available to agents' }, { item: 'core.editor', reason: 'not part of Git access' }],
});
const readJson = (q, then) => { let b = ''; q.on('data', (c) => { b += c; }); q.on('end', () => { let v = {}; try { v = JSON.parse(b || '{}'); } catch {} then(v); }); };
const routes = { '/state': state, '/config': { config: state.config, running: state.config, restartNeeded: false }, '/todos': { todos }, '/reviews': { reviews }, '/agents': { agents: AG }, '/skills': { skills }, '/healthz': { ok: true }, '/worklog': { days: [], tickets: [] } };
// Token usage: deterministic days (a weekly shape, some over the 2M budget), jobs with and
// without a lifetime (null = deleted), labelled agents.
function usageReport(n) {
  n = Math.min(Math.max(Math.trunc(n) || 30, 1), 366);
  const shape = [0.35, 1.25, 1.6, 1.1, 2.2, 0.9, 0.15];
  const days = Array.from({ length: n }, (_, i) => {
    const d = new Date(now - (n - 1 - i) * 86400000);
    return { day: d.toISOString().slice(0, 10), tokens: Math.round(shape[d.getUTCDay()] * (900000 + ((i * 7919) % 500000))) };
  });
  const total = days.reduce((s, d) => s + d.tokens, 0);
  const split = (rows) => rows.map(([w, o]) => ({ ...o, tokens: Math.round(total * w), share: w }));
  return {
    days, total, today: days[n - 1].tokens, dailyBudget: 2000000,
    jobs: split([[0.24, { name: 'coupon-codes', lifetime: Math.round(total * 0.31) }], [0.19, { name: 'inventory-sync', lifetime: Math.round(total * 0.22) }], [0.14, { name: 'invoice-pdf', lifetime: null }], [0.11, { name: 'checkout-timeout', lifetime: Math.round(total * 0.11) }], [0.08, { name: 'search-filters', lifetime: Math.round(total * 0.09) }], [0.05, { name: 'old-reports', lifetime: null }]]),
    agents: split([[0.41, { id: 'ag2', name: 'builder', label: 'builder' }], [0.22, { id: 'ag1', name: 'planner', label: 'planner' }], [0.15, { id: 'ag3', name: 'reviewer', label: 'reviewer' }], [0.09, { id: 'ag5', name: 'triager', label: 'triager' }], [0.04, { id: 'ag4', name: 'shipper', label: 'shipper' }]]),
  };
}
// Storage (Settings › Storage): every job has a worktree except the deleted or removed ones; a
// cleanup finishes one item every 1.5 s and the measured sizes follow it.
const MB = 1024 * 1024; const sz = (mb, partial = false) => ({ bytes: Math.round(mb * MB), partial });
const USE = { 'dark-mode': [612, { dirty: true, notOnOrigin: 0, noOrigin: false }], 'webhook-retries': [388, { dirty: false, notOnOrigin: 2, noOrigin: false }], 'offline-sync': [940, {}], 'search-filters': [1210, {}], 'tax-rounding': [205, {}] };
const gone = new Set(); const deleted = new Set();
let unknownFolders = [{ repo: 'web-store', path: '/work/xherd/worktrees/web-store/old-spike', size: sz(733) }, { repo: 'billing-api', path: '/work/xherd/worktrees/billing-api/tmp-copy', size: sz(96, true) }];
let cleanupRun = null;
function storageReport() {
  const ended = (j) => j.status === 'done' || j.status === 'cancelled';
  const jobs = JOBS.filter((j) => !deleted.has(j.id)).map((j) => {
    const [mb, flags] = USE[j.name] ?? [40 + (j.name.length * 37) % 300, {}]; const wt = !gone.has(j.id);
    return { job: j.id, name: j.name, status: j.status, repo: j.repo.split('/').pop(), path: wt ? j.workdir : null, worktree: wt, size: wt ? sz(mb) : sz(0), logs: sz(1.4), since: j.statusSince, dirty: wt ? (flags.dirty ?? false) : null, notOnOrigin: wt ? (flags.notOnOrigin ?? 0) : null, noOrigin: wt ? (flags.noOrigin ?? false) : null, ended: ended(j) };
  }).sort((a, b) => b.worktree - a.worktree || b.size.bytes - a.size.bytes);
  return { measuredAt: Date.now(), timedOut: false, jobs, unknown: unknownFolders, data: { root: '/home/me/.local/share/xherd', database: sz(18), backups: sz(142), chat: sz(37), actionLogs: sz(6), other: sz(2) }, repos: { path: '/work/xherd/repos', size: sz(2310) }, cleanup: cleanupRun };
}
// keepUnsaved is not mocked: the page sends no unsaved job unless it is included.
function startCleanup({ worktrees = [], delete: del = [], folders = [] }) {
  const label = (id) => jobById[id]?.name ?? id;
  const items = [...worktrees.filter((id) => !del.includes(id)).map((id) => ({ kind: 'worktree', target: id, label: label(id) })), ...del.map((id) => ({ kind: 'delete', target: id, label: label(id) })), ...folders.map((p) => ({ kind: 'folder', target: p, label: p.split('/').slice(-2).join('/') }))].map((i) => ({ ...i, state: 'pending', code: null, message: null }));
  cleanupRun = { startedAt: Date.now(), finishedAt: null, items };
  const step = (n) => {
    if (n >= items.length) { cleanupRun.finishedAt = Date.now(); return; }
    const it = items[n]; it.state = 'running';
    setTimeout(() => {
      const j = jobById[it.target];
      // An ended job only, as the daemon checks; "tmp-copy" fails to show a failure.
      if (it.kind !== 'folder' && !(j && (j.status === 'done' || j.status === 'cancelled'))) Object.assign(it, { state: 'failed', code: 'not_allowed', message: 'the job has not ended' });
      else if (it.kind === 'folder' && it.target.endsWith('tmp-copy')) Object.assign(it, { state: 'failed', code: 'io', message: 'rm: cannot remove: Permission denied' });
      else { it.state = 'done'; if (it.kind === 'worktree') gone.add(it.target); if (it.kind === 'delete') deleted.add(it.target); if (it.kind === 'folder') unknownFolders = unknownFolders.filter((f) => f.path !== it.target); }
      step(n + 1);
    }, 1500);
  };
  step(0);
  return cleanupRun;
}
// Model providers (mock): presets as the plugins declare them; a connection's secret is only ever { set }.
const providerPresets = [
  { name: 'custom-provider', label: 'Custom provider', experimental: true, description: 'Any endpoint that speaks the runtime\'s API: a base URL and a key.', fields: [{ id: 'base_url', label: 'Base URL', secret: false, required: true, default: null }, { id: 'api_key', label: 'API key', secret: true, required: true, default: null }], runtimes: { 'claude-code': { env: {}, modelEnv: [], models: [], notes: 'The endpoint must accept the Anthropic API.' }, opencode: { env: {}, modelEnv: [], models: [], notes: '' } } },
  { name: 'openrouter', label: 'OpenRouter', experimental: true, description: 'Models from many labs through one key.', fields: [{ id: 'api_key', label: 'API key', secret: true, required: true, default: null }], runtimes: { 'claude-code': { env: {}, modelEnv: [], models: ['anthropic/claude-sonnet-4'], notes: '' } } },
];
const providerView = (name, provider, values = {}, secrets = {}) => {
  const p = providerPresets.find((x) => x.name === provider);
  const set = Object.fromEntries((p?.fields ?? []).filter((f) => f.secret).map((f) => [f.id, { set: !!secrets[f.id] }]));
  const missing = (p?.fields ?? []).some((f) => f.required && (f.secret ? !set[f.id].set : !values[f.id]));
  return { name, provider, values, secrets: set, status: p ? (missing ? 'missing-values' : 'ok') : 'provider-unavailable', usedBy: [] };
};
const providerConns = [
  { ...providerView('openrouter', 'openrouter', {}, { api_key: 'x' }), usedBy: ['agent:reviewer'] },
  providerView('lab-gateway', 'custom-provider', { base_url: 'https://llm.example.com' }, {}),
];
const mime = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.json': 'application/json' };
const json = (r, o) => { r.setHeader('content-type', 'application/json'); r.end(JSON.stringify(o)); };

const srv = http.createServer((q, r) => {
  const url = new URL(q.url, 'http://x'); const u = url.pathname;
  if (u.startsWith('/api/v1/')) {
    const k = u.slice(7); let m;
    if (k === '/checks') return json(r, packChecks());
    if (k === '/install/review') return json(r, { files: packResolved ? [] : packFiles });
    if (k === '/install/resolve') { packResolved = true; return json(r, packChecks()); }
    if (k === '/profiles' && q.method === 'GET') return json(r, { profiles: [{ id: 'web-store', name: 'web-store', match: ['github.com/acme/web-store'], copy: ['.env', 'config/local.json'], setup: ['pnpm install'] }] });
    if (routes[k]) return json(r, routes[k]);
    if (k === '/git/hosts' && q.method === 'PUT') return readJson(q, (b) => { gitHosts.splice(0, gitHosts.length, ...(b.hosts ?? []).map((h) => ({ ...h, hasToken: b.tokens?.[h.host] === null ? false : !!b.tokens?.[h.host] || !!gitHosts.find((g) => g.host === h.host)?.hasToken }))); json(r, gitView()); });
    if (k === '/git/hosts') return json(r, gitView());
    if (k === '/git/account') {
      const host = url.searchParams.get('host') ?? ''; const a = GIT_ACCOUNTS[host];
      if (!/^[A-Za-z0-9.-]+(:\d+)?$/.test(host)) { r.statusCode = 400; return json(r, { error: { code: 'bad_host', message: 'not a plain host name' } }); }
      if (!a) { r.statusCode = 409; return json(r, { error: { code: 'no_provider', message: `no Git provider for ${host}` } }); }
      return setTimeout(() => json(r, { host, ...a }), 400);
    }
    if (k === '/git/import' && q.method === 'POST') return readJson(q, (b) => (b.text ? json(r, gitImport('pasted')) : json(r, gitImport('global'))));
    if (k === '/git/doctor' && q.method === 'POST') return readJson(q, (b) => setTimeout(() => json(r, gitDoctor(b.host ?? '')), 600));
    if ((k === '/git/login' || k === '/git/known-hosts') && q.method === 'POST') return json(r, {});
    if (k === '/usage') return json(r, usageReport(Number(url.searchParams.get('days') ?? 30)));
    if (k === '/storage') return json(r, storageReport());
    if (k === '/storage/cleanup' && q.method === 'POST') {
      let body = ''; q.on('data', (c) => { body += c; });
      q.on('end', () => { r.statusCode = 202; json(r, { cleanup: startCleanup(JSON.parse(body || '{}')) }); });
      return;
    }
    if (k === '/storage/cleanup') return json(r, { cleanup: cleanupRun });
    // A browser with the device cookie (set by hand or by a capture script) is a paired phone.
    if (k === '/session') return json(r, /xherd_device=/.test(q.headers.cookie ?? '') ? { session: false, device: true, name: 'Pixel 9' } : { session: false, device: false });
    if (k === '/providers/presets') return json(r, { presets: providerPresets });
    if (k === '/providers' && q.method === 'POST') return readJson(q, (b) => { const c = providerView(b.name, b.provider, b.values, b.secrets); providerConns.push(c); json(r, c); });
    if (k === '/providers') return json(r, { providers: providerConns });
    if ((m = k.match(/^\/providers\/([^/]+)\/(test|models)$/))) {
      const c = providerConns.find((x) => x.name === decodeURIComponent(m[1]));
      if (c?.status !== 'ok') { r.statusCode = 422; return json(r, { code: 'provider_unavailable', error: `${m[1]} lacks a required value` }); }
      const answer = { status: 'ok', httpStatus: 200, message: 'the connection works (HTTP 200)' };
      const prefix = c.provider === 'openrouter' && url.searchParams.get('runtime') === 'opencode' ? 'openrouter/' : '';
      const models = ['anthropic/claude-sonnet-4', 'openai/gpt-5', 'qwen/qwen3-coder'].map((id) => prefix + id);
      return setTimeout(() => json(r, m[2] === 'test' ? answer : { ...answer, models, dropped: 0 }), 400);
    }
    if ((m = k.match(/^\/providers\/([^/]+)$/))) {
      const i = providerConns.findIndex((c) => c.name === decodeURIComponent(m[1]));
      if (q.method === 'DELETE') {
        if (i >= 0 && providerConns[i].usedBy.length) { r.statusCode = 409; return json(r, { code: 'provider_in_use', error: `${providerConns[i].name} is used by ${providerConns[i].usedBy.join(', ')}` }); }
        if (i >= 0) providerConns.splice(i, 1);
        return json(r, { ok: true });
      }
      if (q.method === 'PUT') return readJson(q, (b) => { const old = providerConns[i]; const c = providerView(old.name, b.provider, b.values, { ...Object.fromEntries(Object.entries(old.secrets).filter(([, v]) => v.set).map(([f]) => [f, 'x'])), ...b.secrets }); c.usedBy = old.usedBy; providerConns[i] = c; json(r, c); });
    }
    if (k === '/plugins') return json(r, pluginsList());
    if (k === '/plugins/catalog') {
      const text = (url.searchParams.get('q') ?? '').toLowerCase();
      const entries = catalogEntries.filter((e) => !text || `${e.name} ${e.owner} ${e.description ?? ''}`.toLowerCase().includes(text));
      return json(r, { entries, sources: catalogSources });
    }
    if (k === '/plugins/preview') return json(r, pluginPreview('https://github.com/acme/xherd-forgejo'));
    if (k === '/plugins/install') return json(r, { name: 'forgejo', kind: 'host', version: '0.1.0', url: 'https://github.com/acme/xherd-forgejo', sha: '9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b4a3f2e1d0c', digest: 'b'.repeat(64) });
    if (k === '/admin/restart') return json(r, { restarting: true });
    if ((k === '/tickets/resolve' || k === '/tickets/preview') && q.method === 'POST') {
      // Mock: any text with "fail" is a ticket the tracker cannot read; a bare word is no ticket.
      let body = ''; q.on('data', (c) => { body += c; });
      q.on('end', () => {
        const ticket = String(JSON.parse(body || '{}').ticket ?? '').trim();
        const key = ticket.match(/[A-Z][A-Z0-9]+-\d+/)?.[0] ?? ticket.match(/\/issues\/(\d+)/)?.[1] ?? null;
        if (k === '/tickets/resolve') return json(r, { key, url: /^https?:/.test(ticket) ? ticket : null, tracker: key ? 'github-issues' : null, repo: null });
        if (!key) return json(r, { tracker: null });
        setTimeout(() => {
          if (/fail/i.test(ticket)) { r.statusCode = 409; return json(r, { error: { code: 'ticket_failed', message: 'the tracker could not read the ticket' } }); }
          json(r, { tracker: 'github-issues', title: 'Redesign the New job page', state: 'open', url: /^https?:/.test(ticket) ? ticket : null });
        }, 700);
      });
      return;
    }
    if ((m = k.match(/^\/plugins\/([^/]+)\/update$/))) return json(r, { ...pluginPreview('https://github.com/acme/xherd-' + m[1]), name: m[1], installed: { url: 'https://github.com/acme/xherd-' + m[1], sha: '3f2a9c1d0b7e4a5c8d9e1f2a3b4c5d6e7f8a9b0c', version: '0.2.0' }, manifestDiff: '--- a/xherd-plugin.json\n+++ b/xherd-plugin.json\n@@ -2,3 +2,3 @@\n-  "version": "0.2.0",\n+  "version": "0.3.0",\n' });
    if ((m = k.match(/^\/plugins\/([^/]+)$/)) && q.method === 'DELETE') return json(r, { name: m[1], forgot: false });
    if ((m = k.match(/^\/flows\/[^/]+\/([^/]+)$/)) && !FLOWS[m[1]]) { r.statusCode = 404; return r.end('{}'); }
    if ((m = k.match(/^\/flows\/[^/]+\/([^/]+)$/))) return json(r, flowView(m[1]));
    if ((m = k.match(/^\/jobs\/([^/]+)\/docs$/))) return json(r, { docs: docsOf(jobById[m[1]] ?? {}) });
    if ((m = k.match(/^\/jobs\/([^/]+)\/file$/))) { const p = url.searchParams.get('path') ?? ''; const t = textOf(p); return json(r, { path: p, text: t, sha256: sha(t), reviewed: null }); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/diff$/))) { const j = jobById[m[1]]; const g = j?.gate; const files = g?.kind === 'commit' ? g.files : []; return json(r, { job: m[1], head: 'a1b2c3d', commit: g?.kind === 'commit' ? g : undefined, view: 'commit', files: files.length ? [...files, 'docs/img/logo.png', 'docs/img/chart.png', 'docs/img/banner.png', 'docs/README.md'] : files, others: [], diff: files.length ? C.diff + imageDiff() : C.diff }); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/diff\/source$/))) { const p = url.searchParams.get('path') ?? ''; return json(r, { path: p, rev: 'a1b2c3d', text: p.endsWith('README.md') ? README : '' }); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/image$/))) { const p = url.searchParams.get('path') ?? ''; const side = url.searchParams.get('side') === 'old' ? 'old' : 'new'; const b = imageOf(p, side); if (!b) { r.statusCode = 404; return json(r, { error: { code: 'not_found', message: 'no such image' } }); } r.setHeader('content-type', IMAGES[p.replace(/^\.\//, '')].type); r.setHeader('X-Xherd-Blob', blobOf(b)); return r.end(b); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/actions$/))) return json(r, actionsView(m[1]));
    if ((m = k.match(/^\/jobs\/([^/]+)\/push$/)) && q.method === 'POST') return json(r, { job: { ...(jobById[m[1]] ?? {}), events } });
    if ((m = k.match(/^\/jobs\/([^/]+)\/actions\/([^/]+)\/log$/))) return json(r, { log: C.actionLog, last: (ACTIONS[m[1]] ?? []).find((x) => x.def.id === m[2])?.last ?? null });
    if ((m = k.match(/^\/jobs\/([^/]+)\/actions\//)) && q.method !== 'GET') return json(r, { job: { ...(jobById[m[1]] ?? {}), events } });
    if ((m = k.match(/^\/jobs\/([^/]+)\/checks\/log$/))) return json(r, { name: url.searchParams.get('name') ?? '', log: C.checkLog, truncated: false });
    if ((m = k.match(/^\/jobs\/([^/]+)\/fix-checks$/)) && q.method === 'POST') { const j = jobById[m[1]]; if (j) j.status = 'running'; return json(r, { job: { ...(j ?? {}), events } }); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/permissions\/([^/]+)$/)) && q.method === 'POST') { answerPermission(m[1]); return json(r, {}); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/send$/)) && q.method === 'POST') { const j = jobById[m[1]]; if (j) { j.status = 'running'; delete j.choices; } return json(r, { job: { ...(j ?? {}), events } }); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/questions\/[^/]+$/)) && q.method === 'POST') { const j = jobById[m[1]]; if (j) { j.status = 'running'; j.waiting = []; } return json(r, {}); }
    if ((m = k.match(/^\/jobs\/([^/]+)\/files$/)) && q.method === 'POST') {
      // Uploads: answer where each file would be stored; the bytes are dropped.
      const parts = []; q.on('data', (c) => parts.push(c));
      q.on('end', () => {
        const names = [...Buffer.concat(parts).toString('latin1').matchAll(/filename="([^"]*)"/g)].map((x) => x[1].replace(/[^A-Za-z0-9._-]/g, '-').replace(/^\.+/, '') || 'file');
        json(r, { paths: names.map((n) => `${jobById[m[1]]?.workdir ?? '/work'}/.xherd/uploads/${n}`) });
      });
      return;
    }
    if ((k === '/jobs' || /^\/agents\/[^/]+\/jobs$/.test(k)) && q.method === 'POST') {
      // Create: JSON, or multipart (a `job` JSON part plus `files` parts, whose bytes are dropped); same answer for both.
      const parts = []; q.on('data', (c) => parts.push(c));
      q.on('end', () => {
        const raw = Buffer.concat(parts); let body = {};
        try {
          if (/multipart\//.test(q.headers['content-type'] ?? '')) {
            const part = raw.toString('latin1').match(/name="job"[^]*?\r\n\r\n([^]*?)\r\n--/);
            body = part ? JSON.parse(Buffer.from(part[1], 'latin1').toString('utf8')) : {};
          } else body = JSON.parse(raw.toString('utf8') || '{}');
        } catch { r.statusCode = 400; return json(r, { error: { code: 'usage', message: 'the job part is not JSON' } }); }
        const name = String(body.name || `job-${JOBS.length + 1}`);
        if (jobById[name]) { r.statusCode = 409; return json(r, { error: { code: 'exists', message: `a job named ${name} exists` } }); }
        const created = job({ name, ticket: body.ticket || 'DEMO-1', repo: 'web-store', flow: FLOWS[body.flow] ? body.flow : 'feature', stage: null, status: 'queued', ago: 0 });
        JOBS.unshift(created); jobById[name] = created;
        json(r, { job: created });
      });
      return;
    }
    if ((m = k.match(/^\/jobs\/([^/]+)$/))) return json(r, { ...(jobById[m[1]] ?? {}), events });
    if (k === '/jobs/tax-rounding/findings') return json(r, { findings: FINDINGS });
    if (/^\/jobs\/[^/]+\/open-targets$/.test(k)) {
      const path = url.searchParams.get('path');
      const at = `/home/me/work/web-store${path ? `/${path.split('/').map(encodeURIComponent).join('/')}` : ''}`;
      return json(r, { targets: [
        { id: 'vscode', label: 'VS Code', kind: 'url', url: `vscode://file${at}` },
        { id: 'cursor', label: 'Cursor', kind: 'url', url: `cursor://file${at}` },
        { id: 'zed', label: 'Zed', kind: 'url', url: `zed://file${at}` },
        { id: 'files', label: path ? 'Show in Finder' : 'Finder', kind: 'run' },
        ...(path ? [{ id: 'link:idea', label: 'IntelliJ IDEA', kind: 'url', url: `idea://open?file=${at}` }] : []),
      ] });
    }
    if (/^\/jobs\/[^/]+\/(viewed|findings|memory|agent-memory|ticket|ticket-status)$/.test(k)) return json(r, { viewed: {}, targets: [], findings: [], current: '', proposed: null, text: '' });
    return json(r, {});
  }
  let f = path.join(DIST, u === '/' ? 'index.html' : u);
  if (!fs.existsSync(f) || fs.statSync(f).isDirectory()) f = path.join(DIST, 'index.html');
  r.setHeader('content-type', mime[path.extname(f)] ?? 'application/octet-stream'); r.end(fs.readFileSync(f));
});
// websockets: /ws stays quiet; /ws/term/<job> paints a short fake session.
function frame(buf, op = 0x82) { const n = buf.length; const h = n < 126 ? Buffer.from([op, n]) : Buffer.from([op, 126, n >> 8, n & 255]); return Buffer.concat([h, buf]); }
srv.on('upgrade', (q, s) => {
  const k = crypto.createHash('sha1').update(q.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  s.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + k + '\r\n\r\n');
  s.on('error', () => {});
  if (q.url.includes('/ws/term/')) {
    let b = Buffer.from(q.url.includes('session=act-dev') ? C.devServer : C.terminal); while (b.length) { s.write(frame(b.subarray(0, 4000))); b = b.subarray(4000); }
    // Echo what is typed (or pasted, such as uploaded paths) so the fake session shows it.
    s.on('data', (d) => { for (const p of unmask(d)) if (p[0] !== 0x7b) s.write(frame(p)); });
  }
  if (q.url.includes('/ws/chat/')) chatSocket(q.url.match(/\/ws\/chat\/([^/?]+)/)?.[1], s);
});
// Client frames are masked; this reads the simple ones the UI sends (one frame per message, no fragments).
function unmask(buf) {
  const out = []; let i = 0;
  while (i + 2 <= buf.length) {
    let n = buf[i + 1] & 127, o = i + 2;
    if (n === 126) { n = buf.readUInt16BE(o); o += 2; } else if (n === 127) { n = Number(buf.readBigUInt64BE(o)); o += 8; }
    const mask = buf.subarray(o, o + 4); o += 4;
    const p = Buffer.from(buf.subarray(o, o + n)); for (let k = 0; k < p.length; k++) p[k] ^= mask[k & 3];
    if ((buf[i] & 15) <= 2) out.push(p);
    i = o + n;
  }
  return out;
}
// The chat of search-filters: the replay, then the live events one by one, ending at a permission card.
// Answering it (POST /permissions/p1) streams the rest to the open chats.
const chats = new Set(); let seq = 0; const log = [];
const push = (e) => { const ev = { seq: ++seq, at: Date.now(), session: 's1', ...e }; log.push(ev); for (const s of chats) s.write(frame(Buffer.from(JSON.stringify({ type: 'event', event: ev })), 0x81)); };
C.chat.replay.forEach(push);
let streamed = false;
function chatSocket(id, s) {
  const send = (o) => s.write(frame(Buffer.from(JSON.stringify(o)), 0x81));
  send({ type: 'hello', unknown: 0 });
  if (id !== 'search-filters') return send({ type: 'replayed' });
  for (const ev of log) send({ type: 'event', event: ev });
  send({ type: 'replayed' });
  chats.add(s); s.on('close', () => chats.delete(s));
  if (!streamed) { streamed = true; C.chat.live.forEach((e, i) => setTimeout(() => push(e), 1200 * (i + 1))); }
}
function answerPermission(id) {
  const j = jobById[id]; if (!j?.waiting?.length) return;
  j.waiting = []; C.chat.after.forEach((e, i) => setTimeout(() => push(e), 700 * (i + 1)));
}
srv.listen(PORT, '127.0.0.1', () => console.log(`demo xherd on http://127.0.0.1:${PORT}/`));
