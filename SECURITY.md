# Security

[Polska wersja](SECURITY.pl.md)

## Report a vulnerability

Use **Report a vulnerability** in the Security tab of this repository. Do not open a public issue. Only the latest `main` is supported.

## Threat model

Deply assumes that API clients, repositories, Dockerfiles, built images and running applications may be hostile. It trusts the server administrator, PostgreSQL, the Docker daemon and the pinned Caddy, PostgreSQL and BuildKit images.

## Safeguards

| Threat | Safeguard |
| --- | --- |
| Taking over a fresh server | Registration needs a 60-bit code created on the server. It works once, for 10 minutes and 5 attempts. The API listens only on a loopback address. |
| Password theft and guessing | Argon2id, 10 attempts per minute per address, the same work for unknown emails |
| Session theft | Random 256-bit tokens stored as SHA-256, `__Host-` cookies with `HttpOnly`, `Secure` and `SameSite=Strict`, 24-hour idle and 7-day total limits |
| CSRF and DNS rebinding | `Origin`, `Sec-Fetch-Site` and `Host` checks on requests |
| Server-side request forgery | Repositories are `owner/name` on github.com only. Redirects are never followed. |
| Hostile Dockerfile | A disposable rootless BuildKit container on its own network, without the Docker socket, host paths or server secrets, limited to 2 GB of memory, at most 2 CPUs, 1024 processes and 15 minutes |
| Hostile image replacing another | Images run by content ID, and Deply's own images are pinned to digests |
| Stolen database copy | Application secrets are encrypted with a key kept in a separate file with mode 600. The API never returns them. |
| Access to databases | No published ports, a separate network per application, random 256-bit passwords, and a role without superuser rights. Connections are limited to one project. |
| Stolen or changed backup | Backups are encrypted and authenticated with the same key, in files with mode 600. A changed file is rejected before any data is touched. |
| Domain abuse | A certificate is requested only after DNS points to this server. Unknown host names get 404, and local routes are not served publicly. |
| Compromised application | A private network per application, no published ports, all capabilities dropped except `CHOWN`, `SETGID` and `SETUID`, `no-new-privileges`, and memory, CPU and process limits |
| Traffic hijacking | The Caddy admin API listens only inside the Caddy container |
| Container escape | Rootless Docker is required. Deply refuses to start with a root daemon unless a development flag allows it. |
| Supply chain | Locked dependencies, `cargo deny`, pinned images and actions, secret scanning |

The end-to-end tests check most of these by trying to break them.

## Known limits

- Builds and applications can reach the internet and, through it, addresses the server can reach, such as private networks and cloud metadata. The installer will add firewall rules. Until then, do not deploy untrusted code on a server with access to a sensitive network.
- Build containers run without the default seccomp and AppArmor profiles because rootless BuildKit needs to create namespaces. Rootless Docker is the outer boundary.
- Anyone who controls the Docker daemon or runs as the Deply user can read application secrets, because containers need them in plain text. An application can also print its own secrets in a form Deply does not recognise.
- Every local user of the server can listen on ports from 80 up, because rootless Docker needs it.
- Build disk usage has no quota and old images are not removed yet.
- The attempt limit is kept in memory and counts by network address. Behind a reverse proxy, all clients would share one address.
- Backups are stored on the same server as the data, so they do not help when the whole server is lost.
- Database storage has no quota.
- Docker's default address pools allow about 30 networks per server. Each application and each database uses one.
