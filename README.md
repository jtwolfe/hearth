# Hearth

**Retired · 0.2.9** — preserved for reference. No maintenance, support, security fixes or new releases are planned. The history has been redacted for privacy. Review the data handling and uninstall notes below before running this code.

Household mesh for [Omarchy](https://omarchy.org).

A top-bar widget (like Network and Display) plus a Rust daemon that pairs kids' **systems** over [Iroh](https://iroh.computer) — no cloud account, no box you have to run.

## What it does

| Role | Capabilities |
| --- | --- |
| **Parent** | See kids online/home/school, focused app, minutes used, grant +30m, lock/unlock, push Omarchy updates, short messages, per-system schedule, override codes |
| **Child** | Remaining time, bedtime, ask for more minutes, redeem an override, messages |

Presence is the Hyprland window class and title — never a screenshot or a keylog.

Hearth is a household *norm*, not MDM. `hearthd` is a **user** systemd unit with no sudo. A determined kid who stops the daemon, switches TTY, or edits `household.json` wins. Stopping hearthd **drops the lock overlay** (fail-open).

## Architecture

```
┌─────────────────────┐     Unix socket      ┌──────────────────┐
│  Omarchy shell      │ ◄──────────────────► │  hearthd         │
│  (QML bar plugin)   │   hearth status      │  (Rust daemon)   │
│  wolfe.hearth       │                      │                  │
└─────────────────────┘                      │  • Iroh mesh     │
                                             │  • screen time   │
                                             │  • Hyprland IPC  │
                                             │  • policy/lock   │
                                             └────────┬─────────┘
                                                      │ Iroh QUIC
                                                      │ (hole-punch / relay)
                                             ┌────────▼─────────┐
                                             │  kids' hearthd   │
                                             └──────────────────┘
```

## Build and install from this checkout

The Omarchy plugin manager only loads the bar files. The installer builds the CLI and daemon with Cargo using the lockfile. It does not download old GitHub release binaries.

Use Linux with Omarchy, Hyprland, Quickshell, a systemd user session, Bash, Python 3, a native build toolchain and current stable Rust (the locked Iroh crate requires at least 1.91). Cargo needs registry access on first build. The bar uses `wl-copy` from wl-clipboard for copying. Notifications and updates use Omarchy commands. Update checks can fall back to `checkupdates`.

From a checkout outside the live plugin directory, choose one role for a fresh installation. Existing household state determines the role on restart.

```bash
./install.sh            # parent
./install.sh --child    # child, on a separate system
```

The script installs both binaries under `~/.local/bin`, writes a user unit, and replaces the plugin files in `~/.config/omarchy/plugins/wolfe.hearth/`. Keep a separate checkout. Use `--skip-plugin` if you manage the widget separately. Put the binary directory on PATH for the shell and bar. The user unit adds `/usr/share/omarchy/bin`. The script leaves firewall settings alone.

```bash
systemctl --user status hearthd.service
hearth status
```

For development, run `cargo test --locked --bins --lib` from `daemon/`. Network tests require Unix sockets, local endpoint connectivity and IPv4 multicast.

## Pairing (words + session code)

You do **not** open firewall ports. Iroh hole-punches and falls back to a relay.

1. Parent opens Hearth → **Pair a system**. The panel shows a **24-word grid** (the parent’s Iroh id) and a short **session code**. Read those across the desk — no shared clipboard.
2. Child: **Join household**, type the words and the session code.
3. Both sides confirm (**Trust this system**). Device ids stay in `~/.local/share/hearth/`.

**More details** on either side still has the QR and `hearth1:…` ticket if you can copy-paste. CLI `hearth pair create` / `hearth pair join --words '…' --code XXX-XXX` matches the bar.

The six-character code **by itself** is only a LAN multicast shortcut. Stock Omarchy UFW denies incoming, so that code alone usually fails. `install.sh` does not touch UFW.

After that, reconnect is endpoint-id → hole punch. School NATs often need a relay for the first packets; traffic upgrades to direct when it can.

## Lock overlay

Parental lock is a Hearth overlay, not `omarchy.lock` / the child's login password.

- One overlay per bar instance, on **that** screen only (Omarchy instantiates the widget once per monitor).
- Card uses the same popup tokens as the bar menu (`Color.popups`, `Border.surfaceSpec`).
- Visibility is polled `status.self.locked` and only while the child is paired.
- If hearthd dies, the next failed status poll drops the overlay (**fail-open**).
- Exclusive layer-shell does not eat compositor binds: Super+Ctrl+L, Super+Return, and the Omarchy menu still fire (**bind passthrough**). The overlay cannot be dismissed with the child's login password.

## Override codes

Parent mints a one-time code (shown on the parent panel). The hash is pre-synced to the child so it works with the parent offline. Redeem is a **timed bypass** (`override_until`) — it does **not** clear parent lock. Copy: **bypasses lock for 30 minutes**. Default TTL 24h. When the timer ends, parent lock and the schedule re-apply. Grant is extra cap, not unlock.

## Schedule

Each child **system** has a daily plan: allowed windows, seven weekdays, bedtime/wake that wrap midnight, and a daily cap. The child enforces the last policy locally (the parent can be at school NAT or asleep). Parent edits from the bar (per-day chips, **Weekdays** / **Weekend** presets, copy-to-all-days).

## Messaging

Short 1:1 notes parent ↔ each child over the mesh (280 characters, last 50 kept). Shown as `omarchy-notification-send` plus the panel. Not a chat app: no cloud, no groups, no media.

## Omarchy updates

The parent **Update** button (`hearth update push <id>`) sends `Wire::UpdatePush` to **that child**. The child runs `omarchy-update -y` and replies `UpdateResult`. The parent does **not** run `omarchy-update -y` itself. Checks use `omarchy-update-available` every 30 minutes (never `omarchy-update --check`). Push is best-effort; polkit may prompt on the child.

## CLI

```bash
hearth status --json          # full snapshot for the bar
hearth --json rpc             # one JSON object on stdin (bar actions; secrets stay off argv)
hearth pair create            # parent: prints code, words, ticket and QR
hearth pair join K7M-P2Q      # child: join with code (LAN) or hearth1:… ticket
hearth pair confirm           # mutual Trust this system
hearth grant <id> --minutes 30
hearth lock <id>
hearth unlock <id>
hearth update push <id>       # child applies omarchy-update -y
hearth ask --minutes 30       # child: request more time
hearth leave                  # child: ask the parent to allow leave (does not leave yet)
hearth forget <id>            # parent: remove a system (they are released)
hearth policy set <id> --limit 120 --bedtime 20:30
```

## Layout

Quattro bar-widget shape: the manifest loads `HearthBar.qml` (a `qs.Ui.BarWidget`); that file loads `Panel.qml`. One kind (`bar-widget`). Nested `Service.qml` and `LockOverlay.qml` are not extra plugin kinds.

The entry file is not named `BarWidget.qml` because a third-party plugin directory is an implicit QML import, and that filename collides with `qs.Ui.BarWidget` (`File name case mismatch`).

```
manifest.json              Omarchy plugin contract (must stay at repo root)
HearthBar.qml              Bar slot, icon, IPC, lock overlay host
Panel.qml                  Dropdown (pairing, schedule, messages)
HearthIcon.qml             House mark with ember badge
LockOverlay.qml            Per-monitor parental lock surface
Model.js                   Status parsing helpers
Service.qml                Polls `hearth status --json`; actions via `hearth rpc` on stdin
install.sh                 Builds from source, installs plugin and writes user unit
daemon/                    Rust sources for hearthd + hearth
systemd/hearthd.service    Reference user unit for the default prefix
.github/workflows/ci.yml   Build checks, tests and plugin contract
```

Schema 2 keeps a one-time `household.json.bak-v1` before migrating a v1 household. Treat this backup as sensitive.

## Uninstall

Same script, no sudo, no install hook:

```
./install.sh --uninstall            # parent: keeps pairing under ~/.local/share/hearth
./install.sh --uninstall --child    # child: requests leave, removes local state and v1 backup
```

On a child, `--uninstall` also detects `role: child` in `household.json` if you omit `--child`. That asks the parent to allow leave (if hearthd is up), then deletes `household.json` and its v1 backup. The parent still lists the system until they **Allow** that request or **Remove** it. `endpoint.key` stays so a later join is the same Iroh identity.

A child cannot drop out on their own from the bar. **Ask to leave** notifies the parent; **Allow** releases them. **Remove** on the parent is the same release without a request.

Omarchy may leave plugin backups at `~/.config/omarchy/plugins/.wolfe.hearth.bak.*`. The source checkout is separate.

## Incorporating into Omarchy

Same contract as the [Quattro bar-widget tutorial](https://omarchyplugins.com/develop.html) / `omarchy.clock`:

- `kinds: ["bar-widget"]` only
- `entryPoints.barWidget: "HearthBar.qml"` (a `BarWidget` that loads `Panel.qml` internally)
- `BarIconButton` + `KeyboardPanel` + `IpcHandler` target `wolfe.hearth`
- `hostWidget` / `switchPanel` / `closeForPopoutSwitch` forwarded from the slot widget
- `Process { command: ["hearth", "status", "--json"] }` for polls; writes go through `hearth --json rpc` on stdin
- no install hook, no sudo, no reserved `omarchy.*` id

## Privacy and security

Hearth is local household software. It does not open a cloud account, take screenshots, or keylog.

**What is stored (mode `0600`, under `~/.local/share/hearth/`)**

- `endpoint.key` — this system's Iroh identity
- `household.json` — pairing codes and tickets, schedules, override hashes and parent-side plaintext override codes, last-50 message threads, window class/title presence
- Pairing QR matrices and the 24-word list are **not** written to disk; they are derived for `hearth status` only

**What crosses the mesh (Iroh QUIC, hole-punch or n0 relay)**

- Device id, hostname, username label (`user@host`), online/home/school
- Focused window **class and title** (never pixels)
- Minutes used, lock/schedule/override hashes, short messages (≤280 characters)

n0 relays, when used, only see encrypted QUIC. They are not a household database.

**Local exposure**

- The bar sends pairing words, tickets, override codes, and message bodies to `hearth --json rpc` on **stdin**, not argv
- `hearthd` logs endpoint ids, grant minutes, and override **hash prefixes** — not message text, not override plaintext, not tickets
- Copying passes tickets or override codes as arguments to `wl-copy --sensitive`. Notifications also pass text as command arguments. Local process inspection and clipboard history may reveal these values.
- `hearthd.sock` is `0600` in `XDG_RUNTIME_DIR` (already user-only)

**Threat model (unchanged)**

Hearth is a household *norm*, not MDM. A determined person on the child system who stops `hearthd`, switches TTY, or edits `household.json` wins. Stopping the daemon **drops the lock overlay** (fail-open). CLI `hearth pair join --words '…'` still puts words on argv; use the bar join form when you care.

Status output and the journal may identify systems. Do not share raw output. Desktop notifications show message text on the receiving machine by design. Do not put secrets in Hearth messages.

## License

MIT — see [LICENSE](LICENSE).
