use clap::{Parser, Subcommand};
use hearth::ipc;
use hearth::proto::Rpc;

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
}

#[derive(Subcommand)]
enum PairCmd {
    Create,
    Join { code: String },
    Confirm,
    Cancel,
}

#[derive(Subcommand)]
enum UpdateCmd {
    Push { id: String },
}

#[derive(Subcommand)]
enum PolicyCmd {
    Set {
        id: String,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        bedtime: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let rpc = match cli.command {
        Commands::Status => Rpc::Status,
        Commands::Pair { action } => match action {
            PairCmd::Create => Rpc::PairCreate,
            PairCmd::Join { code } => Rpc::PairJoin { code },
            PairCmd::Confirm => Rpc::PairConfirm,
            PairCmd::Cancel => Rpc::PairCancel,
        },
        Commands::Grant { id, minutes } => Rpc::Grant { id, minutes },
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
            } => Rpc::PolicySet {
                id,
                limit,
                bedtime,
            },
        },
    };

    let reply = ipc::call(&rpc).await?;
    if let Some(err) = reply.error {
        eprintln!("{err}");
        std::process::exit(1);
    }
    if let Some(status) = reply.status {
        ipc::print_status(&status, cli.json);
    }
    Ok(())
}
