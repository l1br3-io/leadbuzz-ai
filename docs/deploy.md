# Deploying

leadbuzz runs on one small server, a VPS on Ubuntu 24.04 LTS, that holds everything: the binary behind Caddy, PostgreSQL, and the nightly backups. This page covers setting that server up once, deploying to it, checking it, rolling a deploy back, and restoring a backup.

Every command in a shell block that runs `sudo`, or that names the server, is run by hand. Nothing in the repository pushes, opens a port, or changes DNS by itself. No secret is ever committed: the server's own environment files hold them.

## The pieces

| Where | What |
|---|---|
| Your machine | `scripts/deploy.sh`, run by `just deploy` and `just deploy-check`. It reads `deploy.env`. |
| The server | `deploy/remote-install.sh`, started by the deploy, runs as root: it installs the unit and timer files, the Caddyfile, and the binary. |
| The server | `deploy/leadbuzz.service`: the app, as a fresh unprivileged user at every start, hardened. |
| The server | `deploy/leadbuzz-backup.timer` and `deploy/leadbuzz-backup.service`: `deploy/backup.sh` every night, then `deploy/restore-check.sh`. |
| The server | `deploy/Caddyfile.template`, rendered for your domain: HTTPS, and the proxy to the app. |

## On your machine

Besides the tools in the README, the deploy and its self-test need `rsync`, OpenSSH's `ssh`, `curl`, `python3`, and two more:

```sh
sudo apt install rclone shellcheck   # Ubuntu 24.04: rclone 1.60.1, shellcheck 0.9.0
rclone version
shellcheck --version
```

For the newest rclone, rclone's own page gives `sudo -v ; curl https://rclone.org/install.sh | sudo bash` instead of the package (see [rclone.org/install](https://rclone.org/install/)). The self-test was last run with 1.60.1.

Name the server in `deploy.env`, which git ignores. It holds no secret: your SSH key and the server's own environment files do.

```sh
cp deploy.env.example deploy.env
```

Edit its three values: `DEPLOY_HOST`, `DEPLOY_SSH_USER`, and `DEPLOY_DOMAIN`. They are read as plain `KEY=value` lines: no quotes, no spaces around the `=`.

Before the first deploy, and after any change to a script under `deploy/` or `scripts/`, run the self-test. It needs the local database of [Getting started](getting-started.md), and `DATABASE_URL` exported when yours is not the default socket:

```sh
scripts/check-deploy.sh
```

It never touches a server: every case runs against a throwaway tree in a temporary directory. The backup and restore cases run for real against your dev database, which `pg_dump` only reads; the databases they create are dropped before the run ends. A green run prints `ok` a line and ends with `all check-deploy tests passed`.

## Provisioning the server (once)

Each step here costs money or changes a shared system. The commands are for Ubuntu 24.04 LTS, and the two repository setups are as PostgreSQL's and Caddy's own install pages gave them.

### 1. The server, its name, and the firewall

Rent the VPS with Ubuntu 24.04 LTS, and point an A or AAAA record of your domain at it. Then let in SSH, for the deploy, and HTTP and HTTPS, for Caddy:

```sh
sudo ufw allow 22,80,443/tcp
sudo ufw enable
```

If the provider has a firewall of its own, open the same three ports there. Nothing else is reachable: the app and PostgreSQL listen on loopback only, and PostgreSQL's package leaves it that way.

### 2. Packages

PostgreSQL 18 comes from the PostgreSQL project's own repository (PGDG), Caddy from Caddy's, so that both are current:

```sh
sudo apt update && sudo apt install -y curl rsync rclone ufw postgresql-common
sudo /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh
sudo apt update && sudo apt install -y postgresql-18 debian-keyring debian-archive-keyring apt-transport-https
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' | sudo gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' | sudo tee /etc/apt/sources.list.d/caddy-stable.list
sudo chmod o+r /usr/share/keyrings/caddy-stable-archive-keyring.gpg /etc/apt/sources.list.d/caddy-stable.list
sudo apt update && sudo apt install -y caddy
```

### 3. Users

The app has no user of its own: its unit gives it a fresh, unprivileged one at every start. Two are needed beside it.

