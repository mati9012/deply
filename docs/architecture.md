# Architecture

[Polska wersja](architecture.pl.md)

Deply is a modular monolith: one binary with a web panel, an HTTP API and a deployment worker, PostgreSQL for state, and Docker for everything that runs.

```text
client ──> Deply API ──> PostgreSQL (state, job queue, audit log)
                              │
                       deployment worker ──> BuildKit sandbox ──> image
                              │
visitor ──> Caddy ──> application container (private network)
```

## Crates

| Crate | Responsibility |
| --- | --- |
| `core` | Identifiers, validated values, deployment state machine |
| `auth` | Password hashing, tokens, setup codes, two-factor codes, attempt limits |
| `database` | Migrations and every SQL query |
| `compose` | Reads Compose files and explains what cannot work |
| `git` | GitHub App client, resolves a GitHub branch to a commit |
| `secrets` | Key file and authenticated encryption |
| `runtime` | `ContainerRuntime` trait and its Docker implementation |
| `proxy` | Caddy configuration and health probes |
| `deployment` | Pipeline, retries, cancelling, recovery, application control, live events |
| `monitoring` | Application state, CPU and memory history, server usage |
| `api` | HTTP routes and request guards |
| `apps/web` | React panel, compiled to static files and embedded in the binary |
| `apps/server` | Configuration, the `server`, `setup`, `reset-password` and `reset-two-factor` commands, end-to-end tests |

## Deployment

```text
queued → preparing → building → built → starting → health_checking → switching_traffic → live
```

1. The API stores the deployment and its job in one transaction. A unique index allows one active deployment per application.
2. The worker resolves the branch to a commit through GitHub.
3. BuildKit clones that commit and builds it inside a disposable container. The repository never touches the server's disk outside the sandbox.
4. The image is streamed into Docker and from then on identified by its content ID.
5. The container starts on the application's private network. A separate Caddy route with an unguessable host name, used only for health checks, points to it.
6. After a successful response within 60 seconds, Caddy moves the public route to the new container. The old one keeps running for 5 more seconds, then stops. Caddy reads the address of each application from a file, so a new version only replaces that file. Reloading the configuration would drop open connections; it happens only when the list of host names changes, for example after the first deployment of an application or when a domain is added.
7. Any failure removes the new container and leaves the old one live. Infrastructure errors are retried up to 3 times. Build and health check failures are not.

A version that has been replaced has the status `successful`. Each deployment keeps its own port and health check path, so new settings apply from the next deployment and never affect the live version.

Deply numbers versions itself: `v0.1.0`, `v0.1.1` and so on. Restoring a version creates a new deployment that keeps the old version number and image, and goes straight from `preparing` to `starting`.

A deployment can be cancelled until `switching_traffic`. The worker stops the build or the new container and the old version stays live.

## Docker Compose

Deply reads the files inside the build sandbox: `compose.yaml`, `compose.yml`, `docker-compose.yaml` or `docker-compose.yml` in the root, or the path from the settings.

The owner of the panel owns the server, so in applications set up by the owner Deply accepts what the file asks for, including the Docker socket, server directories, `privileged` and host networks. The log names settings without an effect and services that get full control of the server.

| Setting | What Deply does |
| --- | --- |
| `image`, `build` | Builds in the sandbox, or downloads with every deployment. Images pinned to a digest are downloaded once. A service that uses the `image` name of a built service gets that build. |
| `include`, `extends`, `env_file`, `configs`, `secrets` | Work as in Compose with files from the repository. An `.env` file, or one that is not in the repository, is replaced with the environment set in the panel. |
| `${VARIABLE}` | Takes the value from the environment set in the panel. The main service gets the whole environment; the others get only what the file gives them. |
| `volumes` | Named and external volumes, server directories and paths from the repository |
| `ports` | Not published. The main service gets the address on the port from the settings, and services listed under more addresses get their own. |
| `networks`, `container_name`, `links` | One private network; names and aliases work as addresses |
| `privileged`, `cap_add`, `devices`, `network_mode`, `pid`, `security_opt`, `sysctls`, `ulimits`, `tmpfs`, `extra_hosts` and similar | Passed to Docker. Without them a service runs with fewer capabilities than the Docker default. A service with an address stays on the private network. |
| `restart`, `labels`, `logging`, `deploy`, `mem_limit` | No effect. Every service gets the limits from the settings, and the charts show the main service. |

