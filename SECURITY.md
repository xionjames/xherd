# Security policy

## Supported versions

Only the latest release gets fixes. xherd is at 0.x: update before you report, in case the problem is already fixed.

## Reporting a vulnerability

There is no private reporting channel yet. Open a [GitHub issue](https://github.com/xionjames/xherd/issues/new) that says which part is affected (for example "approval gates" or "remote access") and your xherd version, and that you have details to share. Leave out the exploit, logs, tokens and any private code: the issue is public.

xherd is maintained by one person, so there is no promised response time.

## What counts

The [security model](doc/user/security.md) says what xherd protects and what it does not. A way around something it says is protected is a vulnerability: a job that approves its own gate, reads the daemon's secrets in the Docker install, or a web page that uses the local API. The limits it lists, such as no isolation between jobs and your files on a native install, are known.
