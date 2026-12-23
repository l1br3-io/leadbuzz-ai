# leadbuzz-ai

leadbuzz is a mobile-first lead CRM for solo sellers in SEA and Europe that captures leads from ads, web forms, and events into one inbox and buzzes the seller in seconds. Sellers open a lead card, reply from their own WhatsApp through a pre-filled deep link, and track status and notes in one place. This repository so far ships the core service foundation, sign-in, and the deployment: one Rust binary serving the JSON API, Postgres migrations, a background jobs worker, an installable React PWA shell, a seller's sign-in by an emailed link or with Google, and the scripts that put it on a server.

## Prerequisites

| Tool | Check | Notes |
|---|---|---|
| Rust 1.94+ (edition 2024) | `rustc --version && cargo --version` | Builds the server crate |
| Node.js and pnpm 12+ | `node --version && pnpm --version` | Builds and tests the PWA |
| `just` | `just --version` | Runs all build and gate recipes |
| `sqlx-cli` 0.9+ | `cargo sqlx --version` | Offline query metadata and migrations |
| PostgreSQL 18 (running locally) | `psql --version` | Local dev database and isolated test DBs |
| Playwright Chromium (for `just e2e`) | `pnpm --dir web exec playwright --version` | One-time browser install: `pnpm --dir web exec playwright install chromium` |
| `rclone` (for `scripts/check-deploy.sh`) | `rclone version` | Install on Ubuntu 24.04: `sudo apt install rclone`. See [Deploying](docs/deploy.md). |
| `shellcheck` (lints the shell scripts, as CI does) | `shellcheck --version` | Install on Ubuntu 24.04: `sudo apt install shellcheck` |

## Local Postgres setup

Create a local superuser role matching your OS user and the development database so `#[sqlx::test]` can create and force-drop isolated per-test databases:

```sh
sudo -u postgres createuser --superuser "$USER" && createdb leadbuzz_dev
psql -d leadbuzz_dev -tAc "select 1"
```

## Three commands to a running dev server

```sh
cp .env.example .env
pnpm --dir web install --frozen-lockfile
just dev
```

This starts the Rust API on `http://127.0.0.1:8080` and the Vite dev server on `http://127.0.0.1:5173` (proxying `/api` to `:8080`). Press `Ctrl-C` to stop both.

To run the full test and lint gate on a fresh checkout, point `DATABASE_URL` at your local dev database first:

```sh
export DATABASE_URL="postgres:///leadbuzz_dev?host=/var/run/postgresql"
just check
```

## Documentation

- [Getting started](docs/getting-started.md): full local setup, `.env`, database, commands, and repository layout.
- [Configuration](docs/configuration.md): every environment variable, default value, and validation rule.
- [Sign-in](docs/sign-in.md): the two ways a seller signs in, how to try it locally, and how to set up Google and Resend for production.
- [Leads](docs/leads.md): the inbox with its chips, counts, and search; the card with its five statuses, notes, and timeline; and where a lead's fields come from.
- [Lead form](docs/lead-form.md): the public page a lead fills in: where to find its link, how to share it, how to switch the form off, what the lead sees, and why a phone number needs a country code.
- [Deploying](docs/deploy.md): provisioning the server, deploying, the server report, rolling back, backups, and the restore runbook.

## License

[MIT](LICENSE)
