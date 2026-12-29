use super::identity::{Card, Removal, Signed};
use crate::ProfileSummary;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddrV4};
use uuid::Uuid;

pub const DEFAULT_PORT: u16 = 37421;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub ip: Ipv4Addr,
    pub port: u16,
    /// Stable system interface ID so a DHCP address change need not break a group.
    #[serde(default)]
    pub adapter: String,
}
impl Binding {
    pub fn loopback() -> Self {
        Self {
            ip: Ipv4Addr::LOCALHOST,
            port: 0,
            adapter: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Adapter {
    pub ip: Ipv4Addr,
    pub name: String,
    pub adapter: String,
    #[serde(skip)]
    pub(super) mask: Ipv4Addr,
    #[serde(skip)]
    pub(super) broadcast: Option<Ipv4Addr>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// Local display only. Do not change the message format of older peers.
    pub client_version: &'static str,
    pub me: Uuid,
    pub name: String,
    pub groups: Vec<GroupInfo>,
    pub listening: Option<SocketAddrV4>,
    pub discoverable_until: Option<u64>,
    pub nearby: Vec<Nearby>,
    pub incoming: Vec<OfferInfo>,
    pub outgoing: Vec<OfferInfo>,
    pub error: Option<String>,
    pub notice: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GroupInfo {
    pub id: Uuid,
    pub name: String,
    pub active: bool,
    pub version: u64,
    pub owner: Uuid,
    pub visible: bool,
    pub check_updates: bool,
    pub binding: Binding,
    pub members: Vec<MemberInfo>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MemberInfo {
    pub id: Uuid,
    pub name: String,
    pub online: bool,
    pub address: Option<SocketAddrV4>,
    pub repository_uuid: Option<Uuid>,
    pub published_releases: Option<u64>,
    pub profiles: Vec<ProfileSummary>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Nearby {
    pub id: Uuid,
    pub name: String,
    pub address: SocketAddrV4,
    pub code: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OfferInfo {
    pub id: Uuid,
    pub group: Uuid,
    pub group_name: String,
    pub name: Option<String>,
    pub address: Option<SocketAddrV4>,
    pub code: Option<String>,
    pub expires_at: u64,
    pub from_file: bool,
    pub pending: bool,
    pub approved: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Ticket {
    pub schema_version: u16,
    pub id: Uuid,
    pub group: Uuid,
    pub group_name: String,
    pub owner: Card,
    pub address: SocketAddrV4,
    pub target: Option<Uuid>,
    pub expires_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Pulse {
    pub group: Uuid,
    pub peer: Uuid,
    pub version: u64,
    pub repository: Option<Uuid>,
    pub published_releases: Option<u64>,
    pub profiles: Vec<ProfileSummary>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum Request {
    Invite {
        ticket: Ticket,
    },
    Apply {
        id: Uuid,
        applicant: Card,
        port: u16,
    },
    Claim {
        id: Uuid,
        peer: Uuid,
        port: u16,
    },
    Decline {
        id: Uuid,
        peer: Uuid,
    },
    Roster {
        signed: Signed,
    },
    Removed {
        proof: Removal,
    },
    Status {
        group: Uuid,
        peer: Uuid,
        version: u64,
        port: u16,
        updates: bool,
    },
    Read {
        group: Uuid,
        peer: Uuid,
        repository: Uuid,
        query: super::super::Query,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "status",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(super) enum Response {
    Ok,
    Denied,
    Waiting,
    Joined(Signed),
    Online {
        pulse: Pulse,
        roster: Option<Signed>,
    },
    Data(super::super::Reply),
}
