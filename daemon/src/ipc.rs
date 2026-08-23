use crate::proto::{Rpc, RpcReply, Status};
use anyhow::Context;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

pub fn socket_path() -> PathBuf {
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(runtime).join(crate::proto::SOCKET_NAME)
}

pub async fn bind() -> anyhow::Result<UnixListener> {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    UnixListener::bind(&path).context("bind hearthd.sock")
}

pub async fn serve_one(stream: UnixStream, reply: RpcReply) -> anyhow::Result<()> {
    let mut stream = stream;
    let body = serde_json::to_vec(&reply)?;
    stream.write_all(&body).await?;
    stream.write_all(b"\n").await?;
    Ok(())
}

pub async fn read_rpc(stream: &mut UnixStream) -> anyhow::Result<Rpc> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    serde_json::from_str(line.trim()).context("parse rpc")
}

pub async fn call(rpc: &Rpc) -> anyhow::Result<RpcReply> {
    let mut stream = UnixStream::connect(socket_path())
        .await
        .context("hearthd is not running")?;
    stream.write_all(&serde_json::to_vec(rpc)?).await?;
    stream.write_all(b"\n").await?;
    stream.shutdown().await.ok();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    serde_json::from_str(&line).context("parse reply")
}

pub fn print_status(status: &Status, json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(status).unwrap());
        return;
    }
    println!("Hearth  {}", status.self_device.name);
    println!("role    {:?}", status.role);
    println!("id      {}", status.self_device.endpoint_id);
    for d in &status.devices {
        if d.id == status.self_device.id {
            continue;
        }
        println!(
            "{:<12} {:<8} {:>4}m/{}m  {}",
            d.name,
            if d.online { "online" } else { "offline" },
            d.minutes_today,
            d.limit_minutes + d.extra_minutes,
            d.app_title.clone().unwrap_or_else(|| "idle".into())
        );
    }
}
