# Getting started

This guide walks through setting up a local checkout from scratch, configuring `.env`, preparing Postgres, running the dev servers, and finding your way around the repository.

## 1. Prerequisites

Verify each tool is installed before continuing:

```sh
rustc --version && cargo --version   # Rust 1.94+ (edition 2024)
node --version && pnpm --version     # Node.js + pnpm 12+
just --version                       # just command runner
cargo sqlx --version                 # sqlx-cli 0.9+
psql --version                       # PostgreSQL 18 client (server running locally)
```

If you plan to run the headless browser suite (`just e2e`), install Playwright's Chromium binary once after installing frontend dependencies:

```sh
pnpm --dir web exec playwright install chromium
```

## 2. Database

Local development and tests run against a real Postgres instance. Each `#[sqlx::test]` creates and force-drops an isolated scratch database, so your OS user needs a superuser role on the local cluster:

```sh
sudo -u postgres createuser --superuser "$USER" && createdb leadbuzz_dev
psql -d leadbuzz_dev -tAc "select 1"
```

If your local Postgres listens on TCP instead of the default Unix socket (`/var/run/postgresql`), adjust the connection URL in `.env` and `DATABASE_URL` accordingly (for example `postgres://user@127.0.0.1:5432/leadbuzz_dev`).

## 3. Environment

Copy `.env.example` to `.env` and adjust values if needed:

```sh
cp .env.example .env
```

`.env` needs every required key, which `.env.example` already holds: `LEADBUZZ_DATABASE_URL` and `LEADBUZZ_PUBLIC_ORIGIN`. In development the public origin is the Vite dev server's, `http://127.0.0.1:5173`: that is the origin the browser is on, and Vite proxies `/api` from there to the Rust server. See [Configuration](configuration.md) for every supported key, default, and validation rule. Never commit `.env`.

Sign-in needs no key in development. Without `LEADBUZZ_GOOGLE_CLIENT_ID`, Google sign-in is off: the sign-in page shows the email form alone. Without `LEADBUZZ_RESEND_API_KEY` and `LEADBUZZ_EMAIL_FROM`, the sign-in mail is not sent but written to the server's log. [Sign-in](sign-in.md) walks through a local sign-in, and through the setup production needs.

## 4. Install frontend dependencies and run in development

Install locked frontend dependencies once, then start both servers:

```sh
pnpm --dir web install --frozen-lockfile
just dev
```

`just dev` runs two processes together and stops both on `Ctrl-C`:

- The Rust API server on `http://127.0.0.1:8080` (applies pending migrations automatically on startup).
- The Vite dev server on `http://127.0.0.1:5173`, proxying `/api` requests to `http://127.0.0.1:8080`. This is `LEADBUZZ_PUBLIC_ORIGIN` in development.

The Vite dev server does not register a service worker; service worker registration runs only in production builds.

## 5. Running checks, builds, and end-to-end tests

`sqlx` tests read `DATABASE_URL` from the environment. Export it to match your `.env` database URL before running the test suite:

```sh
export DATABASE_URL="postgres:///leadbuzz_dev?host=/var/run/postgresql"
```

Common recipes (every recipe is silent on success and prints captured output on failure):

- `just check`: runs `just fmt-check`, `just clippy`, `just test`, `just size-check`, `just docs-check`, and generated TypeScript drift check in order.
- `just test <path>`: runs only the tests for a Rust file, module directory, integration test file, or `web/` test file (for example `just test server/src/jobs.rs` or `just test web/src/app/App.test.tsx`).
- `just fmt <path>`: formats a single Rust file, Rust directory, or `web/` path. Run `just fmt` with no path before finishing a module.
- `just types`: regenerates TypeScript API bindings under `web/src/api/types/` from Rust types. Never hand-edit files under `web/src/api/types/`.
- `just migrate`: applies pending migrations in `server/migrations/` to `LEADBUZZ_DATABASE_URL` (from the environment or `.env`).
- `just build`: builds the PWA, embeds it into the Rust binary, and outputs `server/target/release/leadbuzz`.
- `just run`: runs `server/target/release/leadbuzz` with `.env` (serves `/`, `/healthz`, and `/api/*` on `LEADBUZZ_BIND_ADDR`).
- `just e2e`: builds the release binary, creates a scratch database, starts the binary on a free local port with its output kept in a temporary file, runs Playwright phone-viewport tests in `web/e2e/` (the sign-in spec reads its link from that file, where a server without a Resend key writes the mail), then stops the binary, drops the scratch database, and removes the file.

To refresh sqlx's offline query cache (`server/.sqlx/`) after changing a compile-time checked SQL query:

```sh
cd server && DATABASE_URL="postgres:///leadbuzz_dev?host=/var/run/postgresql" cargo sqlx prepare
```

## 6. Where things live

```text
.
├── README.md              overview, quick start, and documentation index
├── justfile               build, dev, migration, and verification recipes
├── .env.example           template for local .env configuration
├── deploy.env.example     template for deploy.env, which names the server (gitignored)
├── deploy/                everything that runs on the server
│   ├── leadbuzz.service   the app's systemd unit
│   ├── leadbuzz-backup.service, leadbuzz-backup.timer   the nightly backup
│   ├── Caddyfile.template the site block, with __DOMAIN__ to substitute
│   ├── remote-install.sh  on the server: install files, swap the binary, roll back
│   ├── backup.sh          dump, copy offsite, prune, ping
│   └── restore-check.sh   restore the newest dump into a scratch database and compare
├── docs/                  user and developer documentation
├── scripts/               helper scripts for gates, PWA icons, and deploying
│   ├── deploy.sh          `just deploy` and `just deploy-check`
│   └── check-deploy.sh    self-test of the deploy, backup, and restore scripts
├── server/                single Rust crate and binary
│   ├── Cargo.toml         crate manifest and lint settings
│   ├── build.rs           ensures web/dist/ exists for rust-embed
│   ├── migrations/        append-only sqlx SQL migrations
│   ├── .sqlx/             committed offline sqlx query metadata
│   ├── src/
│   │   ├── main.rs        config, logging, DB connect/migrate, HTTP server, worker
│   │   ├── lib.rs         router assembly and request-id middleware
│   │   ├── config.rs      LEADBUZZ_* configuration loading and validation
│   │   ├── db.rs          connection pool (with startup retry) and migrator
│   │   ├── error.rs       AppError JSON envelope and SQLx error mapping
│   │   ├── health.rs      GET /healthz and Health TypeScript contract export
│   │   ├── jobs.rs        Postgres jobs queue, FOR UPDATE SKIP LOCKED, worker loop
│   │   ├── identity/      sign-in by emailed link and by Google, sessions, sellers, and the Origin check on /api
│   │   └── web.rs         embedded PWA serving, cache headers, CSP, SPA fallback
│   └── tests/             API integration tests
└── web/                   React + TypeScript + Tailwind CSS 4 PWA
    ├── public/            web app manifest and generated 192/512 PNG icons
    ├── e2e/               Playwright phone-viewport end-to-end specs
    └── src/
        ├── main.tsx       app entrypoint and production-only service worker registration
        ├── sw.ts          custom Workbox injectManifest service worker
        ├── app/           router, root shell, and component tests
        └── api/types/     ts-rs generated TypeScript bindings (do not hand-edit)
```
