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
    let listener = UnixListener::bind(&path).context("bind hearthd.sock")?;
    crate::store::set_mode_600(&path).context("chmod hearthd.sock")?;
    Ok(listener)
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
    if let Some(p) = &status.pairing {
        println!("pairing  {}", p.code);
        if !p.words.is_empty() {
            println!("words    {}", p.words.join(" "));
        }
        println!("ticket   {}", p.ticket);
        if let Some(g) = p.guest_id.as_deref().or(p.guest_endpoint.as_deref()) {
            let label = p
                .guest_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(g);
            println!("guest    {label}");
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lan;
    use crate::store;

    #[tokio::test]
    async fn isolates_xdg_runtime_data_and_lan_port() {
        let _g = lan::ENV_LOCK.lock().await;
        let data = store::test_dir();
        let run = store::test_dir();
        let prev_data = std::env::var("XDG_DATA_HOME").ok();
        let prev_run = std::env::var("XDG_RUNTIME_DIR").ok();
        let prev_lan = std::env::var("HEARTH_LAN").ok();
        let prev_port = std::env::var("HEARTH_LAN_PORT").ok();
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("XDG_RUNTIME_DIR", &run);
        std::env::set_var("HEARTH_LAN_PORT", "18499");
        std::env::set_var("HEARTH_LAN", "1");

        let house = store::household_path().unwrap();
        assert!(
            house.starts_with(&data),
            "household.json under XDG_DATA_HOME, got {}",
            house.display()
        );
        assert_eq!(socket_path(), run.join("hearthd.sock"));
        assert_eq!(lan::port(), 18499);

        match prev_data {
            Some(v) => std::env::set_var("XDG_DATA_HOME", v),
            None => std::env::remove_var("XDG_DATA_HOME"),
        }
        match prev_run {
            Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
            None => std::env::remove_var("XDG_RUNTIME_DIR"),
        }
        match prev_lan {
            Some(v) => std::env::set_var("HEARTH_LAN", v),
            None => std::env::remove_var("HEARTH_LAN"),
        }
        match prev_port {
            Some(v) => std::env::set_var("HEARTH_LAN_PORT", v),
            None => std::env::remove_var("HEARTH_LAN_PORT"),
        }
        let _ = std::fs::remove_dir_all(data);
        let _ = std::fs::remove_dir_all(run);
    }

    #[tokio::test]
    async fn bind_socket_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let _g = lan::ENV_LOCK.lock().await;
        let run = store::test_dir();
        let prev_run = std::env::var("XDG_RUNTIME_DIR").ok();
        std::env::set_var("XDG_RUNTIME_DIR", &run);
        let listener = bind().await.expect("bind");
        let mode = std::fs::metadata(socket_path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "hearthd.sock must not be world-readable");
        drop(listener);
        match prev_run {
            Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
            None => std::env::remove_var("XDG_RUNTIME_DIR"),
        }
        let _ = std::fs::remove_dir_all(run);
    }
}
