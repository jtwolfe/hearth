//! Iroh mesh. Pairing stores endpoint ids; reconnect is hole-punch first, relay fallback.

use crate::proto::{Wire, ALPN};
use crate::store;
use anyhow::Context;
use iroh::endpoint::{presets, Endpoint};
use iroh::{EndpointAddr, SecretKey};
use std::path::Path;

pub struct Mesh {
    pub endpoint: Endpoint,
}

/// Load `endpoint.key` or mint one and persist it (0o600) before the first bind.
pub fn load_or_create_key(path: &Path) -> anyhow::Result<SecretKey> {
    match read_key(path) {
        Ok(secret) => {
            store::set_mode_600(path).context("chmod endpoint.key")?;
            Ok(secret)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let secret = SecretKey::generate();
            match store::write_bytes_600_exclusive(path, &secret.to_bytes()) {
                Ok(()) => Ok(secret),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    read_key(path).context("read endpoint.key")
                }
                Err(e) => Err(e).context("persist endpoint.key"),
            }
        }
        Err(e) => Err(e).context("read endpoint.key"),
    }
}

fn read_key(path: &Path) -> std::io::Result<SecretKey> {
    let bytes = std::fs::read(path)?;
    let arr: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "endpoint.key must be 32 bytes",
        )
    })?;
    Ok(SecretKey::from_bytes(&arr))
}

impl Mesh {
    pub async fn bind(secret: SecretKey) -> anyhow::Result<Self> {
        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .context("bind iroh endpoint")?;
        Ok(Self { endpoint })
    }

    pub fn id_hex(&self) -> String {
        self.endpoint.id().to_string()
    }

    pub async fn send(&self, addr: EndpointAddr, msg: &Wire) -> anyhow::Result<()> {
        let conn = self
            .endpoint
            .connect(addr, ALPN)
            .await
            .context("connect peer")?;
        let (mut send, mut recv) = conn.open_bi().await.context("open bi")?;
        let bytes = serde_json::to_vec(msg)?;
        send.write_all(&bytes).await?;
        send.finish()?;
        let _ = recv.read_to_end(8 * 1024).await;
        conn.close(0u32.into(), b"ok");
        Ok(())
    }

    pub async fn accept_once(&self) -> anyhow::Result<Wire> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or_else(|| anyhow::anyhow!("endpoint closed"))?;
        let conn = incoming.await.context("accept conn")?;
        let (_send, mut recv) = conn.accept_bi().await.context("accept bi")?;
        let bytes = recv.read_to_end(64 * 1024).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    #[test]
    fn key_survives_crash_before_bind() {
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        let first = load_or_create_key(&path).unwrap();
        let bytes = first.to_bytes();
        // Crash-before-bind: file already on disk, next start must not mint another.
        let second = load_or_create_key(&path).unwrap();
        assert_eq!(bytes, second.to_bytes());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn endpoint_key_created_0o600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        load_or_create_key(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exclusive_create_does_not_replace_winner() {
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        let first = load_or_create_key(&path).unwrap();
        let other = [9u8; 32];
        let err = store::write_bytes_600_exclusive(&path, &other).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        let second = load_or_create_key(&path).unwrap();
        assert_eq!(first.to_bytes(), second.to_bytes());
        assert_ne!(second.to_bytes(), other);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn crash_before_dest_exists_may_mint() {
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        // Leftover unique tmp, dest never linked — next start must still mint.
        std::fs::write(dir.join("endpoint.key.1.0.tmp"), [1u8; 32]).unwrap();
        assert!(!path.exists());
        let key = load_or_create_key(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), key.to_bytes());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        let _ = std::fs::remove_dir_all(dir);
    }
}
