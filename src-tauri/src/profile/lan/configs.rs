//! Bridge to Gale's config discovery, export exclusions and safe importer.
//! The webview only supplies a profile identity and reviewed file metadata.
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use eyre::{Context, OptionExt, Result, ensure};
use gale_lan::{
    ConfigFile, MAX_CONFIG_BYTES, MAX_CONFIG_FILES, MAX_CONFIG_TOTAL, Manifest, Repository,
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, command};
use tempfile::TempDir;

use super::LanState;
use crate::{
    game::{self, Game},
    profile::{
        export::find_config,
        import::{ImportOptions, import_config},
    },
    state::ManagerExt,
    util::cmd,
};

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Source {
    Local { profile_id: i64 },
    Stock { name: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub file: ConfigFile,
    pub included: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub files: Vec<Choice>,
    pub skipped: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    source: Option<Source>,
    files: Vec<ConfigFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Install {
    pub paths: Vec<String>,
    pub previous_profile_id: Option<i64>,
}

pub(super) struct ProfileFiles {
    root: PathBuf,
    game: Game,
    excluded: HashSet<PathBuf>,
}

impl Source {
    pub(super) fn resolve(&self, app: &AppHandle, slug: &str) -> Result<ProfileFiles> {
        let game = game::from_slug(slug).ok_or_eyre("unknown config game")?;
        match self {
            Self::Stock { name } => ProfileFiles::stock(&super::stock_db()?, game, name),
            Self::Local { profile_id } => {
                ensure!(
                    !app.install_queue().lock().has_any_for_profile(*profile_id),
                    "wait for the profile installation to finish"
                );
                let manager = app.lock_manager();
                let (source, profile) = manager.profile_by_id(*profile_id)?;
                ensure!(
                    source == game && !profile.missing,
                    "invalid config source for this game"
                );
                Ok(ProfileFiles {
                    root: profile.path.clone(),
                    game,
                    excluded: profile.excluded_export_files.clone(),
                })
            }
        }
    }
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

/// Walk existing ancestors as well as the leaf. In particular Windows
/// junctions must not redirect config reads or writes outside the profile.
fn regular_file(base: &Path, relative: &str) -> Result<bool> {
    ensure!(
        gale_lan::config_path_allowed(relative),
        "invalid config path"
    );
    let root = fs::symlink_metadata(base)?;
    ensure!(root.is_dir() && !is_link(&root), "invalid config directory");
    let mut path = base.to_owned();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            !is_link(&meta)
                && if parts.peek().is_some() {
                    meta.is_dir()
                } else {
                    meta.is_file()
                },
            "unsafe config location: {relative}"
        );
    }
    Ok(true)
}

fn local_bytes(base: &Path, path: &str) -> Result<Vec<u8>> {
    ensure!(regular_file(base, path)?, "missing config: {path}");
    let file = File::open(base.join(path)).wrap_err_with(|| format!("opening {path}"))?;
    ensure!(
        file.metadata()?.len() <= MAX_CONFIG_BYTES,
        "config exceeds 8 MiB: {path}"
    );
    let mut data = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_CONFIG_BYTES,
        "config exceeds 8 MiB: {path}"
    );
    Ok(data)
}

