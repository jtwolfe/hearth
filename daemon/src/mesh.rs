//! Iroh mesh. Pairing stores endpoint ids; reconnect is hole-punch first, relay fallback.

use crate::proto::{Wire, ALPN};
use anyhow::Context;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub struct Mesh {
    pub endpoint: Endpoint,
}

impl Mesh {
    pub async fn bind() -> anyhow::Result<Self> {
        let endpoint = Endpoint::builder(presets::N0)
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
        let _ = recv.read_to_end(8).await;
        conn.close(0u8.into(), b"ok");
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
