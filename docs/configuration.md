# Configuration

Every configuration key is read from the environment into `Config` at startup (`server/src/config.rs`). When a local `.env` file is present in the working directory, `dotenvy` loads missing keys from it without overriding variables already set in the process environment.

A missing required key or an invalid value stops startup immediately with an error naming the key. `Config`'s `Debug` implementation redacts `LEADBUZZ_DATABASE_URL` so credentials are never printed in startup logs.

## Environment variables

| Key | Required | Default | Meaning |
|---|---|---|---|
| `LEADBUZZ_DATABASE_URL` | yes | | Postgres connection string |
| `LEADBUZZ_BIND_ADDR` | no | `127.0.0.1:8080` | Where the API and PWA listen |
| `LEADBUZZ_ENV` | no | `development` | `development` or `production` |
| `LEADBUZZ_LOG_FORMAT` | no | `pretty` | `pretty` or `json` |

## Value rules

- `LEADBUZZ_DATABASE_URL`: must be non-empty. Passed directly to `sqlx::PgPoolOptions`.
- `LEADBUZZ_BIND_ADDR`: must parse as a valid socket address (`host:port`, such as `127.0.0.1:8080` or `0.0.0.0:8080`).
- `LEADBUZZ_ENV`: must be `development` or `production`.
- `LEADBUZZ_LOG_FORMAT`: must be `pretty` (human-readable local logs) or `json` (structured JSON logs).

## Tooling variable (`DATABASE_URL`)

`sqlx` compile-time query checks, `cargo sqlx prepare`, and `#[sqlx::test]` read `DATABASE_URL` rather than `LEADBUZZ_DATABASE_URL`. Point `DATABASE_URL` at the same local Postgres database when running `just check`, `just test`, or refreshing `server/.sqlx/`.

A unit test (`every_config_key_is_documented`) checks every declared key in `Config` against the table above.
