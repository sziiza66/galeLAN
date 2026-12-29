//! Thin Gale adapter. Keep all storage, protocol and validation in the LAN crate.
use std::{collections::BTreeMap, path::PathBuf};

use eyre::{Result, ensure, eyre};
use gale_lan::{Catalog, Draft, Manifest, Package, Plan, Repository, Update, gale::Installed};
use tauri::{AppHandle, State, command};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{state::ManagerExt, util::cmd};

pub mod configs;
pub mod dependencies;
pub mod groups;
mod install;
mod origin;
pub(crate) mod storage;

#[derive(Default)]
pub struct LanState {
    pub(crate) storage: storage::Storage,
    profile_action: Mutex<()>,
}

impl LanState {
    fn begin_action(&self) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        self.profile_action
            .try_lock()
            .map_err(|_| eyre!("a LAN profile operation is in progress"))
    }
}

async fn blocking<T: Send + 'static>(
    ws: &storage::Workspace,
    job: impl FnOnce(Repository) -> Result<T> + Send + 'static,
) -> cmd::Result<T> {
    let path = ws.repository.clone();
    Ok(tokio::task::spawn_blocking(move || job(Repository::open(path)?)).await??)
}

#[command]
pub async fn lan_catalog(state: State<'_, LanState>) -> cmd::Result<Catalog> {
    let ws = state.storage.read().await;
    blocking(&ws, |repo| repo.catalog()).await
}

#[command]
pub async fn lan_publish_zip(
    state: State<'_, LanState>,
    game: String,
    path: PathBuf,
) -> cmd::Result<Package> {
    let ws = state.storage.read().await;
    blocking(&ws, move |repo| repo.publish_zip(&game, path)).await
}

#[command]
pub async fn lan_draft(
    state: State<'_, LanState>,
    app: AppHandle,
    profile_id: i64,
    pins: BTreeMap<String, Uuid>,
) -> cmd::Result<Draft> {
    let ws = state.storage.read().await;
    let (game, name, installed) = {
        let manager = app.lock_manager();
        let (game, profile) = manager.profile_by_id(profile_id)?;
        if app.install_queue().lock().has_any_for_profile(profile_id) {
            return Err(eyre!("wait for the profile installation to finish").into());
        }
        let installed = profile
            .mods
            .iter()
            .map(|m| match &m.kind {
                super::ProfileModKind::Thunderstore(item) => Installed::Catalog {
                    backend: Some(
                        match item.id.backend {
                            crate::thunderstore::Backend::Thunderstore => "Thunderstore",
                            crate::thunderstore::Backend::Hexium => "Hexium",
                        }
                        .to_owned(),
                    ),
                    package_uuid: item.id.package_uuid,
                    version_uuid: item.id.version_uuid,
                    full_name: item.ident.to_string(),
                    enabled: m.enabled,
                },
                super::ProfileModKind::Local(item) => Installed::Local {
                    name: item.name.clone(),
                    version: item.version.clone(),
                    enabled: m.enabled,
                },
            })
            .collect();
        (game.slug.to_string(), profile.name.clone(), installed)
    };
    blocking(&ws, move |repo| repo.from_gale(game, name, installed, pins)).await
}

#[command]
pub async fn lan_publish_profile(
    app: AppHandle,
    state: State<'_, LanState>,
    draft: Draft,
    update: Option<Update>,
    configs: Option<configs::Selection>,
) -> cmd::Result<Manifest> {
    let ws = state.storage.read().await;
    blocking(&ws, move |repo| {
        let files = configs.map(|c| c.load(&app, &draft.game)).transpose()?;
        repo.publish_with_configs(draft, update, files)
    })
    .await
}

#[command]
pub async fn lan_profile(
    state: State<'_, LanState>,
    profile_uuid: Uuid,
    revision: Option<u64>,
) -> cmd::Result<Manifest> {
    let ws = state.storage.read().await;
    blocking(&ws, move |repo| repo.profile(profile_uuid, revision)).await
}

#[command]
pub async fn lan_delete_profile(
    state: State<'_, LanState>,
    target: origin::Origin,
) -> cmd::Result<()> {
    let ws = state.storage.read().await;
    let _guard = state.begin_action()?;
    blocking(&ws, move |repo| {
        repo.delete_profile(target.repository_uuid, target.profile_uuid, target.revision)
    })
    .await
}

#[command]
pub async fn lan_unsubscribe(
    state: State<'_, LanState>,
    target: origin::Origin,
) -> cmd::Result<()> {
    let ws = state.storage.read().await;
    let _guard = state.begin_action()?;
    blocking(&ws, move |repo| {
        repo.unsubscribe(target.repository_uuid, target.profile_uuid, target.revision)
    })
    .await
}

