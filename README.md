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

- **QML plugin** — bar icon + dropdown, same pattern as `omarchy.tailscale`
- **`hearthd`** — user systemd service; owns the Iroh endpoint and policy ledger
- **`hearth`** — CLI the plugin shells out to (`hearth status --json`)

Plugin id is `wolfe.hearth` (`omarchy.*` is reserved for first-party). A PR upstream would rename it to `omarchy.hearth`.

## Pairing (no public server of yours)

1. Parent opens Hearth → **Pair a laptop**. Panel shows a QR (full Iroh `EndpointTicket`) and a six-character code.
2. Same LAN: the code is enough — `hearthd` advertises via mDNS.
3. Off-LAN: scan the QR (or paste the ticket). Iroh's n0 relays help *find* the endpoint and punch holes; they are not a household database.
4. Both sides confirm the endpoint fingerprint. Device ids are stored locally under `~/.local/share/hearth/`.

After that, reconnect is endpoint-id → hole punch. School NATs often need a relay for the first packets; traffic upgrades to direct when it can.

## Install on Omarchy

```bash
# 1. Daemon
git clone git@github.com:jtwolfe/hearth.git
cd hearth/daemon
cargo install --path . --bins
mkdir -p ~/.config/systemd/user
cp ../systemd/hearthd.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now hearthd.service

# Role: parent (default) or child
# HEARTH_ROLE=child systemctl --user restart hearthd

# 2. Plugin
omarchy plugin add git@github.com:jtwolfe/hearth.git --enable
omarchy bar move wolfe.hearth --section right --index 0
```

Or copy the plugin files into `~/.config/omarchy/plugins/wolfe.hearth/` and run:

```bash
omarchy-shell shell rescanPlugins
```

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
manifest.json          Omarchy plugin manifest (bar-widget)
Panel.qml              Bar icon + dropdown panel
HearthIcon.qml         House mark with ember badge
Model.js               Status parsing helpers
Service.qml            Polls `hearth status --json`
daemon/                Rust workspace
  Cargo.toml
  src/
    main.rs            hearthd entry
    ctl.rs             hearth CLI
    lib.rs
    proto.rs           wire + RPC types
    mesh.rs            Iroh endpoint
    pairing.rs         codes + tickets + QR
    store.rs           household.json ledger
    hypr.rs            active window via Hyprland IPC
    screen_time.rs     idle-aware minute ledger
    updates.rs         omarchy-update check / apply
    ipc.rs             Unix socket JSON-RPC
systemd/hearthd.service
scripts/install.sh
```

## Incorporating into Omarchy

This follows the same contract as `omarchy.tailscale`:

- `kinds: ["bar-widget"]`
- `BarIconButton` + `KeyboardPanel` + `PanelHero`
- `IpcHandler` target `wolfe.hearth`
- `Process { command: ["hearth", "status", "--json"] }`

A first-party port would:

1. Move QML into `shell/plugins/panels/hearth/`
2. Rename the id to `omarchy.hearth`
3. Package `hearthd` like other Omarchy user services
4. Keep Iroh out of the QML process

## Privacy

- No cloud account
- No screenshots
- No keylogging
- Endpoint tickets and household state stay on the machines
- n0 relays (optional path) only see encrypted QUIC traffic

## License

MIT — see [LICENSE](LICENSE).
