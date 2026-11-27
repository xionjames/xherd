# Remote access

xherd answers on loopback only. To open it from a phone or another computer on your own private network, put a small HTTPS proxy on the machine that runs xherd, tell xherd the name the browser will use (`trustedHosts`), and sign in once per browser with your user token. This page covers that setup; the rules behind it are in the [security model](security.md#remote-access-through-a-proxy).

Read [what this does not do](#what-this-does-not-do) before you turn it on.

## How it works

- The proxy runs on the same machine as the daemon and forwards to it. The daemon sees the request arrive from loopback (natively) or from the gateway the published port comes through (Docker), with the proxy's public name in `Host`.
- A request counts as *proxied* only when it comes from there **and** its `Host` is listed in `trustedHosts`. A proxied request never gets local rights by address: it needs a credential. Without one it gets 401, and the UI shows a sign-in screen.
- You sign in with the **user token**. xherd answers with a session cookie (`xherd_session`: `HttpOnly`, `Secure`, `SameSite=Strict`, 30 days) that is tied to that host. The cookie works only on proxied requests.
- A request from another site (any `Origin` that is not `https://<your host>`) is refused, websockets included. A cookie request that changes something must carry the matching `Origin`.
- After five wrong tokens in a minute, every proxied request that carries a credential gets 429 for a minute. Local requests are never limited.

## Set it up

### 1. Run the proxy

The proxy must **keep the `Host` header** the browser sent (the default of `tailscale serve` and of Caddy's `reverse_proxy`) and must terminate HTTPS: the session cookie is `Secure`, and xherd builds `https://` URLs for a trusted host.

#### Tailscale, native or Docker

On the machine that runs xherd, with Tailscale logged in and [HTTPS certificates enabled](https://tailscale.com/kb/1153/enabling-https) for your tailnet:

```sh
tailscale serve --bg 4740
tailscale serve status
```

`status` prints your name, for example `https://box.tail1234.ts.net`. That is the value for `trustedHosts` (without `https://`). Replace `4740` with `config.port`, or with `XHERD_PORT` in Docker.

- **Native:** `serve` forwards to `127.0.0.1:4740`; the daemon sees a loopback peer.
- **Docker:** compose publishes the port on the host's `127.0.0.1` only, so run `tailscale serve` on the **host**, not in the container. The daemon sees the gateway as the peer, which is the one address it already trusts as local.

Use `serve`, not `funnel`. Funnel puts the address on the public internet, and the user token would be the only thing in the way.

#### Caddy

```caddyfile
xherd.example {
    reverse_proxy 127.0.0.1:4740
}
```

Caddy keeps `Host` and adds `X-Forwarded-*`. Put the proxy behind something that only your devices can reach (a VPN or a private network). A Caddy site open to the internet has the same problem as Funnel. For a non-default port the name includes it: `xherd.example:8443`.

Do not use a proxy option that rewrites `Host` to `localhost` or `127.0.0.1`. See [the limit of the proxy-header guard](security.md#remote-access-through-a-proxy).

### 2. Tell xherd the name

Settings → General → Remote access: one host per line, then Save. It takes effect without a restart. Or in `config.json` (`trustedHosts`, see [Configuration](../reference/configuration.md)):

```json
{ "trustedHosts": ["box.tail1234.ts.net"] }
```

Write the name as the browser shows it: lower case, with a port only when it is not 443 (`xherd.example:8443`). `localhost`, loopback addresses, schemes, paths and wildcards are refused.

### 3. Sign in

Open `https://box.tail1234.ts.net` in the browser. The sign-in screen asks for the user token. Get it on the machine that runs xherd:

- **Native:** `xherd user-token` (or read `userToken` in `config.json`).
- **Docker:** `docker exec -u xherd-daemon xherd xherd user-token`. The token is in `config.json` in the daemon's volume, which only the daemon's user can read, so the command must run as that user.

Paste it. The browser stays signed in for 30 days. Settings → General → Remote access has **Sign out** while this browser holds a session.

## Take access away

- Remove the host from `trustedHosts`: its sessions are revoked, and adding the host back does not bring them back.
- Sign out in Settings, or `DELETE /api/v1/sessions` ([HTTP API](../reference/http-api.md#sessions)) to end every browser session.
- `xherd security check` shows a *Remote access* finding naming each trusted host.

## What this does not do

- A signed-in browser has the same rights as the local user: approving, running actions, everything. There are no per-device rights, no device list and no way to revoke one device yet.
- The user token cannot be rotated yet. Anyone who has it can sign in from a trusted host.
- Websockets that are already open survive a sign-out until they reconnect.
- Opening a folder or the terminal handler from a remote browser still opens it on the daemon's machine, not on yours.
- xherd does not serve HTTPS itself and does not bind beyond loopback. Changing `bind` is not a way to reach it remotely.
- The proxy-header guard is partial. xherd counts `Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `Via` and `Tailscale-*` headers as proxy headers; a proxy that rewrites `Host` to a local name and adds none of them looks local to the daemon.
