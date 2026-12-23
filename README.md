# Deply

**Deploy your apps. Not your infrastructure.**

[Polska wersja](README.pl.md)

Deply is a self-hosted deployment platform for your own VPS. Point it at a Git repository with a Dockerfile and it builds the image in a sandbox, starts the container, waits for its health check and only then sends it traffic.

> Deply is in early development. The core works and is tested end to end. Do not run it in production.

## What works today

- Web panel in English and Polish, for desktop and phone, embedded in the server binary
- Owner account created with a one-time code, sessions and an audit log
- Projects and applications
- Deployments from public and private GitHub repositories with a Dockerfile, picked from a list or pasted as a link
- Deployment of new commits within about a minute after a push, switched on per application
- Several services from a Docker Compose file: the main one gets the address, chosen ones get their own, the others stay on a private network
- Builds in a disposable, unprivileged BuildKit container with CPU, memory and time limits
- Zero-downtime switching: a version that fails its health check never receives traffic
- Deployment history, build logs and live events over WebSocket
- Restoring an earlier version without a build, cancelling a deployment
- Stopping, starting and restarting applications
- Uploading a `.env` file; it is read in the browser and saved as secrets
- Environment variables and encrypted secrets that cannot be read back
- Live application logs with search and levels, secrets masked
- One domain for the server: every new application gets its own HTTPS address, such as `app.example.com`
- Your own domains with DNS checks and automatic HTTPS certificates
- PostgreSQL databases on private networks, with encrypted daily backups and restoring
- Backups of Compose application data on demand, with restoring and downloading
- CPU and memory of each application and database over the last hour, and the usage of the server
- Recovery of applications and interrupted deployments after a restart

## Not built yet

Deleting applications and databases, and automatic backups outside the server.

## Install

You need a server with Ubuntu 22.04 or newer that does not run anything in Docker yet. Run on it:

```bash
curl -fsSL https://github.com/mati9012/deply/releases/latest/download/install.sh -o install.sh && sudo bash install.sh
```

The script checks that the release was built by this repository on GitHub, creates a user `deply` without administrator rights, installs rootless Docker, PostgreSQL and the firewall, and starts Deply. At the end it prints how to open the panel and a setup code. The panel is reachable only through an SSH tunnel until you make it public in the panel, which needs a server domain and two-factor login. Open ports 80 and 443 in the firewall of your provider if you want public applications.

Run the same command to update. Settings and data stay, and the database is saved to `/home/deply/.local/state/deply/before-update.sql` first. For a new setup code:

```bash
sudo -iu deply bash -c 'set -a; . ~/deply/.env; ~/.local/bin/deply setup'
```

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
| PUT | `/api/v1/server/panel` | Make the panel public or private |
| GET, POST | `/api/v1/projects` | List and create projects |
| GET, POST | `/api/v1/projects/{id}/apps` | List and create applications |
| GET | `/api/v1/apps` | All applications with status, usage and latest deployment |
| GET, PUT | `/api/v1/apps/{id}` | Application details and settings |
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
| GET | `/api/v1/databases/{id}` | Size, connected applications and backups |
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
| GET, POST, DELETE | `/api/v1/github` | The GitHub connection: show, finish, remove |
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
