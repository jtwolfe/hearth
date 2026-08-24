use chrono::Datelike;
use hearth::hypr;
use hearth::ipc;
use hearth::mesh::{self, Mesh};
use hearth::migrate;
use hearth::pairing;
use hearth::proto::{Pairing, PathKind, Role, Rpc, RpcReply, TimeAsk, SCHEMA_V2};
use hearth::screen_time;
use hearth::store::{self, Household};
use hearth::updates;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

struct App {
    household: Household,
    pairing: Option<Pairing>,
    #[allow(dead_code)]
    mesh: Mesh,
    last_day: u32,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env().add_directive("hearth=info".parse()?),
        )
        .init();

    let path = store::household_path()?;
    let role = parse_role();
    let mut household = if path.exists() {
        store::load(&path).unwrap_or_else(|_| Household::new(role.clone(), whoami()))
    } else {
        Household::new(role, whoami())
    };
    let was_v1 = household.schema < SCHEMA_V2;
    migrate::apply_v1_schedules_if_needed(&mut household);

    let key_path = store::endpoint_key_path()?;
    let secret = mesh::load_or_create_key(&key_path)?;
    let mesh = Mesh::bind(secret).await?;
    let endpoint_id = mesh.id_hex();
    household.self_device.endpoint_id = endpoint_id.clone();
    migrate::rekey(&mut household, &endpoint_id);
    household.schema = SCHEMA_V2;
    if was_v1 && path.exists() {
        let _ = store::backup_v1_once(&path);
    }
    store::save(&path, &household)?;
    info!(id = %household.self_device.endpoint_id, "hearthd listening");

    let app = Arc::new(Mutex::new(App {
        last_day: chrono::Local::now().ordinal(),
        household,
        pairing: None,
        mesh,
    }));

    let listener = ipc::bind().await?;
    let tick_app = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            interval.tick().await;
            // Blocking subprocesses and Hyprland IPC must not hold the household
            // lock — a stuck `omarchy-update` used to freeze every `hearth status`.
            let update_available = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio::task::spawn_blocking(updates::update_available),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
            let focus = tokio::task::spawn_blocking(hypr::active_window)
                .await
                .ok()
                .and_then(Result::ok);

            let mut g = tick_app.lock().await;
            let app = &mut *g;
            screen_time::rollover_if_needed(&mut app.last_day, &mut app.household);
            screen_time::tick(&mut app.household);
            app.household.self_device.update_available = update_available;
            if app.household.self_device.locked {
                let _ = std::process::Command::new("loginctl")
                    .args(["lock-session"])
                    .status();
            }
            if let Some(focus) = focus {
                if !app.household.self_device.locked {
                    app.household.self_device.app_class = focus.class;
                    app.household.self_device.app_title = focus.title;
                }
            }
            if let Ok(p) = store::household_path() {
                let _ = store::save(&p, &app.household);
            }
        }
    });

    loop {
        let (mut stream, _) = listener.accept().await?;
        let app = app.clone();
        tokio::spawn(async move {
            let rpc = match ipc::read_rpc(&mut stream).await {
                Ok(r) => r,
                Err(e) => {
                    warn!("rpc: {e}");
                    return;
                }
            };
            let reply = handle(app, rpc).await;
            let _ = ipc::serve_one(stream, reply).await;
        });
    }
}