A deployment stops only when the file cannot work: broken syntax, a missing service, volume or variable, or a path outside the repository.

The main service is the one from the settings, or the only one with `ports`. With several, services built from the repository come first, then the one that uses the port from the settings.

A path such as `./site` lives on one volume of the application. Every deployment copies the files from the repository there and leaves other files and the owners of existing directories alone, like `git pull`. All versions share these files; after a failed deployment Deply copies back the files of the live version.

Each version has its own network, so old and new services never mix. Services without a volume start next to the old ones, like any application. Services that keep data have one network for the whole application, so their addresses stay the same. Such a service keeps running between versions and joins the network of the new one. It restarts only when its image, settings or variables change, because two copies must not write to the same volume. The main service with a volume always restarts. If the new version fails, Deply brings back the previous definition. It cannot undo changes the new version made to the data.

The file and the image IDs are stored with the deployment without the values of variables, so restoring a version uses the current environment.

## GitHub

The owner connects GitHub from the panel. Deply sends GitHub a manifest of a private app with read access to code, and GitHub returns to `/github` in the panel with a one-time code. The panel passes the code to the API, which exchanges it for the key of the app. The owner then chooses repositories on GitHub.

For each build Deply asks whether the app can see the repository. If so, it creates a token limited to that repository and gives it to BuildKit; otherwise the repository is read as a public one. GitHub never has to reach the server, so this works with a panel on a loopback address.

Deploying on push also needs no address: Deply asks for the newest commit of the branch every minute and deploys it if it has not seen it before. Restoring an earlier version is not undone, a failed commit is not retried, and a stopped application waits until it is started. Private repositories use about 180 requests an hour each out of the 5000 GitHub allows, so about 25 of them can be watched.

## Private images

The owner saves a login for each registry on the registries screen. The password is encrypted with the key of the server and tied to the address of the registry, and the API never returns it. Docker gets a login only when an image comes from exactly that address. Builds get all of them through `DOCKER_AUTH_CONFIG`, so that a Dockerfile can start `FROM` a private image; BuildKit does not pass them to `RUN` steps. Logins that expire after a few hours, such as those of Amazon ECR, have to be saved again.

## Panel

The panel is served from the same address as the API with a policy that allows only its own scripts, styles and fonts. It loads nothing from other servers. The setup screen is a separate address printed by `deply setup`, so no public route reveals whether the server already has an owner.

## Accounts

One account is the owner. The owner creates other accounts with an email and a first password. Such an account sees every application, database and registry, but its sessions open only its own login settings until two-factor login is on. Only the owner manages accounts, the server domain and the public panel.

Each application remembers two things: whose GitHub connection reads its repository, and whether the owner controls it. Choosing a repository links the application to the account that chose it. The owner controls an application if they chose its repository and no other account changed its source or variables later. Saving the settings gives the owner control back, but only over a repository they chose.

Before every start Deply lists the settings of the Compose file that reach outside the application: server directories, shared volumes, volume drivers, devices, `privileged`, extra capabilities, a weaker `security_opt`, other runtimes and namespaces of the server or other containers. If there are any and the owner does not control the application, or did not when the version was built, nothing starts and the live version stays.

Removing an account ends its sessions and deletes its GitHub connection. Its applications stay and lose the link, so an application never moves to the GitHub connection of the owner by itself.

## Environment

Variables are stored as text and secrets are encrypted with XChaCha20-Poly1305. The key lives in a separate file, so a database copy alone reveals nothing. Each value is bound to its application and name, so a value moved to another row does not decrypt. On start, Deply checks that the key belongs to the database and refuses to run without it.

Values are given to the container when it starts, never to the build. After a change, the panel offers a restart. Every line an application prints is masked before it leaves the runtime: values that were secret when the container started and have at least 6 characters are replaced.