The backup user runs the nightly scripts. It owns the dump directory and the offsite remote's configuration, and it cannot log in:

```sh
sudo useradd --system --user-group --home-dir /var/lib/leadbuzz-backup --shell /usr/sbin/nologin leadbuzz-backup
```

The deploy user is the one `scripts/deploy.sh` connects as over SSH, with your key. The example files call it `deploy`. It can be the account your provider set the server up with, in which case set `DEPLOY_SSH_USER` to its name. Or create it, and give it the key you log in with:

```sh
sudo useradd --create-home --shell /bin/bash deploy
sudo install -d -o deploy -g deploy -m 0700 /home/deploy/.ssh
sudo install -o deploy -g deploy -m 0600 ~/.ssh/authorized_keys /home/deploy/.ssh/authorized_keys
```

To deploy with another key, write its public key into `/home/deploy/.ssh/authorized_keys` instead. The user needs two more things. With a name other than `deploy`, write yours in the two blocks below.

`/opt/leadbuzz` is its own directory: the deploy copies the new binary and the scripts there as this user, without `sudo`.

```sh
sudo install -d -o deploy -g deploy -m 0755 /opt/leadbuzz
```

And it runs commands as root without being asked for a password, since nothing can type one during a deploy:

```sh
echo 'deploy ALL=(root) NOPASSWD: /usr/bin/env' | sudo tee /etc/sudoers.d/leadbuzz-deploy
sudo chmod 0440 /etc/sudoers.d/leadbuzz-deploy
sudo visudo -cf /etc/sudoers.d/leadbuzz-deploy
```

Be clear about what that rule is: root without a password. The deploy starts its server half with `sudo env`, and anything can be run through `env`. Whoever holds the deploy user's SSH key is root on the server. Keep the key on one machine, and give it a passphrase.

### 4. PostgreSQL: two roles and the database

```sh
sudo -u postgres psql
```

```sql
create role leadbuzz login password 'CHANGE-ME';
create role leadbuzz_backup login password 'CHANGE-ME' createdb;
grant pg_read_all_data to leadbuzz_backup;
grant pg_signal_backend to leadbuzz_backup;
create database leadbuzz owner leadbuzz;
```

`leadbuzz` owns the application database and its tables. The app connects as this role, and applies the migrations itself the first time it starts.

`leadbuzz_backup` runs the backups. It may create the scratch database of the restore check (`CREATEDB`), read every table to dump it (`pg_read_all_data`), and end a connection left open on the scratch database before dropping it (`pg_signal_backend`). It has no right to write an application table.

The passwords go into the environment files next. The package's default rules ask for a password on loopback and nothing elsewhere, which is exactly what is wanted.

### 5. Directories

```sh
sudo install -d -m 0755 /etc/leadbuzz
sudo install -d -o leadbuzz-backup -g leadbuzz-backup -m 0700 /var/lib/leadbuzz-backup /var/backups/leadbuzz
```

The last two are the backup user's alone: its rclone configuration lives in the first, the dumps in the second.

### 6. The two environment files

Both are read by systemd, as root, and handed to the scripts as their environment. No script opens them. Each holds plain `KEY=value` lines, with no quotes and no spaces around the `=`, and each is `0600`, owned by root. Never copy one back off the server.

Create them empty, edit each, and check the mode:

```sh
sudo sh -c 'umask 077; touch /etc/leadbuzz/leadbuzz.env /etc/leadbuzz/backup.env'
sudoedit /etc/leadbuzz/leadbuzz.env
sudoedit /etc/leadbuzz/backup.env
sudo stat -c '%a %U %n' /etc/leadbuzz/leadbuzz.env /etc/leadbuzz/backup.env
```

`/etc/leadbuzz/leadbuzz.env` is the app's configuration: every key of [Configuration](configuration.md). The app reaches PostgreSQL over loopback with a password, since it has no fixed user of its own:

```text
LEADBUZZ_DATABASE_URL=postgres://leadbuzz:CHANGE-ME@127.0.0.1:5432/leadbuzz
LEADBUZZ_BIND_ADDR=127.0.0.1:8080
LEADBUZZ_ENV=production
LEADBUZZ_LOG_FORMAT=json
```