impl ProfileFiles {
    fn stock(db: &Path, game: Game, name: &str) -> Result<Self> {
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.pragma_update(None, "query_only", true)?;
        let (root, excluded): (String, Option<String>) = conn
            .query_row(
                "SELECT path, excluded_export_files FROM profiles WHERE game_slug=?1 AND name=?2",
                [game.slug.as_ref(), name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .context("reading export settings from the selected Gale profile")?;
        let excluded = excluded
            .as_deref()
            .map(serde_json::from_str::<Option<HashSet<PathBuf>>>)
            .transpose()?
            .flatten()
            .unwrap_or_default();
        Ok(Self {
            root: root.into(),
            game,
            excluded,
        })
    }

    fn candidates(&self) -> Result<BTreeMap<String, bool>> {
        let meta = fs::symlink_metadata(&self.root)?;
        ensure!(
            self.root.is_absolute() && meta.is_dir() && !is_link(&meta),
            "invalid config source"
        );
        let mut items = BTreeMap::new();
        for path in find_config(&self.root, self.game.mod_loader.mod_config_dirs()) {
            let Some(text) = path.to_str() else { continue };
            let key = text.replace(std::path::MAIN_SEPARATOR, "/");
            if gale_lan::config_path_allowed(&key) {
                items.insert(key, !self.excluded.contains(&path));
            }
        }
        Ok(items)
    }

    fn list(&self) -> Result<Listing> {
        let mut files = Vec::new();
        let mut skipped = 0;
        for (path, included) in self.candidates()? {
            let Ok(bytes) = local_bytes(&self.root, &path) else {
                skipped += 1;
                continue;
            };
            files.push(Choice {
                file: ConfigFile::from_bytes(path, &bytes)?,
                included,
            });
        }
        Ok(Listing { files, skipped })
    }

    fn collect(&self, files: Vec<ConfigFile>) -> Result<Vec<(ConfigFile, Vec<u8>)>> {
        ensure!(files.len() <= MAX_CONFIG_FILES, "too many config files");
        let mut allowed = self.candidates()?;
        let mut total = 0;
        let mut selected = Vec::new();
        for file in files {
            ensure!(
                allowed.remove(&file.path).is_some(),
                "config selection changed, refresh the list"
            );
            let bytes = local_bytes(&self.root, &file.path)?;
            file.verify(&bytes)
                .context("refresh the config selection before publishing")?;
            total += file.file_size;
            ensure!(total <= MAX_CONFIG_TOTAL, "selected configs exceed 32 MiB");
            selected.push((file, bytes));
        }
        Ok(selected)
    }
}

#[command]
pub async fn lan_config_files(
    app: AppHandle,
    state: State<'_, LanState>,
    game: String,
    source: Source,
) -> cmd::Result<Listing> {
    let _guard = state.storage.read().await;
    Ok(tokio::task::spawn_blocking(move || source.resolve(&app, &game)?.list()).await??)
}

impl Selection {
    pub(super) fn load(self, app: &AppHandle, game: &str) -> Result<Vec<(ConfigFile, Vec<u8>)>> {
        if self.files.is_empty() {
            return Ok(Vec::new());
        }
        self.source
            .ok_or_eyre("choose a config source")?
            .resolve(app, game)?
            .collect(self.files)
    }
}

/// Defaults to the author's files. A local source is read only when explicitly
/// selected and is never stored in a subscription or published on the network.
pub(super) struct Prepared {
    dir: TempDir,
    paths: Vec<String>,
}

fn destination(path: &str) -> String {
    // The Gale importer also accepts r2modman's historical config/ prefix.
    if path.starts_with("config/") {
        format!("BepInEx/{path}")
    } else {
        path.to_owned()
    }
}

impl Prepared {
    pub(super) fn prepare(
        base: &Path,
        game: Game,
        repo: &Repository,
        manifest: &Manifest,
        selection: Option<&Install>,
        previous: Option<&ProfileFiles>,
    ) -> Result<Option<Self>> {
        let paths = selection.map(|s| s.paths.as_slice());
        let mut wanted: HashSet<_> = paths
            .unwrap_or_default()
            .iter()
            .map(String::as_str)
            .collect();
        ensure!(
            paths.is_none_or(|p| p.len() == wanted.len()),
            "duplicate config selection"
        );
        let mut entries = BTreeMap::new();
        for file in &manifest.configs {
            if paths.is_none() || wanted.remove(file.path.as_str()) {
                let path = destination(&file.path);
                ensure!(
                    entries
                        .insert(path.to_lowercase(), (path, Some(file)))
                        .is_none(),
                    "ambiguous config destination"
                );
            }
        }
        ensure!(wanted.is_empty(), "unknown config selection");
        if let Some(local) = previous {
            ensure!(local.game == game, "local settings belong to another game");
            for path in local.candidates()?.into_keys() {
                entries
                    .entry(destination(&path).to_lowercase())
                    .or_insert((path, None));
            }
        }
        if entries.is_empty() {
            return Ok(None);
        }
        ensure!(
            entries.len() <= MAX_CONFIG_FILES,
            "too many combined config files"
        );
        let dir = tempfile::Builder::new()
            .prefix("lan-settings-")
            .tempdir_in(base)?;
        let mut paths = Vec::new();
        let mut total = 0;
        for (path, remote) in entries.into_values() {
            let bytes = match remote {
                Some(file) => repo.config_bytes(file)?,
                None => local_bytes(&previous.ok_or_eyre("no source profile")?.root, &path)?,
            };
            total += bytes.len() as u64;
            ensure!(total <= MAX_CONFIG_TOTAL, "combined configs exceed 32 MiB");
            let output = destination(&path);
            ensure!(
                gale_lan::config_path_allowed(&output),
                "invalid config name"
            );
            let dest = dir.path().join(&output);
            fs::create_dir_all(dest.parent().ok_or_eyre("no config parent")?)?;
            fs::write(dest, bytes)?;
            paths.push(output);
        }
        // Check the same loader-specific rules on the receiving side as well.
        ensure!(
            find_config(dir.path(), game.mod_loader.mod_config_dirs()).count() == paths.len(),
            "profile contains unsupported config locations"
        );
        Ok(Some(Self { dir, paths }))
    }

    pub(super) fn apply(&self, staging: &Path, game: Game) -> Result<()> {
        // Only called on a new disposable profile, before the final rename.
        // Unlink existing mod defaults first: they may be linked to Gale's cache.
        for path in &self.paths {
            if regular_file(staging, path)? {
                fs::remove_file(staging.join(path))?;
            }
        }
        import_config(
            staging,
            self.dir.path(),
            game.mod_loader.mod_config_dirs(),
            |_| true,
            &ImportOptions::default().merge(true),
        )?;
        for path in &self.paths {
            ensure!(
                regular_file(staging, path)?,
                "Gale did not install config {path}"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gale_lan::{
        Draft,
        peer::{Client, Share},
    };
    use tempfile::tempdir;

    fn game() -> Game {
        game::from_slug("lethal-company").unwrap()
    }
    fn write(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)?;
        Ok(())
    }

    #[test]
    fn stock_gale_selection_is_read_only_and_change_after_review_is_rejected() -> Result<()> {
        let home = tempdir()?;
        let profile = home.path().join("test 1");
        let main = "BepInEx/config/Крузер.cfg";
        let personal = "BepInEx/config/user/controls.json";
        write(&profile, main, b"1")?;
        write(&profile, personal, b"{}")?;
        write(&profile, "BepInEx/config/unsafe.DLL", b"ignore")?;
        write(&profile, "_state/hidden.json", b"ignore")?;
        write(&profile, "BepInEx/plugins/Mod/manifest.json", b"ignore")?;
        write(&profile, "settings.ini", b"x=1")?;
        let db = home.path().join("stock.sqlite3");
        let conn = Connection::open(&db)?;
        conn.execute_batch("CREATE TABLE profiles(name,game_slug,path,excluded_export_files)")?;
        let excluded = serde_json::to_string(&[PathBuf::from(personal)])?;
        conn.execute(
            "INSERT INTO profiles VALUES('test 1','lethal-company',?1,?2)",
            rusqlite::params![profile.to_str().unwrap(), excluded],
        )?;
        drop(conn);
        let before = fs::read(&db)?;
        let source = ProfileFiles::stock(&db, game(), "test 1")?;
        let listing = source.list()?;
        assert_eq!(listing.files.len(), 3);
        assert!(
            listing
                .files
                .iter()
                .any(|c| c.file.path == personal && !c.included)
        );
        let files: Vec<_> = listing
            .files
            .into_iter()
            .filter(|c| c.included)
            .map(|c| c.file)
            .collect();
        assert_eq!(source.collect(files.clone())?.len(), 2);
        write(&profile, main, b"2")?;
        assert!(source.collect(files).is_err());
        let extra = ConfigFile::from_bytes("unrelated.cfg".to_owned(), b"1")?;
        assert!(source.collect(vec![extra]).is_err());
        assert_eq!(before, fs::read(&db)?);
        Ok(())
    }

    #[tokio::test]
    async fn settings_transfer_to_clean_copy_without_changing_mod_cache_or_personal_profile()
    -> Result<()> {
        let root = tempdir()?;
        let dir = root.path();
        let host = Repository::open(dir.join("host"))?;
        let guest = Repository::open(dir.join("guest"))?;
        let common = "BepInEx/config/balance.cfg";
        let personal = "BepInEx/config/audio.cfg";
        let local_only = "BepInEx/config/shortcuts.cfg";
        let local = ProfileFiles {
            game: game(),
            root: dir.join("my-profile"),
            excluded: HashSet::new(),
        };
        write(&local.root, personal, b"mine")?;
        write(&local.root, common, b"local")?;
        write(&local.root, local_only, b"private")?;
        let draft = Draft {
            game: "lethal-company".into(),
            name: "Settings".into(),
            mods: vec![],
        };
        let files = vec![
            (
                ConfigFile::from_bytes(common.into(), b"server")?,
                b"server".to_vec(),
            ),
            (
                ConfigFile::from_bytes(personal.into(), b"author")?,
                b"author".to_vec(),
            ),
        ];
        let snapshot = host.publish_with_configs(draft, None, Some(files))?;
        let share = Share::start(host, "127.0.0.1:0".parse()?).await?;
        Client::new(share.invitation().clone())?
            .pull(&guest, &snapshot)
            .await?;
        share.stop().await;
        let new = tempdir()?;
        let target = new.path();
        let cached = dir.join("original-default.cfg");
        fs::write(&cached, b"original")?;
        fs::create_dir_all(target.join("BepInEx/config"))?;
        // Use a link on the same test volume.
        fs::hard_link(&cached, target.join(common))?;
        write(target, "BepInEx/config/other.cfg", b"other")?;
        let all = Prepared::prepare(dir, game(), &guest, &snapshot, None, None)?.unwrap();
        all.apply(target, game())?;
        assert_eq!(fs::read(target.join(common))?, b"server");
        assert_eq!(fs::read(target.join(personal))?, b"author");
        assert_eq!(fs::read(target.join("BepInEx/config/other.cfg"))?, b"other");
        assert_eq!(fs::read(&cached)?, b"original");
        let mut selected = Install {
            paths: vec![common.into()],
            previous_profile_id: Some(1),
        };
        let mixed = Prepared::prepare(
            dir,
            game(),
            &guest,
            &snapshot,
            Some(&selected),
            Some(&local),
        )?
        .unwrap();
        let second = tempdir()?;
        mixed.apply(second.path(), game())?;
        assert_eq!(fs::read(second.path().join(common))?, b"server");
        assert_eq!(fs::read(second.path().join(personal))?, b"mine");
        assert_eq!(fs::read(second.path().join(local_only))?, b"private");
        assert_eq!(fs::read(local.root.join(common))?, b"local");
        selected.paths.clear();
        selected.previous_profile_id = None;
        assert!(
            Prepared::prepare(dir, game(), &guest, &snapshot, Some(&selected), None)?.is_none()
        );
        selected.paths.push("../bad.cfg".into());
        assert!(Prepared::prepare(dir, game(), &guest, &snapshot, Some(&selected), None).is_err());
        assert!(!dir.join("bad.cfg").exists());
        Ok(())
    }
}
