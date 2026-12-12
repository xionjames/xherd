// HTTP calls to the daemon. Local browsers are trusted by address (design §7.2),
// so no token is sent.

import type { ProviderConnection, ProviderModels, ProviderPreset, ProviderTest, InstalledPlugin, Job, PluginCatalog, PluginPreview, PluginsList, PluginUpdatePreview, UploadResult } from './types';

export class ApiError extends Error {
  constructor(public status: number, public code: string, message: string) {
    super(message);
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  // A FormData goes as it is, with no content type: the browser adds the multipart boundary.
  const form = body instanceof FormData;
  const res = await fetch(`/api/v1${path}`, {
    method,
    headers: body === undefined || form ? {} : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : form ? body : JSON.stringify(body),
  });
  const text = await res.text();
  const data = text ? JSON.parse(text) : {};
  if (!res.ok) {
    throw new ApiError(res.status, data.code ?? 'http', data.error ?? data.message ?? res.statusText);
  }
  return data as T;
}

export const get = <T>(path: string) => call<T>('GET', path);
export const post = <T>(path: string, body?: unknown) => call<T>('POST', path, body ?? {});
/** POSTs a multipart body (the create routes with attached files, R1); refusals are `ApiError`s like `post`. */
export const postForm = <T>(path: string, form: FormData) => call<T>('POST', path, form);
export const put = <T>(path: string, body: unknown) => call<T>('PUT', path, body);
export const del = <T>(path: string) => call<T>('DELETE', path);

// Model providers (R10, R12). A secret is sent only when typed; an omitted one is kept and "" clears it.
export const providers = () => get<{ providers: ProviderConnection[] }>('/providers').then((r) => r.providers);
export const providerPresets = () => get<{ presets: ProviderPreset[] }>('/providers/presets').then((r) => r.presets);
export const providerCreate = (name: string, provider: string, values: Record<string, string>, secrets: Record<string, string>) =>
  post<ProviderConnection>('/providers', { name, provider, values, secrets });
export const providerUpdate = (name: string, provider: string, values: Record<string, string>, secrets: Record<string, string>) =>
  put<ProviderConnection>(`/providers/${encodeURIComponent(name)}`, { provider, values, secrets });
export const providerDelete = (name: string) => del<{ ok: boolean }>(`/providers/${encodeURIComponent(name)}`);
export const providerTest = (name: string) => post<ProviderTest>(`/providers/${encodeURIComponent(name)}/test`);
/** With a runtime, the names are the ones that runtime takes. */
export const providerModels = (name: string, runtime?: string) =>
  get<ProviderModels>(`/providers/${encodeURIComponent(name)}/models${runtime ? `?runtime=${encodeURIComponent(runtime)}` : ''}`);

// Installing plugins from a git URL (the CLI's `xherd plugin`). Install and
// update send back the digest the user saw in the preview.
export const pluginsList = () => get<PluginsList>('/plugins');
export const pluginCatalog = (q: string, refresh = false) =>
  get<PluginCatalog>(`/plugins/catalog?q=${encodeURIComponent(q)}${refresh ? '&refresh=1' : ''}`);
export const pluginPreview = (url: string, ref?: string, path?: string) =>
  post<PluginPreview>('/plugins/preview', { url, ref: ref || undefined, path: path || undefined });
export const pluginInstall = (url: string, digest: string, ref?: string, path?: string) =>
  post<InstalledPlugin>('/plugins/install', { url, ref: ref || undefined, path: path || undefined, digest });
export const pluginUpdatePreview = (name: string, ref?: string) =>
  post<PluginUpdatePreview>(`/plugins/${encodeURIComponent(name)}/update`, { ref: ref || undefined });
export const pluginUpdate = (name: string, digest: string, ref?: string) =>
  post<InstalledPlugin>(`/plugins/${encodeURIComponent(name)}/update`, { ref: ref || undefined, digest });
export const pluginRemove = (name: string, forget = false) =>
  del<{ name: string; forgot: boolean }>(`/plugins/${encodeURIComponent(name)}${forget ? '?forget=true' : ''}`);
/** One multipart request for all the files (R1); `onProgress` gets 0..1 while the body is sent. Refusals are `ApiError`s with the daemon's code. */
export function uploadFiles(jobId: string, files: File[], onProgress?: (fraction: number) => void): Promise<string[]> {
  return new Promise((resolve, reject) => {
    const form = new FormData();
    for (const f of files) form.append('files', f, f.name);
    const xhr = new XMLHttpRequest();
    xhr.open('POST', `/api/v1/jobs/${encodeURIComponent(jobId)}/files`);
    xhr.responseType = 'text';
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable && e.total > 0) onProgress?.(e.loaded / e.total);
    };
    xhr.onerror = () => reject(new ApiError(0, 'network', 'The connection to xherd failed'));
    xhr.onabort = () => reject(new ApiError(0, 'aborted', 'The upload was cancelled'));
    xhr.onload = () => {
      let data: { paths?: string[]; code?: string; error?: string; message?: string } = {};
      try {
        data = xhr.responseText ? JSON.parse(xhr.responseText) : {};
      } catch {
        // not JSON (a proxy's page): fall back to the status text
      }
      if (xhr.status >= 200 && xhr.status < 300) resolve((data as UploadResult).paths ?? []);
      else reject(new ApiError(xhr.status, data.code ?? 'http', data.error ?? data.message ?? (xhr.statusText || 'Upload failed')));
    };
    xhr.send(form);
  });
}

