# Configuration

Every configuration key is read from the environment into `Config` at startup
(`server/src/config.rs`). When a local `.env` file is present, `dotenvy` loads
missing keys from it without overriding variables already set in the process
environment.

A missing required key or an invalid value stops startup with an error naming
the key.

| Key | Required | Default | Meaning |
|---|---|---|---|
| `LEADBUZZ_DATABASE_URL` | yes | | Postgres connection string |
| `LEADBUZZ_BIND_ADDR` | no | `127.0.0.1:8080` | Where the API and PWA listen |
| `LEADBUZZ_ENV` | no | `development` | `development` or `production` |
| `LEADBUZZ_LOG_FORMAT` | no | `pretty` | `pretty` or `json` |

A unit test (`every_config_key_is_documented`) checks every declared key in
`Config` against the table above.
