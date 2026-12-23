# Deply

**Deploy your apps. Not your infrastructure.**

[![CI](https://github.com/mati9012/deply/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/mati9012/deply/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/mati9012/deply)](https://github.com/mati9012/deply/releases/latest)
[![License](https://img.shields.io/github/license/mati9012/deply)](LICENSE)

[Polska wersja](README.pl.md)

Deply is a self-hosted deployment platform for your own VPS. Point it at a GitHub repository with a Dockerfile or a Compose file. It builds the image in a sandbox, starts the container, waits for its health check and only then sends it traffic. Everything runs on your server: one binary, PostgreSQL and rootless Docker.

![Overview of applications and databases in the Deply panel](docs/images/overview.en.png)

[Install](#install) · [Features](#features) · [Before production](#before-production) · [API](#api) · [Architecture](docs/architecture.md) · [Security](SECURITY.md)

## Screenshots

| | |
| --- | --- |
| ![The live version serves visitors until the new one passes its health check](docs/images/deployment.en.png)<br>The live version serves visitors until the new one passes its health check | ![Address, live version and usage of an application](docs/images/application.en.png)<br>Address, live version and usage of an application |
| ![Live logs with secrets masked](docs/images/logs.en.png)<br>Live logs with secrets masked | ![A private PostgreSQL database and its backups](docs/images/database.en.png)<br>A private PostgreSQL database and its backups |

The screenshots show the real panel with sample data. `npm --prefix apps/web run screenshots` makes them again.

## Features

**Deploying**

- Public and private GitHub repositories, picked from a list or pasted as a link
- A Dockerfile, or several services from a Docker Compose file, with their own addresses if you want them
- New commits deployed within about a minute after a push, switched on per application
- Zero-downtime switching: a version that fails its health check never receives traffic
- Restoring one of the 3 previous versions without a build, and cancelling a deployment
- Images from private registries

**Running**

- One domain for the server gives every new application its own HTTPS address, such as `app.example.com`
- Your own domains with DNS checks and automatic certificates, and a test address for a server without a domain
- Environment variables, encrypted secrets that cannot be read back, and uploading a `.env` file
- Live logs with search and levels, CPU and memory over the last hour
- PostgreSQL databases on private networks, with encrypted daily backups, restoring and downloading
- Backups of the data of Compose applications on demand
- Recovery of applications and interrupted deployments after a restart, and cleanup of old images

**Security**

- Rootless Docker, builds in disposable unprivileged containers with CPU, memory and time limits
- A panel that is private by default and can be public only with two-factor login
- Accounts for people you trust, with required two-factor login and their own GitHub connection
- A firewall that keeps applications away from private networks and cloud metadata
- An audit log, and releases verified against the workflow that built them

The panel is in English and Polish and works on a phone.

## Install

You need a server with Ubuntu 22.04 or newer that does not run anything in Docker yet. Run on it:

```bash
curl -fsSL https://github.com/mati9012/deply/releases/latest/download/install.sh -o install.sh && sudo bash install.sh
```

The script checks that the release was built by this repository on GitHub, creates a user `deply` without administrator rights, installs rootless Docker, PostgreSQL and the firewall, and starts Deply. At the end it prints how to open the panel and a setup code. The panel is reachable only through an SSH tunnel until you make it public in the panel, which needs a server domain and two-factor login. Open ports 80 and 443 in the firewall of your provider if you want public applications.

Run the same command to update. Settings and data stay, and the database of Deply is saved to `/home/deply/.local/state/deply/before-update.sql` first.

These commands run on the server as the user `deply`. Put one of them in place of `setup`:

```bash
sudo -iu deply bash -c 'set -a; . ~/deply/.env; ~/.local/bin/deply setup'
```

| Command | Purpose |
| --- | --- |
| `setup` | A new setup code for a server without an owner |
| `reset-password` | A new password when the owner forgot theirs |
| `reset-two-factor` | Turns off two-factor login of the owner after a lost phone, and makes the panel private |

## Accounts

The owner can let other people into the panel under **Accounts**. You choose the email and the first password and pass them on yourself. The person has to turn on two-factor login before the panel shows anything.

| | Owner | Other accounts |
| --- | --- | --- |
| Applications, secrets, databases, backups, registries | Everything | Everything |
| GitHub | Own connection | Own connection, never the one of the owner |
| Compose files that ask for access to the server | Yes | No |
| Accounts, server domain, public panel | Yes | No |

When you remove an account, the person loses access right away and their applications keep running. If they lose their phone or password, remove the account and create it again.

## Before production

Deply is young and has one maintainer, so plan for the day something goes wrong:

- **Copy your data off the server.** Backups stay on the same server and Deply does not send them anywhere. Download the ones you need from the panel, or copy these files yourself:
  - `/home/deply/.local/state/deply/secret.key`, without which secrets and backups cannot be opened
  - `/home/deply/.local/state/deply/backups`
  - a dump of the database of Deply, such as the one made before an update
- **Turn on two-factor login** in your account, even if the panel stays private.
- **Deploy only repositories you trust.** A Compose file may ask for full control of the server, and Deply grants it.
- **Hide unfinished applications.** With a server domain, new applications are public as soon as they are deployed.
- **Watch your applications from outside.** Deply shows their state in the panel but does not send alerts, so point an uptime monitor at their addresses.

Deply runs on one server. Every account sees all applications: there are no permissions per project, no automatic backups outside the server and no alerts. [Security](SECURITY.md#known-limits) lists every known limit.

## Run it locally

You need Rust, Node.js 22 or newer, Docker and `openssl`. On Ubuntu, `scripts/setup-rootless-docker.sh` replaces the system Docker service with rootless Docker, so do not run it on a machine that already hosts containers. Then run `scripts/setup-firewall.sh`, so that applications cannot reach your private network and the metadata of the cloud.

1. Copy `.env.example` to `.env`. Put the same password in `DEPLY_POSTGRES_PASSWORD` and `DATABASE_URL`. `openssl rand -hex 24` makes a good one. The key that encrypts secrets is created on the first start in `~/.local/state/deply/secret.key`, or at `DEPLY_SECRET_KEY_FILE`. Back it up together with the database: without it Deply does not start and backups cannot be opened. Backups of application databases are written to `~/.local/state/deply/backups`, or to `DEPLY_BACKUP_DIRECTORY`. To use domains, set `DEPLY_SERVER_ADDRESS` to the public IPv4 address of the server; Deply then listens on ports 80 and 443.
2. Set `DEPLY_DOCKER_SOCKET`, for example to `/run/user/1000/docker.sock`. Docker Desktop is not rootless, so on a development machine also set `DEPLY_ALLOW_ROOTFUL_DOCKER=true`.
3. Build the panel, then start PostgreSQL and the server:

```bash
npm --prefix apps/web ci --ignore-scripts
npm --prefix apps/web run build
docker compose up --detach --wait
set -a && source .env && set +a && cargo run -- server
```

To keep Deply running on a server after you log out and after a reboot, build it with `cargo build --release --locked` and run `scripts/install-service.sh` instead of the last command. It installs a systemd user service that restarts Deply if it stops. Run both again to update.

4. In another terminal, create a setup code and open the printed address in Chrome or Firefox. Safari may reject the secure session cookie on plain `http://localhost`:

```bash
set -a && source .env && set +a && cargo run -- setup
```

5. Create the owner account and deploy your first application, for example `traefik/whoami` from branch `master` on port `80`.

The same works without the panel:

```bash
API=http://localhost:8080/api/v1
JSON='content-type: application/json'
curl -c cookies -H "$JSON" $API/auth/register -d '{"setup_code":"CODE","email":"you@example.com","password":"at least 12 characters"}'
curl -b cookies -H "$JSON" $API/projects -d '{"name":"demo"}'
curl -b cookies -H "$JSON" $API/projects/PROJECT_ID/apps -d '{"name":"whoami","repository":"traefik/whoami","branch":"master","port":80,"health_path":"/health"}'
curl -b cookies -X POST $API/apps/APP_ID/deploy
curl -b cookies $API/deployments/DEPLOYMENT_ID
curl -H 'Host: whoami.demo.localhost' http://localhost:8081
```

## API

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/health` | Server health |
| POST | `/api/v1/auth/register` | Create the owner account |
| POST | `/api/v1/auth/login` | Sign in |
| POST | `/api/v1/auth/logout` | Sign out |
| GET | `/api/v1/auth/session` | Current session |
| POST | `/api/v1/auth/two-factor` | Start two-factor login; `/confirm` turns it on, `/disable` turns it off |
| PUT | `/api/v1/auth/password` | Change the password and sign out other sessions |
| GET, POST | `/api/v1/accounts` | List and create accounts; owner only |
| DELETE | `/api/v1/accounts/{id}` | Remove an account; owner only |
| PUT | `/api/v1/server/panel` | Make the panel public or private |
| GET, POST | `/api/v1/projects` | List and create projects |
| GET, POST | `/api/v1/projects/{id}/apps` | List and create applications |
| GET | `/api/v1/apps` | All applications with status, usage and latest deployment |
| GET, PUT, DELETE | `/api/v1/apps/{id}` | Application details and settings; DELETE removes it with its data and backups, and its project if nothing is left in it |
| PUT | `/api/v1/apps/{id}/deploy-on-push` | Switch deploying on push |
| GET | `/api/v1/apps/{id}/status` | Container state, start time and restarts |
| GET | `/api/v1/apps/{id}/metrics` | CPU and memory over the last hour |
| POST | `/api/v1/apps/{id}/start`, `stop`, `restart` | Control the live version; 202 when it takes longer than 15 seconds |
| GET | `/api/v1/apps/{id}/logs` | Live application logs over WebSocket |
| GET | `/api/v1/apps/{id}/environment` | Variables, and names of secrets without their values |
| PUT, DELETE | `/api/v1/apps/{id}/environment/{name}` | Set or remove a variable or a secret |
| POST | `/api/v1/apps/{id}/domains` | Add a domain |
| GET | `/api/v1/domains` | Every domain and its state |
| POST | `/api/v1/domains/{id}/check` | Check DNS and the certificate now |
| DELETE | `/api/v1/domains/{id}` | Remove a domain |
| PUT, DELETE | `/api/v1/server/domain` | Set or remove the domain of the server |
| PUT | `/api/v1/apps/{id}/visibility` | Publish the application under the server domain or hide it |
| POST | `/api/v1/projects/{id}/databases` | Create a PostgreSQL database |
| GET | `/api/v1/databases` | Every database with status and usage |
| GET, DELETE | `/api/v1/databases/{id}` | Size, connected applications and backups; DELETE removes a database no application uses, with its backups |
| PUT, DELETE | `/api/v1/databases/{id}/apps/{application_id}` | Connect or disconnect an application |
| POST | `/api/v1/databases/{id}/backups` | Back up now |
| POST | `/api/v1/databases/{id}/backups/{backup_id}/restore` | Restore a backup |
| GET | `/api/v1/databases/{id}/backups/{backup_id}/download` | Download a decrypted backup |
| GET, POST | `/api/v1/apps/{id}/backups` | Backups of the application data, back up now |
| POST | `/api/v1/apps/{id}/backups/{backup_id}/restore` | Restore the application data |
| GET | `/api/v1/apps/{id}/backups/{backup_id}/download` | Download a decrypted backup |
| POST | `/api/v1/apps/{id}/deploy` | Deploy, with an optional `Idempotency-Key` |
| GET | `/api/v1/apps/{id}/deployments` | Deployment history |
| GET | `/api/v1/deployments` | Recent deployments of every application |
| GET | `/api/v1/deployments/{id}` | Deployment details |
| GET | `/api/v1/deployments/{id}/stages` | When each stage started |
| POST | `/api/v1/deployments/{id}/cancel` | Cancel before traffic is switched |
| POST | `/api/v1/deployments/{id}/restore` | Deploy this version again without a build |
| GET | `/api/v1/deployments/{id}/logs?after=0` | Deployment log |
| GET, POST, DELETE | `/api/v1/github` | The GitHub connection of your account: show, finish, remove |
| POST | `/api/v1/github/registration` | Start connecting GitHub |
| GET | `/api/v1/github/repositories` | Repositories Deply can read |
| GET, PUT | `/api/v1/registries` | List and save logins to private image registries |
| DELETE | `/api/v1/registries/{id}` | Remove a login |
| GET | `/api/v1/apps/{id}/services` | State of each service of a Compose file |
| GET | `/api/v1/server` | CPU, memory and disk of the server |
| GET | `/api/v1/ws` | Live events over WebSocket |

## More

- [Architecture and decisions](docs/architecture.md)
- [Security](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

Licensed under [AGPL-3.0-only](LICENSE).
