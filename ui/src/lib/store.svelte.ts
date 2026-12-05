// One global store: loaded from `GET /state`, kept live by `GET /ws`, fully
// reloaded on every (re)connect (design §13.1).
import { get, needsSignIn, sessionInfo } from './api';
import { pairCodeOf } from './device';
import { route } from './router.svelte';
import { loadChecks } from './setup.svelte';
import { setLinkRules } from './links';
import type { Job, AppState, AgentView } from './types';
import { addNotice, settle } from './notices.svelte';

export const app = $state<{
  state: AppState | null;
  error: string | null;
  connected: boolean;
  /** The daemon asked for a sign-in (401 `auth_required`): App shows the sign-in screen and the websocket stops retrying. */
  signIn: boolean;
  /** This browser is a paired device (#230): steering rights only, so App and the nav offer less. */
  device: boolean;
  /** The device's name, shown in the nav. */
  deviceName: string | null;
  /** The code of the `#/pair/<code>` route when the daemon asked for a credential: App shows the pairing screen, not sign-in (R4). */
  pairCode: string | null;
}>({ state: null, error: null, connected: false, signIn: false, device: false, deviceName: null, pairCode: null });

export async function reload() {
  try {
    app.state = await get<AppState>('/state');
    setLinkRules(app.state.trackerLinks ?? []);
    for (const a of app.state.jobs) settle(a);
    app.error = null;
    app.signIn = false;
    app.pairCode = null;
    // Not fatal: without it the UI stays in full mode and the daemon still refuses what a device may not do.
    sessionInfo().then((i) => {
      app.device = i.device;
      app.deviceName = i.name ?? null;
    }, () => {});
  } catch (e) {
    if (needsSignIn(e)) {
      const code = pairCodeOf(route.path);
      if (code) app.pairCode = code;
      else app.signIn = true;
    }
    app.error = (e as Error).message;
  }
}

export function upsertJob(a: Job) {
  const s = app.state;
  if (!s) return;
  const i = s.jobs.findIndex((x) => x.id === a.id);
  if (i >= 0) s.jobs[i] = a;
  else s.jobs.push(a);
  settle(a);
}

/** A deleted job (`job-deleted`) leaves the state. */
function dropJob(id: string) {
  const s = app.state;
  if (s) s.jobs = s.jobs.filter((x) => x.id !== id);
}

export function jobByName(idOrName: string): Job | undefined {
  return app.state?.jobs.find((a) => a.id === idOrName || a.name === idOrName);
}

type WsMsg = { type: 'job'; job: Job } | { type: 'job-deleted'; jobId: string } | { type: 'agents' } | { type: 'checks' } | { type: 'notify'; jobId: string; kind: string; text: string };

let retry = 500;
let opened = false;
let offlineTimer: ReturnType<typeof setTimeout> | undefined;

/** Load the state now, then keep it live over the websocket. */
export function start() {
  reload();
  connect();
}

function connect() {
  if (app.signIn || app.pairCode) return;
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  const ws = new WebSocket(`${proto}://${location.host}/api/v1/ws`);
  ws.onopen = async () => {
    retry = 500;
    clearTimeout(offlineTimer);
    app.connected = true;
    // The first load is done by start(); every reconnect reloads in full.
    if (opened) await reload();
    opened = true;
  };
  ws.onmessage = (ev) => {
    const m = JSON.parse(ev.data) as WsMsg;
    if (m.type === 'job') upsertJob(m.job);
    else if (m.type === 'job-deleted') dropJob(m.jobId);
    else if (m.type === 'agents') reloadAgents();
    else if (m.type === 'checks') loadChecks().catch((e) => console.error('checks', e));
    else if (m.type === 'notify') addNotice(m.jobId, m.kind, m.text);
  };
  ws.onclose = () => {
    // A short drop (tab waking up, a quick reconnect) is not worth the toast: show it after 3 s offline.
    clearTimeout(offlineTimer);
    offlineTimer = setTimeout(() => (app.connected = false), 3000);
    // Every retry without a session counts as a failed credential: sign-in ends with a page reload.
    if (app.signIn || app.pairCode) return;
    setTimeout(connect, retry);
    retry = Math.min(retry * 2, 10_000);
  };
}

/** The saved agents changed (`{"type": "agents"}`): fetch the list again. */
export async function reloadAgents() {
  try {
    const r = await get<{ agents: AgentView[] }>('/agents');
    if (app.state) app.state.agents = r.agents;
  } catch {
    // the next full reload brings them
  }
}

export const agentByName = (idOrName: string): AgentView | undefined =>
  app.state?.agents?.find((a) => a.id === idOrName || a.name === idOrName);