## Domains

A new domain waits until every address in its DNS is the address of this server. Only then does Caddy learn about it and ask Let's Encrypt for a certificate, so a mistyped or foreign domain never uses up the limits. Deply checks DNS every minute and confirms the certificate by connecting to Caddy and verifying it like a browser would.

The owner can set one domain for the server and point `*.example.com` to it. Every new application is then public at `app.example.com`, and a Compose service with its own address at `api-app.example.com`. If the name is taken by another project, the address also contains the project: `app-project.example.com`. These are ordinary domains that Deply adds and removes itself, so DNS checks and certificates work the same way. Applications created before the server domain stay private until the owner publishes them, and any application can be hidden. The names `deply` and `deply-check` are reserved. Each address has its own certificate, and Let's Encrypt issues about 50 new ones per registered domain each week. Without a domain the panel offers a test address such as `203-0-113-10.sslip.io`, a free public service that turns the name into the address of the server. Many people share `sslip.io`, so browsers treat their sites as related to yours; use your own domain for real applications.

Every application gets its address in `DEPLY_URL`, and addresses of services in `DEPLY_URL_SERVICE`. Values set by the owner can contain them, for example `${DEPLY_URL_API}/v1`.

Local addresses and health check routes are served on a separate loopback port and cannot be reached through ports 80 and 443. The panel stays on a loopback address; open it through an SSH tunnel.

With a server domain and two-factor login the owner can also make the panel public at `deply.example.com`. Caddy then passes requests to a Unix socket in `~/.local/state/deply/panel`, which only the proxy container gets. Through it Deply answers only for that address, takes the address of the visitor from Caddy, and asks the database on every request whether the panel is still public. Two-factor login cannot be turned off while the panel is public, and `deply reset-two-factor` makes it private.

## Databases

Each database is a separate PostgreSQL 17 container with its own volume, limited to 512 MB of memory and one core. It has no published port. Connecting an application joins the database to the private network of that application and adds an encrypted `DATABASE_URL`; disconnecting removes both. Only applications of the same project can connect, each to one database.

Applications use the role `app`, which owns the database `app` but is not a superuser. The superuser has no password and works only inside the container. Deply never runs administrative commands inside the database of an application.

One worker prepares databases, makes backups and restores them. Its tasks are rows in PostgreSQL, so they continue after a restart. A backup is a compressed `pg_dump`, encrypted while it is written in blocks bound to the backup and their position, so a changed, shortened or reordered file does not open. Backups run every day at 03:00 UTC, and the last 7 of each kind (daily, manual, before a restore) are kept. A missed backup is made after the start, and a failed one is repeated every hour.

Restoring first checks the whole file and loads it into a new database next to the current one. Then Deply disconnects the applications, backs up the current data and swaps the two databases in one transaction. If anything fails earlier, the current data stays in place.

## Application data

The owner can back up the data of a Compose application on demand. Deply pauses every container that uses its volumes, so all of them are copied at the same moment, writes them as one `tar` archive encrypted like the database backups, and resumes the containers. A backup contains the named volumes of the application and the files it keeps next to the Compose file. Shared volumes and folders of the server are not included, because other programs may use them. The panel lists what is left out. A backup is not started when the disk has less free space than the data takes.

Restoring checks the whole file, stops the application, backs up the current data, replaces the contents of the volumes and starts the application again. If the archive cannot be unpacked, the current data is put back. The steps are saved in PostgreSQL: after a crash Deply finishes the restore before it starts the application or a new deployment, and it resumes containers that were left paused.

The owner can download any backup. Deply decrypts it on the way, so the file opens without Deply: `pg_restore` reads the database backups and `tar` the application backups.

## Deleting

Deleting an application removes its containers, networks, volumes and backup files, and then its rows in PostgreSQL in one transaction. If a step fails, the application stays in the panel and the owner deletes it again, because every step can be repeated. An application cannot be deleted during a deployment, a backup or a restore. Its images go with the next cleanup, which starts right away. A database can be deleted only after every application is disconnected from it. A project disappears with its last application or database. The audit log keeps every deletion.