Keep `LEADBUZZ_BIND_ADDR` at `127.0.0.1:8080`: the Caddyfile, the deploy's health check, and the server report all count on it.

`/etc/leadbuzz/backup.env` is the backup's configuration, with the three keys of `deploy/backup.env.example` in the repository: `LEADBUZZ_DATABASE_URL`, this time with the `leadbuzz_backup` role and its password; `BACKUP_RCLONE_REMOTE`, the name of the offsite remote; and `BACKUP_PING_URL`, empty for now.

### 7. The offsite remote

The offsite copies go to storage that rclone can copy to, an S3-compatible bucket or any other remote. The scripts know it only by name. Configure it as the backup user, in the file the scripts pass to rclone:

```sh
sudo -H -u leadbuzz-backup rclone --config /var/lib/leadbuzz-backup/rclone.conf config
sudo -H -u leadbuzz-backup rclone --config /var/lib/leadbuzz-backup/rclone.conf lsf offsite:
```

The first command asks for the provider and its keys, and writes the remote, named `offsite` unless you set `BACKUP_RCLONE_REMOTE` to another name. The second proves the keys work: it lists the bucket's files, which is nothing on a bucket that is still empty, and prints an error when it cannot reach the bucket. The remote's own lifecycle rule decides how long the offsite copies stay; set one at the provider.

## Deploying

```sh
just deploy
```

Run from `main`. The script refuses, and says which check failed, unless the branch is `main`, the tree is clean, every commit is pushed, and `deploy.env` exists. Then, in order:

1. **Build.** `just build` on your machine.
2. **Copy.** `rsync` carries the binary to the server as `/opt/leadbuzz/leadbuzz.new`, and everything under `deploy/` to `/opt/leadbuzz/deploy/`.
3. **Install.** Over SSH, `deploy/remote-install.sh` runs as root. It takes a lock, so two deploys cannot overlap. It installs the three unit files and has systemd read them again when one changed. It renders the Caddyfile for your domain, validates it, and installs and reloads it when it changed. It keeps the running binary as `leadbuzz.prev` and moves the new one into its place. Then it restarts the app.
4. **Health, with rollback.** It polls `http://127.0.0.1:8080/healthz` for up to 30 seconds. If the new binary answers, the deploy goes on. If not, the previous binary is put back, the app is restarted and polled again, the last 40 journal lines of the failed start are printed, and the deploy exits non-zero.
5. **Prove.** From your machine, `https://<domain>/healthz` must answer 200.

Recipes are silent on success. The deploy prints one line, the commit that now runs:

```text
deployed commit <sha>: 200 from https://<domain>/healthz
```

### The first deploy, and the two commands after it

The deploy installs the unit files and restarts the app, but it does not enable anything, so a fresh server needs two commands by hand, once:

```sh
sudo systemctl enable leadbuzz
sudo systemctl enable --now leadbuzz-backup.timer
```

The first makes the app start at boot. The second starts the nightly backups, which need a dump before the server report is green. Run the first backup by hand and read its log:

```sh
sudo systemctl start leadbuzz-backup.service
sudo journalctl -u leadbuzz-backup -n 50
```

Until then the server report is not green: its `app unit` line fails, and its `backup timer` and `backup dump` lines fail until the first backup has run. After a reboot the app would not come up.

## The server report

```sh
just deploy-check
```

It deploys nothing. Over SSH it reads the server's state and prints six lines, and exits non-zero when one of them failed. A healthy server prints this, with `<count>` standing for a number that depends on the server:

```text
ok   app unit: enabled, Restart=always
ok   hardening: 20 settings in force as the unit file writes them; SystemCallFilter: <count> syscalls allowed (the group it names is not compared)
ok   environment files: 2 of 2 are 0600 or stricter
ok   listeners: <count> public sockets, held by caddy or sshd only
ok   backup timer: enabled, the last run exited 0
ok   backup dump: leadbuzz-20261219-031500.dump, 3 hours old, listed offsite
```

The lines, in that order:

1. The app's unit is enabled at boot and restarts as its unit file says.
2. Each setting of the unit's `[Service]` section is in force as `systemctl show` reports it, all but `ExecStart`, `EnvironmentFile`, `Restart`, and `RestartSec`: 20 of them. The list is the unit file itself, so a setting added there is checked without the script changing. `SystemCallFilter` names a group of syscalls, which systemd reports as the names of its members, several hundred; the line only says that a filter is in force.
3. `/etc/leadbuzz/leadbuzz.env` and `/etc/leadbuzz/backup.env` are readable by root alone.
4. Only Caddy and `sshd` hold a socket on a public address. SSH is how the deploy arrives, so it is allowed. The count is of sockets, so one port can count more than once.
5. The backup timer is enabled, and the last backup run exited 0.
6. A dump from the last 26 hours exists, and the offsite remote lists it.

## Rolling back

A binary that fails its health check is rolled back by the deploy itself, within the step described above.

A release that passed its health check and misbehaves later is rolled back on `main`: revert the commits, push, and `just deploy` again. One limit: the app applies its migrations when it starts, and no deploy undoes one. A revert that follows a migration works only if the older code reads the newer schema; otherwise restore the dump taken before the migration, as in the next sections.

The server keeps the previous binary as `/opt/leadbuzz/leadbuzz.prev` until the next deploy.

## Backups

`leadbuzz-backup.timer` fires every day at 03:15 server time, up to 30 minutes later at random, and runs a missed night when the server was off. The unit runs two scripts in a row as `leadbuzz-backup`.

1. `deploy/backup.sh` dumps the database with `pg_dump --format=custom` to `/var/backups/leadbuzz/leadbuzz-<UTC timestamp>.dump`. It copies the file with `rclone copy` to the root of the remote that `BACKUP_RCLONE_REMOTE` names, and reads the remote back to see the file listed. It deletes the local dumps older than 7 days. Last, when `BACKUP_PING_URL` is set, it requests that URL once.

2. `deploy/restore-check.sh`, in the next section.

The first step that fails ends the run with a non-zero exit, and nothing after it runs: a failed backup requests nothing. A dump that could not be written is removed, so the directory holds readable dumps only.

The dumps are the backup user's alone: the directory is `0700` and each file `0600`.

A dead man's switch is the other half of a backup. A service such as healthchecks.io expects a request every day and alerts when one does not come. Set `BACKUP_PING_URL` in `/etc/leadbuzz/backup.env` to the URL it gives you. Left empty, nothing is requested, and a backup that has silently stopped is noticed only by the server report.

To look at the backups, or to run one now:

```sh
sudo systemctl list-timers leadbuzz-backup      # when the next one runs
sudo journalctl -u leadbuzz-backup -n 50        # the last run's log
sudo systemctl start leadbuzz-backup.service    # a backup now, with its restore check
```

Start the unit rather than the scripts: the scripts take their settings from the environment, and it is the unit that hands them over. A successful run logs the backup's own line, then the restore check's lines. This is a real one, against a database that had just been created:

```text
backup: leadbuzz-20261220-115238.dump copied to 'offsite'
restore-check: newest dump leadbuzz-20261220-115238.dump
ok   latest migration: 1 in the dump and live
ok   jobs: 0 rows in the dump and live
ok   _sqlx_migrations: 1 row in the dump and live
```

One fact to know about the backup user's password: `LEADBUZZ_DATABASE_URL` is on the command line of `pg_dump`, `psql`, and `pg_restore` while they run, where any other local account can read it with `ps`. Keep the server to the accounts this page and its packages create.

## The restore check

A backup is worth what a restore of it is worth, so every backup is followed by a test one. `deploy/restore-check.sh` takes the newest dump, creates the scratch database `leadbuzz_restore_check`, restores the dump into it, compares it with the live database, and drops the scratch database at the end, whether the check passed or failed.

It prints one line a comparison, and a line that differs starts with `FAIL` and fails the unit. Two things are compared:

- The latest applied migration: the highest version in `_sqlx_migrations`.
- The row count of every table in the schema `public`.

A dump from before a row arrived is named, with both counts:

```text
FAIL jobs: the dump has 0 rows, the live database has 1 row
```

Two limits to know when reading one:

