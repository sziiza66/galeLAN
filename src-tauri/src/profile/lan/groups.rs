//! Group control calls from the LAN page. No tokens or device keys enter the webview.
use super::{LanState, storage::Workspace};
use crate::state::ManagerExt;
use crate::util::{cmd, path::default_app_data_dir};
use eyre::{Context, Result, eyre};
use gale_lan::{
    Repository,
    peer::group::{self, Adapter, Binding, Node, Snapshot, Vault},
};
use serde::Deserialize;
use std::{net::SocketAddrV4, path::PathBuf, sync::Arc};
use tauri::{AppHandle, Manager, State, command};
use uuid::Uuid;

struct DeviceVault;
impl DeviceVault {
    fn entry(id: Uuid) -> Result<keyring::Entry> {
        Ok(keyring::Entry::new(
            "local.galelan.app.device",
            &id.to_string(),
        )?)
    }
}
impl Vault for DeviceVault {
    fn save(&self, id: Uuid, key: &[u8]) -> Result<()> {
        Self::entry(id)?
            .set_secret(key)
            .wrap_err("saving LAN device identity")
    }
    fn load(&self, id: Uuid) -> Result<Vec<u8>> {
        Self::entry(id)?
            .get_secret()
            .wrap_err("opening LAN device identity")
    }
}

impl Workspace {
    pub(super) async fn node(&self) -> Result<Arc<Node>> {
        let node = self
            .node
            .get_or_try_init(|| async {
                let root = self.membership.clone();
                let catalog = self.repository.clone();
                tokio::task::spawn_blocking(move || -> Result<_> {
                    let repo = Repository::open(&catalog)?;
                    let name = std::env::var("COMPUTERNAME")
                        .or_else(|_| std::env::var("HOSTNAME"))
                        .unwrap_or_else(|_| "Gale".into());
                    Ok(Arc::new(Node::open(repo, &root, &name, &DeviceVault)?))
                })
                .await?
            })
            .await?;
        Ok(Arc::clone(node))
    }
}

/// Restore the selected group on launch, even if the LAN page is not open.
/// A fresh install has no network activity until the user opts in.
pub fn resume(app: AppHandle) {
    let state = app.state::<LanState>();
    let storage = state.storage.clone();
    {
        let prefs = app.lock_prefs();
        let mut ws = storage.try_write().expect("LAN not initialized yet");
        *ws = Workspace::at(&prefs.data_dir, &default_app_data_dir());
    }
    tauri::async_runtime::spawn(resume_listener(storage));
}

pub(crate) async fn resume_listener(storage: super::storage::Storage) {
    let ws = storage.read().await;
    if ws.should_resume()
        && let Err(error) = ws.node().await
    {
        tracing::warn!("Failed to resume the active LAN group: {error}");
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    Create {
        name: String,
        binding: Binding,
        visible: bool,
        check_updates: bool,
    },
    Select {
        group: Option<Uuid>,
    },
    Settings {
        group: Uuid,
        binding: Binding,
        visible: bool,
        check_updates: bool,
    },
    Forget {
        group: Uuid,
    },
    Remove {
        group: Uuid,
        peer: Uuid,
    },
    Discover {
        binding: Option<Binding>,
    },
    Probe {
        address: SocketAddrV4,
    },
    Invite {
        peer: Uuid,
        code: String,
    },
    SaveFile {
        path: PathBuf,
    },
    LoadFile {
        path: PathBuf,
    },
    Approve {
        id: Uuid,
        code: String,
    },
    Cancel {
        id: Uuid,
    },
    Decline {
        id: Uuid,
    },
    Accept {
        id: Uuid,
        binding: Binding,
        visible: bool,
        check_updates: bool,
    },
}

#[command]
pub async fn lan_adapters() -> cmd::Result<Vec<Adapter>> {
    Ok(tokio::task::spawn_blocking(group::adapters).await??)
}

#[command]
pub async fn lan_status(
    state: State<'_, LanState>,
    initialize: bool,
) -> cmd::Result<Option<Snapshot>> {
    let ws = state.storage.read().await;
    if !initialize && ws.node.get().is_none() {
        return Ok(None);
    }
    Ok(Some(ws.node().await?.snapshot()))
}

#[command]
pub async fn lan_group(state: State<'_, LanState>, operation: Operation) -> cmd::Result<Snapshot> {
    let ws = state.storage.read().await;
    let node = ws.node().await?;
    use Operation::*;
    match operation {
        Create {
            name,
            binding,
            visible,
            check_updates,
        } => {
            node.create(name.trim().into(), binding, visible, check_updates)?;
        }
        Select { group } => node.select(group)?,
        Settings {
            group,
            binding,
            visible,
            check_updates,
        } => node.settings(group, binding, visible, check_updates)?,
        Forget { group } => node.forget(group)?,
        Remove { group, peer } => node.remove_member(group, peer).await?,
        Discover { binding } => node.look(binding)?,
        Probe { address } => node.probe(address)?,
        Invite { peer, code } => node.invite(peer, &code).await?,
        Approve { id, code } => node.approve(id, &code)?,
        Cancel { id } => node.cancel(id)?,
        Decline { id } => node.decline(id).await?,
        Accept {
            id,
            binding,
            visible,
            check_updates,
        } => node.accept(id, binding, visible, check_updates).await?,
        SaveFile { path } => {
            if path
                .extension()
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
            {
                return Err(eyre!("choose a new .json file").into());
            }
            let n = node.clone();
            tokio::task::spawn_blocking(move || n.save_invite(&path)).await??;
        }
        LoadFile { path } => {
            let n = node.clone();
            tokio::task::spawn_blocking(move || n.load_invite(&path)).await??;
        }
    }
    Ok(node.snapshot())
}