## Live events

`/api/v1/ws` sends deployment changes, build log lines and application changes. It requires a session and the `Origin` of the panel, and closes within 15 seconds after the session ends. Clients that fall behind are disconnected and load the current state again.

`/api/v1/apps/{id}/logs` is a separate socket with the same checks. It sends the last 500 lines of the live container and then new ones, and moves to the next version after a deployment. Deply does not store these lines: Docker keeps them until the container is removed.

A CPU limit above the number of cores of the server is lowered to it, so Deply also works on a server with one core.

Containers are measured every 10 seconds. The last hour stays in memory and is lost when Deply restarts.

## Disk space

After every deployment and on start Deply removes images it built that are no longer needed. For each application it keeps the live version and the 3 versions before it; older ones stay in the history but cannot be restored. A downloaded image is removed only when a newer one took its tag and no kept version uses it. Images Deply did not build or download are never touched. A build or a download stops when less than 2 GB of disk space is free, so it cannot take the space running applications need.

## Recovery

On start, Deply puts interrupted jobs back in the queue, removes unfinished containers, starts missing live applications and reloads the Caddy routes. After a reboot Docker may give a service that keeps data its addresses in a different order; Deply notices this and starts the service again on its own network first. On a server Deply runs as a systemd user service installed by `scripts/install-service.sh`. A PostgreSQL lock allows only one server per database.

## Decisions

| Decision | Choice | Reason |
| --- | --- | --- |
| Docker access | Rootless Docker | The `docker` group is equivalent to root |
| Builds | A disposable BuildKit container per build | Isolation matters more than build cache |
| Build network | Internet access on a separate network | Builds need to download dependencies |
| Reverse proxy | Caddy | Automatic HTTPS later, no Docker socket needed |
| First start | One-time code, loopback only | Nobody else can claim the server first |
| Git sources | Repositories on github.com only | No SSRF |
| Private repositories | A GitHub App created by each account from a manifest | Read-only, limited to chosen repositories, no shared secret of Deply and no public route |
| Signing in with GitHub | Not supported | A stolen GitHub account must not open the server |
| Panel | React and Vite, embedded in the binary | One address, no CORS, no Node.js on the server |
| Panel languages | English and Polish | Chosen from the browser, remembered per device |
| Unfinished sections | Hidden | No dead links |
| Versions | Deply numbers them itself | Works without Git tags and writes nothing to GitHub |
| Live updates | WebSocket | One channel for statuses and logs |
| Metrics | Last hour in memory | No constant writes to the database |
| Secret key | A separate file readable only by Deply | A stolen database copy is useless without it |
| Ports 80 and 443 | `ip_unprivileged_port_start=80` set by the setup script | Works with rootless Docker without firewall rules |
| Installation | One script that downloads a release and verifies its Sigstore signature against the release workflow of this repository | A replaced file is refused even if the release page is taken over |
| Two-factor login | Codes from an authenticator app, and `deply reset-two-factor` on the server for a lost phone | The owner always has SSH access, so there are no recovery codes to keep safe |
| Other accounts | They see everything, with their own GitHub and required two-factor login | Simple rules for a few trusted people, and the GitHub of the owner stays private |
| Compose access to the server | Only in applications the owner controls | Another account could otherwise read every secret and GitHub key |
| Deleting | Everything goes, with the backups, after the name is typed | Nothing takes up the disk or stays readable after the owner deleted it |
| Forgotten password | `deply reset-password` on the server prints a random one | Works without email and without a public route |
| Database backups | On the server, encrypted with the secret key | No other service needed. They do not protect against losing the server; copies outside it come later |
| Restoring a backup | The current state is always backed up first | A wrong choice can be undone |
| License | AGPL-3.0-only | Hosted modifications stay open |
| Changes | Pull requests to a protected `main` | Nothing lands without green CI |

Rootless BuildKit inside rootless Docker needs at least 165536 subordinate user IDs. `scripts/setup-rootless-docker.sh` adds them.
