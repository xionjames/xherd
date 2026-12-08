// A paired device (#230 part 2) has steering rights only: these helpers say what its UI offers.
// They mirror the daemon's list (`DEVICE_ACTIONS` in xherd-api) and must stay in step with it.

/** The job actions a device may run (the same list as the API). */
export const DEVICE_JOB_ACTIONS = [
  'send',
  'ask',
  'finish',
  'approve',
  'request-changes',
  'pause',
  'resume',
  'pr-check',
  'resolve-conflicts',
  'fix-checks',
  'push',
  'pick-flow',
  'promote',
  'memory-accept',
  'memory-dismiss',
] as const;

/** The code of a `/pair/<code>` route path, or undefined for any other path. */
export function pairCodeOf(path: string): string | undefined {
  const m = path.match(/^\/pair\/([^/]+)\/?$/);
  if (!m) return undefined;
  try {
    return decodeURIComponent(m[1]);
  } catch {
    return undefined;
  }
}

/** What the pairing screen prefills: the platform and the browser, e.g. "iPhone Safari" (at most 40 characters). */
export function defaultDeviceName(userAgent: string): string {
  const os = /iPhone/.test(userAgent)
    ? 'iPhone'
    : /iPad/.test(userAgent)
      ? 'iPad'
      : /Android/.test(userAgent)
        ? 'Android'
        : /Macintosh|Mac OS X/.test(userAgent)
          ? 'Mac'
          : /Windows/.test(userAgent)
            ? 'Windows'
            : /Linux/.test(userAgent)
              ? 'Linux'
              : '';
  // Order matters: Edge and Chrome UAs also say Safari, and Chrome on iOS says CriOS.
  const browser = /Edg(e|A|iOS)?\//.test(userAgent)
    ? 'Edge'
    : /Firefox\/|FxiOS\//.test(userAgent)
      ? 'Firefox'
      : /Chrome\/|CriOS\//.test(userAgent)
        ? 'Chrome'
        : /Safari\//.test(userAgent)
          ? 'Safari'
          : '';
  return [os, browser].filter(Boolean).join(' ').slice(0, 40) || 'My device';
}

/** Whether a device's UI offers a route: the Inbox, the Jobs list and a job's page, New job, the Board and the TODOs. */
export function deviceAllows(path: string): boolean {
  return path === '/' || path === '/inbox' || path === '/new' || path === '/board' || path === '/todos' || /^\/jobs\/[^/]+/.test(path);
}
