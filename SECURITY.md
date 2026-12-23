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
| Password theft and guessing | Argon2id, 10 attempts per minute per address, the same work for unknown emails. Changing the password needs the current one and, with two-factor login, a code. It ends every other session. `deply reset-password` works only on the server |
| Login with a stolen password | Optional two-factor login with codes from an authenticator app. A code works once, each account allows 10 tries in 15 minutes, and turning it on ends the other sessions |
| Session theft | Random 256-bit tokens stored as SHA-256, `__Host-` cookies with `HttpOnly`, `Secure` and `SameSite=Strict`, 24-hour idle and 7-day total limits |
| CSRF and DNS rebinding | `Origin`, `Sec-Fetch-Site` and `Host` checks on requests |
| Server-side request forgery | Repositories are `owner/name` on github.com only. Redirects are never followed. |
| Access to private repositories | A private GitHub App of the owner with read-only access to chosen repositories. Its key is encrypted like application secrets. Each build gets a token for one repository, sent only to github.com, hidden in the log and revoked after the build. |
| Theft of registry passwords | Encrypted like application secrets and never returned by the API. Each goes only to its own registry, and `RUN` steps of a build cannot see them. |
| An account that is not the owner | The owner creates it with their own password and code. Until it turns on two-factor login, the API answers only requests about the account itself. It cannot turn two-factor login off, manage accounts, or change the server domain and the public panel |
| GitHub of another account | Every connection belongs to one account. A repository is read with the connection of the account that chose it, and choosing another repository changes the account. Removing an account deletes its connection, and its applications read only public repositories until someone saves their settings |
| Taking over the server from another account | An application gets access to the server only if the owner chose its repository and no other account changed its source or variables since. Deply checks this before every start. Other accounts cannot change the source and variables of an application that has such access |
| Forged GitHub connection | A random one-time value, valid for an hour, ties the answer from GitHub to a request made in the panel |
| Mistakes in a Compose file | The owner decides what the file may do, so this is not a boundary: see the limits below. Without extra settings a service gets a small list of capabilities and `no-new-privileges`. Paths cannot leave the repository, ports are not published, and the log names every service that gets full control of the server. The proxy is not on the network with the service names, so a service cannot take over traffic of another application by its name. |
| Hostile Dockerfile | A disposable rootless BuildKit container on its own network, without the Docker socket, host paths or server secrets, limited to 2 GB of memory, at most 2 CPUs, 1024 processes and 15 minutes |
| Hostile image replacing another | Images run by content ID, and Deply's own images are pinned to digests |
| Stolen database copy | Application secrets are encrypted with a key kept in a separate file with mode 600. The API never returns them. |
| Access to databases | No published ports, a separate network per application, random 256-bit passwords, and a role without superuser rights. Connections are limited to one project. |
| Stolen or changed backup | Backups are encrypted and authenticated with the same key, in files with mode 600. A changed file is rejected before any data is touched. |
| Deleting by mistake | The panel asks for the name of the application or database. A database cannot be deleted while an application uses it or a backup is running. Every deletion is in the audit log |
| Domain abuse | A certificate is requested only after DNS points to this server. Unknown host names get 404, and local routes are not served publicly. |
| Compromised application | A private network per application, no published ports, all capabilities dropped except `CHOWN`, `SETGID` and `SETUID`, `no-new-privileges`, and memory, CPU and process limits |
| Traffic hijacking | The Caddy admin API listens only inside the Caddy container |
| Container escape | Rootless Docker is required. Deply refuses to start with a root daemon unless a development flag allows it. |
| Supply chain | Locked dependencies, `cargo deny`, pinned images and actions, secret scanning |

The end-to-end tests check most of these by trying to break them.

## Known limits

- Builds and applications can reach the whole internet. `scripts/setup-firewall.sh` blocks private networks and cloud metadata, where keys to the cloud account may be kept; without it they are reachable. Exceptions go to `~/.config/deply/allowed-networks`, one network per line; run `~/.config/deply/firewall.sh` after a change. The rules do not cover a service with `network_mode: host`, which uses the network of the server itself, and a service with the Docker socket can get around them.
- With rootless Docker every visitor of a public panel has the same address, so guessing by one of them can block login at the public address for a minute. Login through the SSH tunnel has its own limit.
- Build containers run without the default seccomp and AppArmor profiles because rootless BuildKit needs to create namespaces. Rootless Docker is the outer boundary.
- Anyone who controls the Docker daemon or runs as the Deply user can read application secrets, because containers need them in plain text. An application can also print its own secrets in a form Deply does not recognise.
- Every local user of the server can listen on ports from 80 up, because rootless Docker needs it.
- Services of a Compose file can call each other without limits, and get the capabilities `DAC_OVERRIDE` and `FOWNER` as well, because official database images need them to prepare their volumes.
- With a server domain, new applications are on the internet as soon as they are deployed, and certificates make their names public. Hide an application that has no login or an unfinished setup screen before deploying it.
- A Compose file can ask for the Docker socket, `privileged`, server directories or the host network, and Deply grants them. Such a service can read the data and secrets of every application and of Deply. Whoever can push to the deployed branch can therefore take over the user that runs Docker. Deploy only repositories you trust.
- Images may come from any registry, so a Compose file can make Docker call addresses in your network.
- A Dockerfile of any application can start from every private image that the saved registry logins can read.
- Values of `configs` and `secrets` are written into the container and stay there until it is removed.
- Volumes of a Compose file are backed up only on demand, have no size limit and stay on the server after the service is removed from the file. Deleting the application removes them.
- Every account can see and change all applications, databases, backups and registry logins, and can read a secret by deploying code that prints it. Create accounts only for people you trust with all of them.
- Deleting an application or a database also deletes its backups from the server. It cannot be undone. Shared volumes and folders of the server that a Compose file used stay.
- A Dockerfile can read the token of its own repository during the build. The token reads only that repository. After a cancelled build it is not revoked and expires within an hour.
- A build has no quota of its own. Builds and downloads of images stop when the server has less than 2 GB of free disk space.
- The attempt limit is kept in memory and counts by network address. Behind a reverse proxy, all clients would share one address.
- Backups are stored on the same server as the data, so they do not help when the whole server is lost. Download the ones you need.
- A downloaded backup is not encrypted. It contains all the data, including passwords and keys the application stores.
- Database storage has no quota.
- Docker's default address pools allow about 30 networks per server. Each application and each database uses one; an application from a Compose file uses two, one more for services with data, and one more during a deployment.
