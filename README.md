# Hearth

Household mesh for [Omarchy](https://omarchy.org).

A top-bar widget (like Network and Display) plus a Rust daemon that pairs kids' laptops over [Iroh](https://iroh.computer) — no cloud account, no box you have to run.

**Pair at home once. The mesh follows them to school.**

## What it does

| Role | Capabilities |
| --- | --- |
| **Parent** | See kids online/home/school, focused app, minutes used, grant +30m, lock, push Omarchy updates |
| **Child** | Remaining time, bedtime, ask for more minutes |

Presence is the Hyprland window class — never a screenshot or a keylog.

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

- **`wolfe.hearth` plugin** — bar icon + dropdown. Installed with `omarchy plugin add`.
- **`hearth` / `hearthd` binaries** — shipped as GitHub Release assets (not cargo on the laptop). Installed by `./install.sh`.

Plugin id is `wolfe.hearth` (`omarchy.*` is reserved for first-party). A PR upstream would rename it to `omarchy.hearth`.

## Install (one script)

Repo is private, so you need [GitHub CLI](https://cli.github.com/) logged in as someone who can read `jtwolfe/hearth`.

```bash
# once per machine
gh repo clone jtwolfe/hearth ~/src/hearth
cd ~/src/hearth

# parent laptop
./install.sh

# each kid laptop
./install.sh --child
```

That will:

1. Download `hearth` + `hearthd` from the latest [GitHub Release](https://github.com/jtwolfe/hearth/releases) for your CPU
2. Put them in `~/.local/bin`
3. Enable `hearthd.service` as a user unit
4. Run `omarchy plugin add git@github.com:jtwolfe/hearth.git --enable` and pin the widget on the right of the bar

`omarchy plugin add` only clones this git repo (manifest + QML). It does **not** run `install.sh` — that is Omarchy's contract, and we follow it.

### From source (only if you want to)

```bash
./install.sh --from-source
```

Needs a recent Rust toolchain. Prefer the release binaries; that is the supported path.

## Pairing (no public server of yours)

1. Parent opens Hearth → **Pair a laptop**, or `hearth pair create`. Panel shows a QR and a six-character code.
2. Same LAN: the code is enough.
3. Off-LAN: scan the QR (or paste the ticket). Iroh's n0 relays help *find* the endpoint and punch holes; they are not a household database.
4. Both sides confirm. Device ids stay in `~/.local/share/hearth/`.

After that, reconnect is endpoint-id → hole punch. School NATs often need a relay for the first packets; traffic upgrades to direct when it can.

## CLI

```bash
hearth status --json          # full snapshot for the bar
hearth pair create            # parent: start pairing (prints QR + code)
hearth pair join K7M-P2Q      # child: join with code
hearth pair confirm           # mutual trust
hearth grant <id> --minutes 30
hearth lock <id>
hearth unlock <id>
hearth update push <id>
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
install.sh                 Downloads release bins + enables plugin + systemd
daemon/                    Rust sources for hearthd + hearth
systemd/hearthd.service    Template (install.sh rewrites ExecStart)
.github/workflows/         CI + tagged releases of prebuilt bins
```

## Releases

Pushing a `v*` tag builds glibc binaries on GitHub Actions and attaches:

- `hearth-<ver>-x86_64-unknown-linux-gnu.tar.gz`
- `hearth-<ver>-aarch64-unknown-linux-gnu.tar.gz`

Each tarball contains `hearth`, `hearthd`, and `hearthd.service`.

```bash
git tag v0.1.0
git push origin v0.1.0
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
- Endpoint tickets and household state stay on the machines
- n0 relays (optional path) only see encrypted QUIC traffic

## License

MIT — see [LICENSE](LICENSE).