async fn handle(app: Arc<Mutex<App>>, rpc: Rpc) -> RpcReply {
    if matches!(rpc, Rpc::UpdatePush { .. }) {
        let result = tokio::task::spawn_blocking(updates::apply_update)
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("update task: {e}")));
        let g = app.lock().await;
        return match result {
            Ok(_) => RpcReply {
                ok: true,
                error: None,
                status: Some(g.household.status(g.pairing.clone())),
            },
            Err(e) => RpcReply {
                ok: false,
                error: Some(e.to_string()),
                status: Some(g.household.status(g.pairing.clone())),
            },
        };
    }

    let mut g = app.lock().await;
    let result: anyhow::Result<()> = match rpc {
        Rpc::Status => Ok(()),
        Rpc::PairCreate => {
            let code = pairing::short_code();
            let ticket = pairing::ticket(&g.household.self_device.endpoint_id, &code);
            g.pairing = Some(Pairing {
                code: code.clone(),
                ticket: ticket.clone(),
                host_id: g.household.self_device.id.clone(),
                guest_id: None,
                guest_endpoint: None,
            });
            info!("pairing {code}");
            eprintln!("{}", pairing::qr_string(&ticket));
            Ok(())
        }
        Rpc::PairJoin { code } => {
            if let Some(p) = g.pairing.clone() {
                if pairing::codes_match(&p.code, &code) {
                    g.pairing = Some(Pairing {
                        guest_id: Some(g.household.self_device.id.clone()),
                        guest_endpoint: Some(g.household.self_device.endpoint_id.clone()),
                        ..p
                    });
                    Ok(())
                } else {
                    Err(anyhow::anyhow!("code does not match"))
                }
            } else {
                Err(anyhow::anyhow!(
                    "no household is pairing — start from the parent system"
                ))
            }
        }
        Rpc::PairConfirm => {
            if let Some(p) = g.pairing.take() {
                if let Some(guest_id) = p.guest_id.clone() {
                    if g.household.self_device.id != guest_id {
                        let mut device = g.household.self_device.clone();
                        device.id = guest_id.clone();
                        device.name = guest_id.clone();
                        device.role = Role::Child;
                        device.paired = true;
                        device.online = true;
                        device.path = PathKind::Lan;
                        device.endpoint_id = p.guest_endpoint.clone().unwrap_or_default();
                        g.household.peers.insert(guest_id, device);
                    } else {
                        g.household.self_device.paired = true;
                    }
                }
                Ok(())
            } else {
                Err(anyhow::anyhow!("nothing to confirm"))
            }
        }
        Rpc::PairCancel => {
            g.pairing = None;
            Ok(())
        }
        Rpc::Grant { id, minutes } => {
            if let Some(d) = g.household.peer_mut(&id) {
                d.extra_minutes += minutes;
                d.locked = false;
            }
            Ok(())
        }
        Rpc::Lock { id } => {
            if let Some(d) = g.household.peer_mut(&id) {
                d.locked = true;
            }
            Ok(())
        }
        Rpc::Unlock { id } => {
            if let Some(d) = g.household.peer_mut(&id) {
                d.locked = false;
            }
            Ok(())
        }
        Rpc::UpdatePush { .. } => Ok(()),
        Rpc::Ask { minutes } => {
            let from = g.household.self_device.id.clone();
            let from_name = g.household.self_device.name.clone();
            g.household.asks.push(TimeAsk {
                id: format!("ask-{}", chrono::Utc::now().timestamp()),
                from,
                from_name,
                minutes,
            });
            Ok(())
        }
        Rpc::PolicySet { id, limit, bedtime } => {
            if let Some(d) = g.household.peer_mut(&id) {
                if let Some(n) = limit {
                    d.limit_minutes = n;
                }
                if let Some(b) = bedtime {
                    d.bedtime = b;
                }
            }
            Ok(())
        }
    };

    if let Ok(p) = store::household_path() {
        let _ = store::save(&p, &g.household);
    }

    match result {
        Ok(()) => RpcReply {
            ok: true,
            error: None,
            status: Some(g.household.status(g.pairing.clone())),
        },
        Err(e) => RpcReply {
            ok: false,
            error: Some(e.to_string()),
            status: Some(g.household.status(g.pairing.clone())),
        },
    }
}

fn parse_role() -> Role {
    match std::env::var("HEARTH_ROLE").ok().as_deref() {
        Some("child") => Role::Child,
        _ => Role::Parent,
    }
}

fn whoami() -> String {
    std::env::var("USER").unwrap_or_else(|_| "omarchy".into())
}
