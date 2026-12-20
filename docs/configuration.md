# Configuration

Every configuration key is read from the environment into `Config` at startup (`server/src/config.rs`). When a local `.env` file is present in the working directory, `dotenvy` loads missing keys from it without overriding variables already set in the process environment.

A missing required key or an invalid value stops startup immediately with an error naming the key. `Config`'s `Debug` implementation redacts `LEADBUZZ_DATABASE_URL` so credentials are never printed in startup logs.

## Environment variables

| Key | Required | Default | Meaning |
|---|---|---|---|
| `LEADBUZZ_DATABASE_URL` | yes | | Postgres connection string |
| `LEADBUZZ_PUBLIC_ORIGIN` | yes | | The origin the app is served from, as `scheme://host[:port]`, no path and no trailing slash. Used for links, the cookie, and the Origin check |
| `LEADBUZZ_BIND_ADDR` | no | `127.0.0.1:8080` | Where the API and PWA listen |
| `LEADBUZZ_SESSION_TTL_HOURS` | no | `720` | How long a session lasts, in hours. A session is not extended: it ends this long after sign-in, and the session cookie is kept for the same time |
| `LEADBUZZ_ENV` | no | `development` | `development` or `production` |
| `LEADBUZZ_LOG_FORMAT` | no | `pretty` | `pretty` or `json` |

## Value rules

- `LEADBUZZ_DATABASE_URL`: must be non-empty. Passed directly to `sqlx::PgPoolOptions`.
- `LEADBUZZ_PUBLIC_ORIGIN`: `http` or `https`, a host, and at most a port, and nothing else: no path, no trailing slash, no query, no credentials. It is kept lowercase and without the scheme's default port, the way a browser sends it. In development it is the Vite dev server's origin (`http://127.0.0.1:5173`), which proxies `/api` to the Rust server; in production it is the one origin the binary is served from. Every `/api` request that changes state (anything but `GET`, `HEAD`, or `OPTIONS`) must carry an `Origin` header equal to it, or it is refused with 403.
- `LEADBUZZ_BIND_ADDR`: must parse as a valid socket address (`host:port`, such as `127.0.0.1:8080` or `0.0.0.0:8080`).
- `LEADBUZZ_SESSION_TTL_HOURS`: a whole number of hours, at least 1. The default, 720, is 30 days.
- `LEADBUZZ_ENV`: must be `development` or `production`.
- `LEADBUZZ_LOG_FORMAT`: must be `pretty` (human-readable local logs) or `json` (structured JSON logs).

## Tooling variable (`DATABASE_URL`)

`sqlx` compile-time query checks, `cargo sqlx prepare`, and `#[sqlx::test]` read `DATABASE_URL` rather than `LEADBUZZ_DATABASE_URL`. Point `DATABASE_URL` at the same local Postgres database when running `just check`, `just test`, or refreshing `server/.sqlx/`.

A unit test (`every_config_key_is_documented`) checks every declared key in `Config` against the table above.
