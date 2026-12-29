//! Materialize one reviewed snapshot in a fresh Gale profile.
//! Always address the staging profile by ID across awaits, never by active_profile().
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Read},
    path::Path,
};

use eyre::{Context, OptionExt, Result, ensure, eyre};
use gale_lan::{Entry, Manifest, Package, Repository};
use tauri::AppHandle;
use tempfile::TempDir;
use uuid::Uuid;
use zip::ZipArchive;

use super::configs;
use crate::{
    game::Game,
    profile::{
        LocalMod, Profile, ProfileMod, ProfileModKind,
        install::{InstallOptions, ModInstall},
    },
    state::ManagerExt,
    thunderstore::{Backend, PackageManifest, Thunderstore},
};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

struct Prepared {
    dir: TempDir,
    item: LocalMod,
    enabled: bool,
}

fn prepare_local(
    repo: &Repository,
    game: Game,
    base: &Path,
    package: &Package,
    enabled: bool,
) -> Result<Prepared> {
    let bytes = repo.verified_bytes(package)?;
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut json = String::new();
    zip.by_name("manifest.json")?.read_to_string(&mut json)?;
    let manifest: PackageManifest = serde_json::from_str(json.trim_start_matches('\u{feff}'))?;
    let dir = tempfile::Builder::new()
        .prefix("lan-package-")
        .tempdir_in(base)?;
    let mut installer = game.mod_loader.installer_for(&package.name);
    installer.extract(zip, &package.name, dir.path().to_owned())?;
    let item = LocalMod {
        uuid: package.package_uuid,
        name: manifest.name,
        author: manifest.author,
        version: Some(manifest.version_number),
        description: Some(manifest.description),
        dependencies: Some(manifest.dependencies),
        file_size: package.file_size,
        ..Default::default()
    };
    Ok(Prepared { dir, item, enabled })
}

fn prepare_locals(
    repo: &Repository,
    game: Game,
    base: &Path,
    snapshot: &Manifest,
) -> Result<Vec<Prepared>> {
    super::check_snapshot(repo, snapshot)?;
    ensure!(
        game.slug == snapshot.game,
        "select the snapshot's game in Gale first"
    );
    // A profile may deliberately omit dependencies. Only install entries
    // approved by the user. Dependency advice is separate from integrity checks.
    let mut local = Vec::new();
    for entry in &snapshot.mods {
        if let Entry::Lan { package, enabled } = entry {
            local.push(prepare_local(repo, game, base, package, *enabled)?);
        }
    }
    Ok(local)
}

fn public_installs(catalog: &Thunderstore, snapshot: &Manifest) -> Result<Vec<ModInstall>> {
    let mut result = Vec::new();
    for entry in &snapshot.mods {
        if let Entry::Thunderstore(item) = entry {
            let found = catalog
                .get_mod(item.package_uuid, item.version_uuid, Backend::Thunderstore)
                .wrap_err_with(|| {
                    format!(
                        "required Thunderstore release unavailable: {}",
                        item.full_name
                    )
                })?;
            ensure!(
                found.ident().to_string() == item.full_name,
                "Thunderstore name/ID mismatch for {}",
                item.full_name
            );
            result.push(ModInstall::new(found).with_state(item.enabled));
        }
    }
    Ok(result)
}

