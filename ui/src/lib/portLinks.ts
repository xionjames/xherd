// Links to a job's own ports, in the sandbox (#192). A page at
// http://localhost:<port>/ is not reachable from the browser outside the
// container, so such a link is rewritten to the daemon's port-proxy origin,
// http://<port>-<job>.localhost:<daemon port>/ (Chrome resolves *.localhost).

/** Same rule as the Rust `check_name` (xherd-core `new.rs`). */
const NAME = /^[a-z0-9][a-z0-9-]{0,40}$/;
const LOOPBACK = new Set(['localhost', '127.0.0.1', '[::1]', '0.0.0.0']);
/** Ports a job owns from its `portBase` (`PORT_BLOCK` in the supervisor). */
const PORT_BLOCK = 10;

/** `url` through the port proxy when it is a plain `http` loopback URL on one
 * of `job`'s own ports and the daemon runs in the sandbox; otherwise `url`
 * unchanged. Path, query and hash are kept. `daemonPort` defaults to the page's. */
export function proxyUrl(
  url: string,
  job: { name: string; portBase?: number | null },
  sandbox: boolean | undefined,
  daemonPort?: string,
): string {
  const base = job.portBase;
  if (!sandbox || base == null || !NAME.test(job.name)) return url;
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return url;
  }
  if (u.protocol !== 'http:' || !LOOPBACK.has(u.hostname) || u.username || u.password) return url;
  const port = Number(u.port);
  if (!u.port || port < base || port >= base + PORT_BLOCK) return url;
  const dp = daemonPort ?? (typeof location === 'undefined' ? '' : location.port);
  return `http://${port}-${job.name}.localhost${dp ? ':' + dp : ''}${u.pathname}${u.search}${u.hash}`;
}
