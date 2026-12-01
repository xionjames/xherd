// Web Push on this device (spec R9, R13, R16): the service worker `/sw.js`
// shows the notices the daemon pushes, also while no xherd page is open.

// Same key as `PUSH_KEY` in notices.svelte.ts (not imported: that module needs the browser's router).
const PUSH_KEY = 'xherd.push';

export type PushBlock = 'insecure' | 'unsupported' | 'install' | 'denied';
export interface PushEnv {
  secure: boolean;
  serviceWorker: boolean;
  pushManager: boolean;
  notification: boolean;
  permission?: NotificationPermission;
  ios: boolean;
  standalone: boolean;
}

export const PUSH_BLOCK_TEXT: Record<PushBlock, string> = {
  insecure: 'Push needs a secure page: open xherd over https (or at http://localhost).',
  unsupported: 'This browser does not support push notifications.',
  install: 'On an iPhone or iPad, add xherd to the Home Screen (Share → Add to Home Screen), open it from there, then turn push on.',
  denied: "Notifications are blocked for this site in the browser's settings.",
};

/** Pure. Why push cannot be turned on here, else null. The iPhone case comes before "unsupported": Safari only offers push to a home-screen app. */
export function pushBlock(env: PushEnv): PushBlock | null {
  if (!env.secure) return 'insecure';
  if (env.ios && !env.standalone) return 'install';
  if (!env.serviceWorker || !env.pushManager || !env.notification) return 'unsupported';
  if (env.permission === 'denied') return 'denied';
  return null;
}

/** This page's environment, for `pushBlock`. */
export function pushEnv(): PushEnv {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  const nav = typeof navigator === 'undefined' ? undefined : (navigator as Navigator & { standalone?: boolean });
  return {
    secure: typeof window === 'undefined' || window.isSecureContext !== false,
    serviceWorker: typeof navigator !== 'undefined' && 'serviceWorker' in navigator,
    pushManager: typeof window !== 'undefined' && 'PushManager' in window,
    notification: typeof Notification !== 'undefined',
    permission: typeof Notification !== 'undefined' ? Notification.permission : undefined,
    ios: /iPhone|iPad|iPod/.test(ua),
    standalone: !!nav?.standalone || (typeof matchMedia !== 'undefined' && matchMedia('(display-mode: standalone)').matches),
  };
}

/** Pure. The daemon's base64url public key as bytes (empty when it is not valid base64url). */
export function keyBytes(key: string): Uint8Array<ArrayBuffer> {
  try {
    const b = atob(key.replace(/-/g, '+').replace(/_/g, '/').padEnd(Math.ceil(key.length / 4) * 4, '='));
    return Uint8Array.from(b, (c) => c.charCodeAt(0));
  } catch {
    return new Uint8Array(0);
  }
}

/** Pure. The route of a link the service worker sends (`/#/inbox?item=…`), else null. */
export function hashOfOpen(url: unknown): string | null {
  if (typeof url !== 'string' || !url.startsWith('/#/')) return null;
  return url.slice(1);
}

const mirror = (on: boolean) => { try { localStorage.setItem(PUSH_KEY, on ? '1' : '0'); } catch { /* private mode */ } };

async function api<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(`/api/v1${path}`, {
    method,
    headers: body === undefined ? {} : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  const data = text ? JSON.parse(text) : {};
  if (!res.ok) throw new Error(data.error ?? data.message ?? res.statusText);
  return data as T;
}

const registration = () => navigator.serviceWorker.register('/sw.js', { scope: '/' });

/** Registers the worker and listens for its "open this" message (secure pages only). Call once at start. */
export function registerWorker() {
  if (typeof navigator === 'undefined' || !('serviceWorker' in navigator) || !window.isSecureContext) return;
  navigator.serviceWorker.addEventListener('message', (e: MessageEvent) => {
    if (e.data?.type !== 'xherd-open') return;
    const h = hashOfOpen(e.data.url);
    if (h) location.hash = h;
  });
  registration().catch(() => { /* push stays off */ });
}

/** Whether this browser holds a push subscription for xherd. */
export async function pushOn(): Promise<boolean> {
  if (pushBlock({ ...pushEnv(), permission: undefined })) return false;
  try {
    const reg = await navigator.serviceWorker.getRegistration('/');
    const on = !!(await reg?.pushManager.getSubscription());
    mirror(on);
    return on;
  } catch {
    return false;
  }
}

/** Asks for permission (call from a click), subscribes with the daemon's key and tells the daemon. Throws a readable message. */
export async function enablePush(): Promise<void> {
  const why = pushBlock(pushEnv());
  if (why) throw new Error(PUSH_BLOCK_TEXT[why]);
  if ((await Notification.requestPermission()) !== 'granted') throw new Error(PUSH_BLOCK_TEXT.denied);
  const { key } = await api<{ key: string }>('GET', '/push/key');
  const reg = await registration();
  await navigator.serviceWorker.ready;
  const sub = (await reg.pushManager.getSubscription()) ?? (await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(key) }));
  const j = sub.toJSON();
  await api('POST', '/push/subscriptions', { endpoint: sub.endpoint, keys: { p256dh: j.keys?.p256dh, auth: j.keys?.auth } });
  mirror(true);
}

/** Unsubscribes this browser and removes the subscription from the daemon. */
export async function disablePush(): Promise<void> {
  const reg = await navigator.serviceWorker.getRegistration('/');
  const sub = await reg?.pushManager.getSubscription();
  mirror(false);
  if (!sub) return;
  await api('DELETE', '/push/subscriptions', { endpoint: sub.endpoint });
  await sub.unsubscribe();
}
