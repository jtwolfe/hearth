# Hearth

Household mesh for [Omarchy](https://omarchy.org).

A top-bar widget (like Network and Display) plus a Rust daemon that pairs kids' **systems** over [Iroh](https://iroh.computer) — no cloud account, no box you have to run.

**Pair at home once. The mesh follows them to school.**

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

Omarchy plugins are **git clones of QML + `manifest.json`**. The plugin manager never runs install hooks and never asks for sudo. So Hearth is two pieces, same as Tailscale:

- **`wolfe.hearth` plugin** — bar icon + dropdown. Files live at the repo root (`manifest.json`, `Panel.qml`, …).
- **`hearth` / `hearthd` binaries** — shipped as GitHub Release assets (not cargo on the machine). Installed by `./install.sh`.

Plugin id is `wolfe.hearth` (`omarchy.*` is reserved for first-party). A PR upstream would rename it to `omarchy.hearth`.

`omarchy plugin add` only clones this repo. It does **not** run `install.sh` — that is Omarchy's contract. Use `./install.sh` on each system so the daemon, user unit, and bar widget all land together.

## Install (one script)

Needs [Omarchy](https://omarchy.org) and [GitHub CLI](https://cli.github.com/) logged in as someone who can read the private `jtwolfe/hearth` repo (`gh auth status`).

```bash
# once per system
gh repo clone jtwolfe/hearth ~/src/hearth
cd ~/src/hearth

# parent
./install.sh

# each child
./install.sh --child
```

If this directory already exists, `git pull` then run `./install.sh` again.

That will:

1. Download `hearth` + `hearthd` from the latest [GitHub Release](https://github.com/jtwolfe/hearth/releases) for your CPU (`x86_64` or `aarch64`)
2. Put them in `~/.local/bin`
3. Enable `hearthd.service` as a **user** unit (`systemctl --user enable --now hearthd.service` — not a system unit; `WantedBy=default.target`)
4. Copy this checkout's QML + `manifest.json` into `~/.config/omarchy/plugins/wolfe.hearth/` and pin the house icon on the right of the bar

The user unit puts `/usr/share/omarchy/bin` on `PATH` so `omarchy-update-available`, `omarchy-update`, `omarchy-shell`, and `omarchy-notification-send` resolve. `install.sh` does **not** change UFW.

Check it:

```bash
systemctl --user status hearthd.service
hearth status
```

The house mark should appear on the right of the top bar (next to the tray). Click it. Parent: **Pair a system**. Child: **Join with a code**.

### From source (only if you want to)

```bash
./install.sh --from-source
```

Needs a recent Rust toolchain. Prefer the release binaries; that is the supported path. `--from-source` still installs the plugin from this checkout.

## Pairing (ticket first)

1. Parent opens Hearth → **Pair a system**, or `hearth pair create`. That command prints the **six-character code**, the **ticket**, and an ASCII QR on **stdout**. The panel shows the same QR + ticket.
2. **Ticket/QR is the real join path** — on the same LAN and off it. Scan the QR or paste the `hearth1:…` ticket on the child.
3. Same LAN, opportunistic: the six-character code *may* work via UDP multicast (`239.18.42.1:18442`). Stock Omarchy UFW is `ufw default deny incoming`, and many APs filter multicast, so the code is a shortcut, not a requirement. `install.sh` does **not** open firewall ports. Optional, if you want the LAN code: `ufw allow 18442/udp`.
4. Both sides confirm (**Trust this system**). Device ids stay in `~/.local/share/hearth/`.

After that, reconnect is endpoint-id → hole punch. School NATs often need a relay for the first packets; traffic upgrades to direct when it can.

## Lock overlay

Parental lock is a Hearth overlay, not `omarchy.lock` / the child's login password.

- One overlay per bar instance, on **that** screen only (Omarchy instantiates the widget once per monitor).
- Visibility is polled `status.self.locked`.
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
hearth pair create            # parent: prints code + ticket + ASCII QR
hearth pair join K7M-P2Q      # child: join with code (LAN) or hearth1:… ticket
hearth pair confirm           # mutual Trust this system
hearth grant <id> --minutes 30
hearth lock <id>
hearth unlock <id>
hearth update push <id>       # child applies omarchy-update -y
hearth ask --minutes 30       # child: request more time
hearth policy set <id> --limit 120 --bedtime 20:30
```

## Layout

```
manifest.json              Omarchy plugin contract (must stay at repo root)
Panel.qml                  Bar icon + dropdown
HearthIcon.qml             House mark with ember badge
Model.js                   Status parsing helpers
Service.qml                Polls `hearth status --json`
install.sh                 Downloads release bins + copies plugin + enables systemd user unit
daemon/                    Rust sources for hearthd + hearth
systemd/hearthd.service    Template (install.sh rewrites ExecStart)
.github/workflows/         CI + optional tagged builds of prebuilt bins
```

## Releases

`./install.sh` (without `--from-source`) downloads the latest GitHub Release tarball for your CPU:

- `hearth-<ver>-x86_64-unknown-linux-gnu.tar.gz`
- `hearth-<ver>-aarch64-unknown-linux-gnu.tar.gz`

Each tarball contains `hearth`, `hearthd`, and `hearthd.service`.

`.github/workflows/release.yml` can build those on a `v*` tag. If GitHub Actions is unavailable, pack locally and attach with `gh release create`:

```
(cd daemon && cargo build --release --locked --bins)
stage=$(mktemp -d)
install -m 0755 daemon/target/release/hearth daemon/target/release/hearthd "$stage/"
install -m 0644 systemd/hearthd.service "$stage/"
ver=0.2.0
tar -C "$stage" -czf hearth-${ver}-x86_64-unknown-linux-gnu.tar.gz hearth hearthd hearthd.service
gh release create v${ver} ./hearth-${ver}-x86_64-unknown-linux-gnu.tar.gz
```

Pin a release with `./install.sh --version v0.2.0`.

Upgrade: `git pull && ./install.sh` (restarts the user unit, recopies QML). Schema 2 daemons keep a one-time `household.json.bak-v1` before the first schema-2 save; a rolled-back v1 daemon does not understand schema 2, so keep that backup if you might downgrade.

## Uninstall

Not an install hook. From a shell:

```
omarchy plugin remove wolfe.hearth --yes    # backups ~/.config/omarchy/plugins/.wolfe.hearth.bak.*
systemctl --user disable --now hearthd.service
rm -f ~/.config/systemd/user/hearthd.service
rm -f ~/.local/bin/hearth ~/.local/bin/hearthd
# optional household wipe
rm -rf ~/.local/share/hearth
# leftovers
#   ~/.config/omarchy/plugins/.wolfe.hearth.bak.*
#   ~/.local/share/hearth/household.json.bak-v1  (if you only remove bins)
```

## Incorporating into Omarchy

Same contract as `omarchy.tailscale`:

- `kinds: ["bar-widget"]`
- `entryPoints.barWidget: "Panel.qml"`
- `BarIconButton` + `KeyboardPanel` + `IpcHandler` target `wolfe.hearth`
- `Process { command: ["hearth", "status", "--json"] }`
- no install hook, no sudo, no reserved `omarchy.*` id

A first-party port would move the QML into `shell/plugins/`, rename the id to `omarchy.hearth`, and package `hearthd` like other Omarchy user services.

## Privacy

- No cloud account
- No screenshots
- No keylogging
- Presence is window class + title only
- Endpoint tickets and household state stay on the machines
- n0 relays (optional path) only see encrypted QUIC traffic; they are not a household database

## License

MIT — see [LICENSE](LICENSE).
