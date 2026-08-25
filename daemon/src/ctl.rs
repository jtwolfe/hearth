use anyhow::Context;
use clap::{Parser, Subcommand};
use hearth::ipc;
use hearth::pairing;
use hearth::policy;
use hearth::proto::{Rpc, Schedule};
use std::io::BufRead;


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
    /// Read one JSON RPC object from stdin (panel uses this so secrets stay off argv).
    Rpc,
    /// Child: ask the parent to release this system. Does not leave until they Allow.
    Leave,
    /// Parent: release a child system (they drop lock and pairing).
    Forget {
        id: String,
    },
}

#[derive(Subcommand)]
enum PairCmd {
    Create,
    Join {
        /// Ticket (`hearth1:…`) or 6-character LAN code. Omit when using --words.
        #[arg(default_value = "")]
        input: String,
        /// 24-word BIP39 encoding of the parent endpoint (use with --code).
        #[arg(long)]
        words: Option<String>,
        /// Session code when joining with --words.
        #[arg(long)]
        code: Option<String>,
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
    let pair_join_ticket = match &cli.command {
        Commands::Pair {
            action: PairCmd::Join {
                input,
                words,
                code,
            },
        } => join_blob(input, words.as_deref(), code.as_deref())
            .ok()
            .and_then(|b| pairing::parse_join(&b).ok())
            .is_some_and(|j| matches!(j, pairing::JoinInput::Ticket { .. })),
        _ => false,
    };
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
        Commands::Rpc => read_rpc_stdin()?,
        Commands::Status => Rpc::Status,
        Commands::Pair { action } => match action {
            PairCmd::Create => Rpc::PairCreate,
            PairCmd::Join {
                input,
                words,
                code,
            } => Rpc::PairJoin {
                code: join_blob(&input, words.as_deref(), code.as_deref())?,
                words: None,
            },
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
        Commands::Leave => Rpc::Leave,
        Commands::Forget { id } => Rpc::Forget { id },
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
                if !p.words.is_empty() {
                    for (i, w) in p.words.iter().enumerate() {
                        print!("{:>2}. {:<12}", i + 1, w);
                        if i % 4 == 3 {
                            println!();
                        }
                    }
                    if p.words.len() % 4 != 0 {
                        println!();
                    }
                }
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

fn read_rpc_stdin() -> anyhow::Result<Rpc> {
    // One JSON object, one line. read_to_string waits for EOF; the bar's
    // Quickshell Process write() never closes stdin, so Pair/lock/etc hung.
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("read rpc json")?;
    let line = line.trim();
    if line.is_empty() {
        anyhow::bail!("need a JSON rpc on stdin");
    }
    serde_json::from_str(line).context("parse rpc json")
}

fn join_blob(
    input: &str,
    words: Option<&str>,
    code: Option<&str>,
) -> anyhow::Result<String> {
    if let Some(w) = words.map(str::trim).filter(|s| !s.is_empty()) {
        let session = code
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let t = input.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t)
                }
            })
            .ok_or_else(|| anyhow::anyhow!("need --code with --words"))?;
        return pairing::ticket_from_words(w, session);
    }
    let input = input.trim();
    if input.is_empty() {
        anyhow::bail!("need a ticket, a 6-character code, or --words plus --code");
    }
    Ok(input.to_string())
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