/**
 * One image of a job (`/jobs/{id}/image?…`, R1). SVG comes back as a `data:` URL, so it can only be drawn as an
 * `<img>` and never runs; raster images as a `blob:` URL (the caller revokes it). `blob` is the git blob id
 * (`X-Xherd-Blob`), empty when the header is missing. Refusals are `ApiError`s with the daemon's code.
 */
export async function getImage(path: string): Promise<{ url: string; blob: string }> {
  const res = await fetch(`/api/v1${path}`);
  if (!res.ok) {
    let data: { code?: string; error?: string; message?: string } = {};
    try {
      data = JSON.parse(await res.text());
    } catch {
      // not JSON (a proxy's page): fall back to the status text
    }
    throw new ApiError(res.status, data.code ?? 'http', data.error ?? data.message ?? res.statusText);
  }
  const blob = res.headers.get('X-Xherd-Blob') ?? '';
  const body = await res.blob();
  if (body.type === 'image/svg+xml' || res.headers.get('content-type')?.startsWith('image/svg+xml')) {
    const url = await new Promise<string>((resolve, reject) => {
      const r = new FileReader();
      r.onload = () => resolve(String(r.result));
      r.onerror = () => reject(new ApiError(0, 'read', 'The image could not be read'));
      r.readAsDataURL(body.type === 'image/svg+xml' ? body : new Blob([body], { type: 'image/svg+xml' }));
    });
    return { url, blob };
  }
  return { url: URL.createObjectURL(body), blob };
}

/** The URL that downloads `path` (absolute, or relative to the job's workdir) as a file. */
export const downloadUrl = (jobId: string, path: string) =>
  `/api/v1/jobs/${encodeURIComponent(jobId)}/files?path=${encodeURIComponent(path)}`;

/** A request through a trusted host without a valid session or token: the UI shows the sign-in screen (R5). */
export const needsSignIn = (e: unknown): boolean => e instanceof ApiError && e.status === 401 && e.code === 'auth_required';

/** Sign in with the user token; the daemon answers with the session cookie. A wrong token is `ApiError` `bad_token`. */
export const signIn = (token: string) => post<{ ok?: boolean }>('/session', { token });
/** Ends this browser's session and clears its cookie. */
export const signOut = () => del<unknown>('/session');
/** `session` is true when this browser is signed in with a cookie (so Settings shows "Sign out"); `device` when it is a paired device (steering rights only), with its `name`. */
export const sessionInfo = () => get<{ session: boolean; device: boolean; name?: string }>('/session');

/** A paired device has steering rights only: any other route answers 403 `steer_only`. */
export const isSteerOnly = (e: unknown): boolean => e instanceof ApiError && e.status === 403 && e.code === 'steer_only';

/** A paired device as Settings lists it (times in ms since the epoch). */
export interface DeviceInfo {
  id: string;
  name: string;
  host: string;
  pairedAt: number;
  lastSeen?: number | null;
}
/** A new one-time pairing code: `url` is what the phone opens, `qrSvg` its QR code (an SVG document). */
export interface PairCode {
  code: string;
  url: string;
  host: string;
  expiresAt: number;
  qrSvg: string;
}
/** Creates a pairing code (valid 10 minutes, one use; it replaces the previous one) for a trusted `host` (the first by default). */
export const pairDevice = (host?: string) => post<PairCode>('/devices/pair', host ? { host } : {});
/** The paired devices, oldest first. */
export const devices = () => get<{ devices: DeviceInfo[] }>('/devices').then((r) => r.devices);
/** Revokes a device and closes its websockets. */
export const revokeDevice = (id: string) => del<unknown>(`/devices/${encodeURIComponent(id)}`);
/** Rotates the user token: every device, session and the old token are revoked. The answer never carries the token. */
/** Starts a new auto-flow job from a done or cancelled one (`xherd continue`); `warning` says what was not carried over. */
export const continueJob = (id: string, body: { name?: string; prompt?: string; flow?: string; fromDefaultBase?: boolean } = {}) =>
  post<{ job: Job; warning?: string }>(`/jobs/${encodeURIComponent(id)}/continue`, body);

export const rotateUserToken = () => post<{ ok: boolean }>('/user-token/rotate');
/** Redeems a pairing code from the phone (a proxied request with no credential); the daemon answers with the device cookie. A wrong code is `ApiError` `bad_code`. */
export const redeemPair = (code: string, name: string) => post<{ ok: boolean }>('/pair', { code, name });

/** Re-executes the daemon in place; `waitForRestart` (restart.ts) polls `/api/v1/healthz` until it answers again. */
export const restartDaemon = () => post<{ restarting: boolean }>('/admin/restart');
