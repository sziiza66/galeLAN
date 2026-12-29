//! Bounded requests over TLS. Legacy CLI invitations (v1) and persistent
//! device groups (v2) have separate listeners and authorization paths.
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use eyre::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

use crate::{Catalog, MAX_DOCUMENT, Manifest, Package};

mod client;
pub mod group;
mod server;
pub use client::Client;
pub use server::Share;

const TLS_NAME: &str = "gale-lan.invalid";
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_QUERY: usize = 2048;

/// A bearer credential that should be sent privately. Never log it or store
/// it in a profile. Its token and server certificate rotate on every start.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invitation {
    pub schema_version: u16,
    pub repository_uuid: Uuid,
    pub address: SocketAddr,
    certificate: String,
    token: Uuid,
}

fn check_address(addr: SocketAddr) -> Result<()> {
    // Radmin VPN uses 26.x.x.x. Require a specific interface even for hosts.
    let allowed = match addr.ip() {
        IpAddr::V4(ip) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.octets()[0] == 26
        }
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    };
    ensure!(
        allowed,
        "select a specific LAN, Radmin VPN or loopback address"
    );
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    repository_uuid: Uuid,
    token: Uuid,
    query: Query,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Query {
    Catalog,
    Profile {
        profile_uuid: Uuid,
        revision: Option<u64>,
    },
    Package {
        version_uuid: Uuid,
    },
    Archive {
        version_uuid: Uuid,
    },
    Configs {
        profile_uuid: Uuid,
        revision: u64,
        indices: Vec<u16>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Reply {
    Catalog(Catalog),
    Profile(Manifest),
    Package(Package),
    Archive(Package),
    Configs { size: u64 },
    Unavailable,
    Denied,
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= MAX_DOCUMENT + 1024, "oversized response");
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await?;
    Ok(())
}

async fn receive<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> Result<T> {
    let len = stream.read_u32().await? as usize;
    ensure!(len > 0 && len <= max, "invalid LAN message length");
    let mut buffer = vec![0; len];
    stream.read_exact(&mut buffer).await?;
    Ok(serde_json::from_slice(&buffer)?)
}
