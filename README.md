# MyMail

An iOS-style IMAP/SMTP mail manager built in Rust for Omarchy (`tao` + `wry` WebKitGTK, `imap`, `lettre`, `mail-parser`, `rusqlite`).

## Layout

- `src/main.rs` — CLI entrypoint (`open`, `metrics`, `sync`, `config`)
- `src/ui.rs`, `ui/` — Embedded iOS-style 3-pane Mail interface, HTML sandbox viewer, and Activity & Metrics sheet
- `src/mail.rs` — IMAP/TLS sync, SMTP/TLS & STARTTLS sender, and MIME parser
- `src/db.rs`, `src/demo.rs` — SQLite WAL message cache and preview mailbox seeder
- `src/config.rs`, `config/mymail.example.toml` — Portable configuration loader (`env > config file > defaults`), Omarchy theme reader, and technology map
- `src/secrets.rs` — Secret lookup (`MYMAIL_*` env -> `secret-tool` keyring -> owner-only `0600` `data/secrets.json`)
- `src/logging.rs`, `src/metrics.rs` — Daily UTC JSON-lines logging (`logs/YYYY-MM-DD.log`) and log-based metrics aggregator
- `deploy/` — `mymail.desktop`, `mymail.svg`, `mymail-daemon.service`, and `install.sh` for Omarchy launcher and background daemon integration (`Super + Space`)
- `tests/integration_tests.rs` — Config, logging rollover, metrics fixtures, SQLite, and MIME tests

## Build & Install

```bash
cd /data/apps/mymail
cargo test
./deploy/install.sh
```

After running `./deploy/install.sh`, `mymail` is symlinked to `~/.local/bin/mymail`, registered in `~/.local/share/applications/mymail.desktop`, and enabled as a systemd user service (`~/.config/systemd/user/mymail-daemon.service`).

## CLI Commands

```bash
mymail open                       # Launch desktop UI (default)
mymail daemon [--once]            # Background IMAP sync + clickable desktop notifications
mymail sync                       # Sync all non-demo IMAP accounts headlessly
mymail metrics --days 7 --bucket 60 [--op imap_sync] [--json]
mymail config [--json]            # Show resolved paths and active settings
```

## Configuration & Credentials

Copy `config/mymail.example.toml` to `config/mymail.local.toml` (gitignored) or pass `MYMAIL_CONFIG=/abs/path/to/config.toml`.
Passwords are never written to config or log files; resolve them via `MYMAIL_ACCOUNT_PASSWORD_<ALIAS>` / `MYMAIL_PASSWORD`, `secret-tool`, or the `0600` fallback file `data/secrets.json`.

## Logging & Metrics

- Logs are appended in UTC to `<app-root>/logs/YYYY-MM-DD.log` regardless of the caller's working directory, rolling over automatically at UTC midnight.
- Open **Activity** in the sidebar (or press `m`) for live SVG charts of operation volume, failures, p50/p95 latency, QPS, and recent failure details, or run `mymail metrics` in a terminal.

## Keyboard Shortcuts

| Key | Action |
| --- | --- |
| `j` / `k` | Next / Previous message |
| `c` | New message |
| `r` / `a` | Reply / Reply All |
| `f` | Toggle Flag |
| `u` | Toggle Read / Unread |
| `e` | Archive |
| `Delete` | Move to Trash |
| `Super+E` | Toggle Mailboxes |
| `[` / `]` | Activate the previous / next message filter |
| `/` | Focus Search |
| `Ctrl+R` | Sync accounts |
| `m` | Open Activity & Metrics |
| `?` | Show Shortcuts |
| `q` | Quit |