#[command]
pub async fn lan_origin(app: AppHandle, profile_id: i64) -> cmd::Result<Option<origin::Origin>> {
    let path = app.lock_manager().profile_by_id(profile_id)?.1.path.clone();
    Ok(tokio::task::spawn_blocking(move || origin::read(&path)).await??)
}

#[command]
pub async fn lan_subscriptions(state: State<'_, LanState>) -> cmd::Result<Vec<Manifest>> {
    let ws = state.storage.read().await;
    blocking(&ws, |repo| repo.subscriptions()).await
}

#[command]
pub async fn lan_browse(
    state: State<'_, LanState>,
    group: Uuid,
    peer: Uuid,
) -> cmd::Result<Catalog> {
    let ws = state.storage.read().await;
    Ok(ws.node().await?.client(group, peer)?.catalog().await?)
}

#[command]
pub async fn lan_fetch(
    state: State<'_, LanState>,
    group: Uuid,
    peer: Uuid,
    package: Package,
) -> cmd::Result<PathBuf> {
    let ws = state.storage.read().await;
    let repo = blocking(&ws, Ok).await?;
    ws.node()
        .await?
        .client(group, peer)?
        .fetch(&repo, &package)
        .await?;
    blocking(&ws, move |repo| repo.verified_path(&package)).await
}

#[command]
pub async fn lan_preview(
    state: State<'_, LanState>,
    group: Uuid,
    peer: Uuid,
    profile_uuid: Uuid,
) -> cmd::Result<Plan> {
    let ws = state.storage.read().await;
    let repo = blocking(&ws, Ok).await?;
    Ok(ws
        .node()
        .await?
        .client(group, peer)?
        .preview(&repo, profile_uuid)
        .await?)
}

#[command]
pub async fn lan_pull(
    state: State<'_, LanState>,
    group: Uuid,
    peer: Uuid,
    reviewed: Manifest,
) -> cmd::Result<Plan> {
    let ws = state.storage.read().await;
    let _guard = state.begin_action()?;
    let repo = blocking(&ws, Ok).await?;
    Ok(ws
        .node()
        .await?
        .client(group, peer)?
        .pull(&repo, &reviewed)
        .await?)
}

// Explicit read-only source for people who already manage their game with stock Gale.
// Listing and creating the mod draft are independent of the optional config selection.
fn stock_db() -> eyre::Result<PathBuf> {
    Ok(dirs_next::data_dir()
        .ok_or_else(|| eyre!("missing data folder"))?
        .join("com.kesomannen.gale/data.sqlite3"))
}

#[command]
pub async fn lan_stock_profiles(game: String) -> cmd::Result<Vec<(String, u64)>> {
    Ok(tokio::task::spawn_blocking(move || -> Result<_> {
        let path = stock_db()?;
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let conn = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        conn.pragma_update(None, "query_only", true)?;
        let mut stmt = conn.prepare(
            "SELECT name,json_array_length(mods) FROM profiles WHERE game_slug=? ORDER BY name",
        )?;
        let rows = stmt.query_map([game], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
    .await??)
}

#[command]
pub async fn lan_stock_draft(
    state: State<'_, LanState>,
    game: String,
    name: String,
    pins: BTreeMap<String, Uuid>,
) -> cmd::Result<Draft> {
    let ws = state.storage.read().await;
    blocking(&ws, move |repo| {
        repo.read_gale_profile(&stock_db()?, game, name, pins)
    })
    .await
}

/// Materialize a previously fetched revision. The new name is chosen locally.
/// Never use a peer's profile name as a target path or overwrite a working profile.
#[command]
pub async fn lan_install_copy(
    app: AppHandle,
    state: State<'_, LanState>,
    reviewed: Manifest,
    target_name: String,
    configs: Option<configs::Install>,
) -> cmd::Result<i64> {
    let ws = state.storage.read().await;
    let _guard = state.begin_action()?;
    let repo = blocking(&ws, Ok).await?;
    Ok(install::create(&app, repo, reviewed, target_name, configs).await?)
}

fn check_snapshot(repo: &Repository, m: &Manifest) -> Result<()> {
    m.validate(m.repository_uuid, m.profile_uuid)?;
    if m.repository_uuid == repo.id() {
        let own = repo.profile(m.profile_uuid, Some(m.revision))?;
        ensure!(
            own == *m,
            "review the published version before creating a profile"
        );
        return Ok(());
    }
    let saved = repo.subscription(m.repository_uuid, m.profile_uuid)?;
    ensure!(
        saved.as_ref() == Some(m),
        "pull and review this exact revision before installing"
    );
    Ok(())
}
