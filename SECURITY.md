# Security policy

## Supported versions

Only the latest release gets fixes. xherd is at 0.x: update before you report, in case the problem is already fixed.

## Reporting a vulnerability

[Report it privately on GitHub](https://github.com/xionjames/xherd/security/advisories/new); do not open a public issue. Say which part is affected (for example "approval gates" or "remote access"), your xherd version, whether you run Docker or native, and how to reproduce it. Remove tokens and private code from logs.

xherd is maintained by one person, so there is no promised response time.

## What counts

The [security model](doc/user/security.md) says what xherd protects and what it does not. A way around something it says is protected is a vulnerability: a job that approves its own gate, reads the daemon's secrets in the Docker install, or a web page that uses the local API. The limits it lists, such as no isolation between jobs and your files on a native install, are known.
