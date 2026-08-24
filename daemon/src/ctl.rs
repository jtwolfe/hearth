use clap::{Parser, Subcommand};
use hearth::ipc;
use hearth::pairing;
use hearth::policy;
use hearth::proto::{Rpc, Schedule};

#[derive(Parser)]
#[command(name = "hearth", about = "Control Hearth, the Omarchy household mesh")]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Status,
    Pair {
        #[command(subcommand)]
        action: PairCmd,
    },
    Grant {
        id: String,
        #[arg(long)]
        minutes: u32,
        #[arg(long)]
        ask_id: Option<String>,
    },
    Deny {
        ask_id: String,
    },
    Lock {
        id: String,
    },
    Unlock {
        id: String,
    },
    Update {
        #[command(subcommand)]
        action: UpdateCmd,
    },
    Ask {
        #[arg(long, default_value_t = 30)]
        minutes: u32,
    },
    Policy {
        #[command(subcommand)]
        action: PolicyCmd,
    },
    Override {
        #[command(subcommand)]
        action: OverrideCmd,
    },
    Message {
        #[command(subcommand)]
        action: MessageCmd,
    },
}

#[derive(Subcommand)]
enum PairCmd {
    Create,
    Join {
        code: String,
    },
    Confirm {
        #[arg(long)]
        name: Option<String>,
    },
    Cancel,
}

#[derive(Subcommand)]
enum UpdateCmd {
    Push { id: String },
}

#[derive(Subcommand)]
enum OverrideCmd {
    Generate {
        id: String,
        #[arg(long, default_value_t = 30)]
        minutes: u32,
        #[arg(long, default_value_t = 86400)]
        ttl: u64,
    },
    Redeem {
        code: String,
    },
}

#[derive(Subcommand)]
enum PolicyCmd {
    Set {
        id: String,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        bedtime: Option<String>,
        #[arg(long)]
        wake: Option<String>,
        #[arg(long, value_name = "HH:MM-HH:MM")]
        window: Vec<String>,
        #[arg(long, value_name = "DAY")]
        day: Option<String>,
        /// Full Schedule JSON. When set, shortcuts are ignored.
        /// `--json '{...}'` is remapped to this (global `--json` stays output).
        #[arg(long, value_name = "SCHEDULE")]
        schedule: Option<String>,
    },
}

#[derive(Subcommand)]
enum MessageCmd {
    Send {
        id: String,
        #[arg(long)]
        text: String,
    },
    Read {
        id: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse_from(argv_for_clap());
    let pair_join_ticket = matches!(
        &cli.command,
        Commands::Pair {
            action: PairCmd::Join { code }
        } if pairing::parse_join(code).ok().is_some_and(|j| matches!(j, pairing::JoinInput::Ticket { .. }))
    );
    let pair_create = matches!(
        &cli.command,
        Commands::Pair {
            action: PairCmd::Create
        }
    );
    let pair_join = matches!(
        &cli.command,
        Commands::Pair {
            action: PairCmd::Join { .. }
        }
    );
    let print_override_id = match &cli.command {
        Commands::Override {
            action: OverrideCmd::Generate { id, .. },
        } => Some(id.clone()),
        _ => None,
    };

    let rpc = match cli.command {
        Commands::Status => Rpc::Status,
        Commands::Pair { action } => match action {
            PairCmd::Create => Rpc::PairCreate,
            PairCmd::Join { code } => Rpc::PairJoin { code },
            PairCmd::Confirm { name } => Rpc::PairConfirm { name },
            PairCmd::Cancel => Rpc::PairCancel,
        },
        Commands::Grant {
            id,
            minutes,
            ask_id,
        } => Rpc::Grant {
            id,
            minutes,
            ask_id,
        },
        Commands::Deny { ask_id } => Rpc::Deny { ask_id },
        Commands::Lock { id } => Rpc::Lock { id },
        Commands::Unlock { id } => Rpc::Unlock { id },
        Commands::Update { action } => match action {
            UpdateCmd::Push { id } => Rpc::UpdatePush { id },
        },
        Commands::Ask { minutes } => Rpc::Ask { minutes },
        Commands::Policy { action } => match action {
            PolicyCmd::Set {
                id,
                limit,
                bedtime,
                wake,
                window,
                day,
                schedule,
            } => {
                let schedule = match schedule {
                    Some(raw) => Some(parse_schedule_json(&raw)?),
                    None => None,
                };
                let windows = if window.is_empty() {
                    None
                } else {
                    let mut parsed = Vec::with_capacity(window.len());
                    for w in window {
                        parsed.push(policy::parse_window(&w)?);
                    }
                    Some(parsed)
                };
                Rpc::PolicySet {
                    id,
                    limit,
                    bedtime,
                    wake,
                    schedule,
                    windows,
                    day,
                }
            }
        },
        Commands::Override { action } => match action {
            OverrideCmd::Generate { id, minutes, ttl } => Rpc::OverrideGenerate {
                id,
                minutes: Some(minutes),
                ttl_secs: Some(ttl),
            },
            OverrideCmd::Redeem { code } => Rpc::OverrideRedeem { code },
        },
        Commands::Message { action } => match action {
            MessageCmd::Send { id, text } => Rpc::MessageSend { id, body: text },
            MessageCmd::Read { id } => Rpc::MessageRead { id },
        },
    };

    if pair_join_ticket && !cli.json {
        println!("connecting via Iroh…");
    }

    let reply = ipc::call(&rpc).await?;
    if let Some(err) = reply.error {
        eprintln!("{err}");
        std::process::exit(1);
    }
    if let Some(status) = reply.status {
        if cli.json {
            ipc::print_status(&status, true);
        } else if pair_create {
            if let Some(p) = &status.pairing {
                println!("{}", p.code);
                println!("{}", p.ticket);
                println!("{}", pairing::qr_string(&p.ticket));
            }
        } else if pair_join {
            println!("trusted?  run: hearth pair confirm");
        } else if let Some(id) = print_override_id {
            let code = status
                .devices
                .iter()
                .find(|d| d.id == id || d.endpoint_id == id)
                .and_then(|d| d.r#override.as_ref())
                .map(|o| o.code.as_str())
                .filter(|c| !c.is_empty());
            if let Some(code) = code {
                println!("{code}");
            } else {
                ipc::print_status(&status, false);
            }
        } else {
            ipc::print_status(&status, false);
        }
    }
    Ok(())
}

fn parse_schedule_json(raw: &str) -> anyhow::Result<Schedule> {
    serde_json::from_str(raw).map_err(|e| anyhow::anyhow!("invalid schedule JSON: {e}"))
}

/// Global `--json` is a bool output flag. `policy set --json '{...}'` is a
/// Schedule payload — rewrite that form to `--schedule` before clap.
fn argv_for_clap() -> Vec<String> {
    let args: Vec<String> = std::env::args().collect();
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--json" && i + 1 < args.len() {
            let next = args[i + 1].trim_start();
            if next.starts_with('{') || next.starts_with('[') {
                out.push("--schedule".into());
                out.push(args[i + 1].clone());
                i += 2;
                continue;
            }
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}