- The dump is a snapshot, and the live counts are read a moment later, after the offsite copy. A row that arrives in between makes that night's check fail, though the backup itself is sound. One differing count is that. A table that could not be restored, or a dump that cannot be read, is not.
- A run killed outright, by a power loss or a `kill -9`, can leave `leadbuzz_restore_check` behind, and the next run then fails with "already exists". A stop runs the drop, since the script cleans up when systemd stops it, and that is how a reboot ends it too. Drop a leftover by hand: `sudo -u postgres psql -c 'drop database leadbuzz_restore_check with (force)'`.

To run the check alone, outside a backup, give it the unit's user and settings the way the unit does:

```sh
sudo systemd-run --quiet --wait --pipe --collect \
    -p User=leadbuzz-backup -p EnvironmentFile=/etc/leadbuzz/backup.env \
    /opt/leadbuzz/deploy/restore-check.sh
```

## Restoring a backup

A restore replaces the live database, so it is done by hand, in full, and with the app stopped. Run it once on a fresh server, before any data you would miss exists, so that the first time is not an emergency.

1. Stop the app, so nothing writes to the database while you work:

   ```sh
   sudo systemctl stop leadbuzz
   ```

2. Choose the dump. The last seven days are in `/var/backups/leadbuzz/`. Older ones are offsite; fetch one back with the backup user's remote:

   ```sh
   sudo ls -l /var/backups/leadbuzz/
   sudo -H -u leadbuzz-backup rclone --config /var/lib/leadbuzz-backup/rclone.conf lsf offsite:
   sudo -H -u leadbuzz-backup rclone --config /var/lib/leadbuzz-backup/rclone.conf copy offsite:leadbuzz-20261220-031500.dump /var/backups/leadbuzz/
   ```

3. Put the dump where PostgreSQL can read it, and restore it into a fresh database. The objects come back owned by `leadbuzz`, as they were:

   ```sh
   sudo install -d -o postgres -g postgres -m 0700 /var/lib/postgresql/restore
   sudo install -o postgres -g postgres -m 0600 /var/backups/leadbuzz/leadbuzz-20261220-031500.dump /var/lib/postgresql/restore/
   sudo -u postgres psql -c 'create database leadbuzz_restored owner leadbuzz template template0'
   sudo -u postgres pg_restore --exit-on-error --dbname=leadbuzz_restored /var/lib/postgresql/restore/leadbuzz-20261220-031500.dump
   ```

   `pg_restore` prints nothing when it succeeds. Count a table you know, to be sure of what you have:

   ```sh
   sudo -u postgres psql -d leadbuzz_restored -c 'select count(*) from jobs'
   ```

4. Switch the app to it. In `/etc/leadbuzz/leadbuzz.env`, change the database at the end of `LEADBUZZ_DATABASE_URL` to `leadbuzz_restored`. Change it in `/etc/leadbuzz/backup.env` too, or the next backup dumps the old database.

5. Start the app, and check it:

   ```sh
   sudo systemctl start leadbuzz
   curl -fsS https://<domain>/healthz
   ```

   Then run `just deploy-check` from your machine. A migration that was applied after the dump was taken runs again when the app starts.

6. Remove the copy of the dump:

   ```sh
   sudo rm -r /var/lib/postgresql/restore
   ```

The old database is still there, as `leadbuzz`. Leave it until the restored one has served for a while, then drop it with `sudo -u postgres psql -c 'drop database leadbuzz'`.

## Where things are on the server

| Path | What | Owner and mode |
|---|---|---|
| `/opt/leadbuzz/leadbuzz` | the binary | the deploy user, `0755` |
| `/opt/leadbuzz/leadbuzz.prev` | the previous binary | the deploy user, `0755` |
| `/opt/leadbuzz/deploy/` | everything under `deploy/` | the deploy user |
| `/etc/systemd/system/leadbuzz*.service`, `leadbuzz-backup.timer` | the units | root, `0644` |
| `/etc/caddy/Caddyfile` | rendered from the template | root, `0644` |
| `/etc/leadbuzz/leadbuzz.env` | the app's settings | root, `0600` |
| `/etc/leadbuzz/backup.env` | the backup's settings | root, `0600` |
| `/var/lib/leadbuzz-backup/rclone.conf` | the offsite remote | `leadbuzz-backup`, in a `0700` directory |
| `/var/backups/leadbuzz/` | the dumps, seven days of them | `leadbuzz-backup`, `0700` |