fn short_text(dir: &Path, name: &str) -> Option<String> {
    let path = dir.join(name);
    if fs::metadata(&path).ok()?.len() > 1024 * 1024 {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn install_local(profile: &mut Profile, prepared: Prepared) -> Result<()> {
    let Prepared {
        dir,
        mut item,
        enabled,
    } = prepared;
    let mut installer = profile.game.mod_loader.installer_for(&item.name);
    installer.install(dir.path(), &item.name, profile)?;
    if let Some(folder) = installer.mod_dir(&item.name, profile) {
        let icon = folder.join("icon.png");
        item.icon = icon.is_file().then_some(icon);
        item.readme = short_text(&folder, "README.md");
        item.changelog = short_text(&folder, "CHANGELOG.md");
    }
    let id = item.uuid;
    profile.mods.push(ProfileMod::new_local(item));
    if !enabled {
        profile.force_toggle_mod(id)?;
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        Profile::is_valid_name(name) && gale_lan::valid_profile_folder(name),
        "invalid local profile name"
    );
    Ok(())
}

fn finalize(
    profile: &mut Profile,
    snapshot: &Manifest,
    prepared: Vec<Prepared>,
    settings: Option<&configs::Prepared>,
    name: &str,
) -> Result<()> {
    ensure!(
        profile.mods.len() + prepared.len() == snapshot.mods.len(),
        "incomplete public install"
    );
    for item in prepared {
        install_local(profile, item)?;
    }
    let order: HashMap<Uuid, _> = snapshot
        .mods
        .iter()
        .enumerate()
        .map(|(i, m)| (m.package_uuid(), i))
        .collect();
    profile
        .mods
        .sort_by_key(|m| order.get(&m.uuid()).copied().unwrap_or(usize::MAX));
    for (installed, expected) in profile.mods.iter().zip(&snapshot.mods) {
        ensure!(
            installed.uuid() == expected.package_uuid() && installed.enabled == expected.enabled(),
            "installed mod or toggle mismatch"
        );
        if let ProfileModKind::Thunderstore(ts) = &installed.kind {
            ensure!(
                ts.id.version_uuid == expected.version_uuid(),
                "installed release mismatch"
            );
        }
    }
    if let Some(settings) = settings {
        settings
            .apply(&profile.path, profile.game)
            .context("applying selected configs")?;
    }
    super::origin::write(&profile.path, snapshot)?;
    let old = profile.path.clone();
    profile.rename(name.to_owned())?;
    for m in &mut profile.mods {
        if let ProfileModKind::Local(item) = &mut m.kind
            && let Some(suffix) = item
                .icon
                .as_ref()
                .and_then(|path| path.strip_prefix(&old).ok())
        {
            item.icon = Some(profile.path.join(suffix));
        }
    }
    Ok(())
}

pub(super) async fn create(
    app: &AppHandle,
    repo: Repository,
    snapshot: Manifest,
    name: String,
    configs: Option<configs::Install>,
) -> Result<i64> {
    validate_name(&name)?;
    let (game, root) = {
        let manager = app.lock_manager();
        let g = manager.active_game();
        (g.game, g.path.join("profiles"))
    };
    ensure!(!root.join(&name).try_exists()?, "choose a new profile name");
    let previous = configs
        .as_ref()
        .and_then(|c| c.previous_profile_id)
        .map(|profile_id| configs::Source::Local { profile_id }.resolve(app, &snapshot.game))
        .transpose()?;
    let (prepared, snapshot, staging, settings) = tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&root)?;
        let locals = prepare_locals(&repo, game, &root, &snapshot)?;
        let settings = configs::Prepared::prepare(
            &root,
            game,
            &repo,
            &snapshot,
            configs.as_ref(),
            previous.as_ref(),
        )?;
        let stage = tempfile::Builder::new()
            .prefix("lan-staging-")
            .tempdir_in(&root)?;
        Ok::<_, eyre::Report>((locals, snapshot, stage, settings))
    })
    .await??;

    let (id, installs) = {
        let mut manager = app.lock_manager();
        ensure!(
            manager.active_game == game,
            "active game changed during preparation"
        );
        let installs = public_installs(&app.lock_thunderstore(), &snapshot)?;
        let g = manager.active_game_mut();
        ensure!(
            g.path.join("profiles") == staging.path().parent().unwrap(),
            "Gale data directory changed"
        );
        ensure!(
            !g.profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&name)),
            "choose a new profile name"
        );
        let active = g.active_profile_id;
        let id = g
            .create_profile(name.clone(), Some(staging.path().to_owned()), app.db())?
            .id;
        g.active_profile_id = active;
        if let Err(error) = app.db().save_profile(g.profile(id)?) {
            g.profiles.retain(|p| p.id != id);
            return Err(error);
        }
        (id, installs)
    };

    let result = app
        .install_queue()
        .install(installs, id, InstallOptions::default(), app)
        .await;
    let mut manager = app.lock_manager();
    let active = manager.active_game == game;
    let g = manager
        .games
        .get_mut(game)
        .ok_or_eyre("game removed during installation")?;
    let profile = g.profile_mut(id)?;
    ensure!(
        profile.path == staging.path() && profile.name == name,
        "staging profile changed during installation"
    );
    let result = result
        .map_err(|e| eyre!(e))
        .and_then(|()| finalize(profile, &snapshot, prepared, settings.as_ref(), &name));
    if let Err(error) = result {
        // Only forget our own staging row. TempDir owns the disposable directory.
        g.forget_profile(id, app.db())?;
        if active {
            g.save(app)?;
        }
        return Err(error);
    }
    profile.save(app, false)?;
    if active {
        g.save(app)?;
    }
    Ok(id)
}
