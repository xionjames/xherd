# Remote access

xherd answers on loopback only. To open it from a phone or another computer on your own private network, put a small HTTPS proxy on the machine that runs xherd, tell xherd the name the browser will use (`trustedHosts`), and sign in once per browser with your user token, or pair a phone with a one-time code so it becomes a remote control without access to settings, terminals or secrets. This page covers that setup; the rules behind it are in the [security model](security.md#remote-access-through-a-proxy).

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

Settings → Remote access: one host per line, then Save. It takes effect without a restart. Or in `config.json` (`trustedHosts`, see [Configuration](../reference/configuration.md)):

```json
{ "trustedHosts": ["box.tail1234.ts.net"] }
```

Write the name as the browser shows it: lower case, with a port only when it is not 443 (`xherd.example:8443`). `localhost`, loopback addresses, schemes, paths and wildcards are refused.

### 3. Sign in

Open `https://box.tail1234.ts.net` in the browser. The sign-in screen asks for the user token. Get it on the machine that runs xherd:

- **Native:** `xherd user-token` (or read `userToken` in `config.json`).
- **Docker:** `docker exec -u xherd-daemon xherd xherd user-token`. The token is in `config.json` in the daemon's volume, which only the daemon's user can read, so the command must run as that user.

Paste it. The browser stays signed in for 30 days. Settings → Remote access has **Sign out** while this browser holds a session.

## Pair a phone

A phone does not need your user token. Pair it with a one-time code and it becomes a **remote control** for the machine that runs xherd: everything it starts runs there, as it would from that machine's browser. It can:

- see your jobs, read the chat, the documents and any Markdown file of a job;
- approve, request changes, answer, send, ask, finish, pause and resume, and handle PR-comment decisions and TODOs;
- on a pull request, check it now, read a failing check's log, resolve conflicts, fix checks and push; pick the flow of a triage job and promote a `quick` job;
- accept or dismiss the shared-memory proposal (`AGENTS.md`) of a job;
- start new jobs (New job), from a known repository, a repository URL that xherd clones, or a new project.

It has no Settings, no terminals, no job actions (`xherd action`), no uploads or downloads, and cannot cancel a job, remove its worktree or change its mode, model or autonomy.

One limit guards against a lost phone turning every safety off: a job started from a phone never gets the tool permission `all`, whether asked for or coming from the settings or a saved agent. The New job form on a phone does not offer it, and the daemon refuses such a request (`device_limit`) before any worktree, branch or project is made; a repository given as a URL may already have been cloned or fetched by then. A job a phone started is recorded in its history as created by that device, with its name.

On the phone:

- The Documents tab shows the job's documents, and Approve sends the hashes of what you read, as on the desktop.
- A path in the chat to a Markdown file of the job opens in a viewer; other paths are plain text (the desktop keeps its download links).
- New job asks for a confirmation that lists the repository or new project, flow, runtime, autonomy and tool permissions before it starts the job.

1. Do step 1 and 2 above (a proxy and a trusted host). Pairing works only through a trusted host.
2. On the machine that runs xherd, open Settings → Remote access → Devices and press **Pair a device**, or run `xherd pair` (`xherd pair --host box.tail1234.ts.net` when several hosts are trusted; the first one is the default). You get a link, a QR code and the code. In Docker: `docker exec -u xherd-daemon xherd xherd pair`.
3. Scan the QR code with the phone (or open the link). The pairing screen asks for a device name (prefilled from the browser, 1–40 characters); press **Pair**.

The code works once, for 10 minutes, and only for the host it was made for. A new code replaces the previous one. The code lives in memory only: restarting the daemon drops it. A wrong code counts toward the same limit as wrong sign-in tokens (five in a minute, then 429 for a minute).

The phone's browser keeps the pairing in a cookie (`xherd_device`: `HttpOnly`, `Secure`, `SameSite=Strict`, kept for years). A device unused for 90 days is revoked the next time it is used. If a browser holds both a session and a device cookie, the device (fewer rights) wins.

## Install it on the phone

xherd is an installable web app (`/manifest.webmanifest`, icons and a service worker are served at the root, without credentials, so a browser can fetch them before you sign in). Open your trusted host on the phone, then:

- **iPhone / iPad (iOS 16.4 or later):** Share → **Add to Home Screen**, then open xherd from the home-screen icon. Safari only allows push to an installed app, so do this before turning push on.
- **Android (Chrome):** menu → **Install app** (or *Add to Home screen*).

The installed app opens on the Inbox, keeps the bar and sheets out of the notch and home bar, and lays out for a phone under 760 px: the Inbox is a list of what needs you (open cards with their waiting cards and a decision button), then due TODOs, then the other live jobs.

## Push notifications on the phone

Push reaches the phone when the app is closed. In the installed app (or a browser on a secure page), open the bell and turn on **Push to this device**; the browser asks for permission on that click. The bell says why it cannot be turned on: the page is not secure, the browser has no push, an iPhone needs the home-screen app first, or permission was denied.

- Push sends the same notices as the bell, plus `waiting`: the coding agent in the chat asks for a permission or asks a question (`<job>: wants to use <tool>` or `asks`, with a summary cut to 120 characters). Settings → Notifications → *Which ones* mutes a kind everywhere, push included.
- Tapping a notification opens the job (or the TODOs) in the app.
- While push is on for a browser, it does not also show its own in-page notification, so you do not get two. The bell list is unchanged.
- A paired device can turn push on. Revoking a device or session, removing its host or rotating the user token ends its subscriptions too.
- xherd keeps at most 50 subscriptions and drops one when the push service answers that it is gone.

What leaves the machine: the notice text, encrypted for that browser (Web Push, RFC 8291), sent by the daemon to the browser vendor's push service (Apple, Google, Mozilla or Microsoft), which relays it. Notices carry job names and the short reasons you see in the bell, never document, comment or diff contents. The vendor sees that a message was sent to a subscription and its size, not its text. Pushing needs the machine running xherd to reach the internet (outbound https); the phone needs no route to the machine for it.

## Take access away

- Remove the host from `trustedHosts`: its sessions are revoked, and adding the host back does not bring them back.
- Revoke a paired device in Settings → Remote access → Devices (Revoke). Its open websockets close within a second, and so do those of any session or device you revoke by the means below. Its push subscriptions are removed with it.
- Rotate the user token (Settings → Remote access → Devices → Rotate the user token, or `xherd user-token --rotate`): a new token is saved in `config.json` and the old one, every browser session and every device stop working. Sign in again with the new token (`xherd user-token`); the local UI reloads by itself. The CLI reads the new token from `config.json`.
- Sign out in Settings, or `DELETE /api/v1/sessions` ([HTTP API](../reference/http-api.md#sessions)) to end every browser session.
- `xherd security check` shows a *Remote access* finding naming each trusted host.

## What this does not do

- A browser signed in with the user token has the same rights as the local user: approving, running actions, everything. Only a paired device is limited, to remote control.
- A paired device is as safe as the phone. Anyone holding it can approve gates, push and start coding agents on your machine (never with tool permission `all`): revoke it when it is lost.
- There is no pairing without a trusted host (no LAN mode), no `xherd login` for the CLI, and no device with full rights.
- Opening a folder or the terminal handler from a remote browser still opens it on the daemon's machine, not on yours.
- xherd does not serve HTTPS itself and does not bind beyond loopback. Changing `bind` is not a way to reach it remotely.
- The proxy-header guard is partial. xherd counts `Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `Via` and `Tailscale-*` headers as proxy headers; a proxy that rewrites `Host` to a local name and adds none of them looks local to the daemon.
