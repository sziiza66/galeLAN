//! Move managed data only after validating the destination. Keep the originals
//! until the updated preferences and all profile paths commit together.
use std::{
    fs,
    path::{Path, PathBuf},
};

use eyre::{Context, Result, ensure};
use tracing::warn;
use walkdir::WalkDir;

use super::DirPref;
use crate::{
    db,
    profile::{ModManager, ProfileModKind},
};

impl DirPref {
    pub(super) fn validate_change(&self, to: &Path) -> Result<()> {
        ensure!(
            to.is_absolute() && to.is_dir(),
            "choose an existing data folder"
        );
        let from = self.get().canonicalize()?;
        let dest = to.canonicalize()?;
        ensure!(
            !dest.starts_with(&from) && !from.starts_with(&dest),
            "the new data folder must be separate from the current folder"
        );
        ensure!(
            to.read_dir()?.next().is_none(),
            "new directory is not empty. Choose an empty folder for Gale LAN. To read a stock Gale profile use Local network > My repository > New profile"
        );
        Ok(())
    }

    /// Build a complete copy on the target volume. A failed stage, rename or
    /// SQLite transaction must leave the live source usable, including LAN.
    pub(crate) fn move_then_commit(
        &self,
        to: &Path,
        commit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.validate_change(to)?;
        let stage = tempfile::Builder::new()
            .prefix(".gale-move-")
            .tempdir_in(to)?;
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        let mut names = Vec::new();
        for entry in self.get().read_dir()? {
            let entry = entry?;
            let name = entry.file_name();
            if self.keep_files.iter().any(|keep| name == *keep)
                || name
                    .to_string_lossy()
                    .starts_with(&format!("{}.", db::FILE_NAME))
            {
                continue;
            }
            let src = entry.path();
            let dest = stage.path().join(&name);
            for item in WalkDir::new(&src)
                .follow_links(false)
                .follow_root_links(false)
            {
                let item = item?;
                let path = item.path();
                let meta = fs::symlink_metadata(path)?;
                ensure!(
                    !meta.is_symlink() && (meta.is_file() || meta.is_dir()),
                    "cannot relocate a link or special file: {}",
                    path.display()
                );
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "cannot relocate a reparse point: {}",
                        path.display()
                    );
                }
                let destination = if path == src {
                    dest.clone()
                } else {
                    dest.join(path.strip_prefix(&src)?)
                };
                if meta.is_dir() {
                    fs::create_dir(&destination)?;
                    dirs.push(path.to_owned());
                } else {
                    // Preserve Gale's mod links on the same volume. Always
                    // copy LAN data so an undeletable SQLite file cannot
                    // alias an active database under another journal path.
                    if name == "lan" || fs::hard_link(path, &destination).is_err() {
                        let copied = fs::copy(path, &destination)
                            .wrap_err_with(|| format!("copying {}", path.display()))?;
                        ensure!(
                            copied == meta.len(),
                            "incomplete copy of {}",
                            path.display()
                        );
                    }
                    files.push((path.to_owned(), meta.len(), meta.modified().ok()));
                }
            }
            names.push(name);
        }
        let mut published = Vec::new();
        let result = (|| -> Result<()> {
            for name in &names {
                let target = to.join(name);
                ensure!(
                    !target.try_exists()?,
                    "new data folder changed during transfer"
                );
                fs::rename(stage.path().join(name), &target)?;
                published.push(name);
            }
            commit()
        })();
        if let Err(error) = result {
            for name in published.into_iter().rev() {
                if let Err(err) = fs::rename(to.join(name), stage.path().join(name)) {
                    warn!(
                        ?err,
                        ?name,
                        "could not roll back a staged copy; original preserved"
                    );
                }
            }
            return Err(error);
        }
        // Never recursively delete the source folder. The app database lives
        // there on first migration. Keep files changed during a long copy.
        for (path, len, modified) in files {
            if fs::symlink_metadata(&path)
                .is_ok_and(|m| m.is_file() && m.len() == len && m.modified().ok() == modified)
                && let Err(err) = fs::remove_file(&path)
            {
                warn!(?err, ?path, "leaving original file after data move");
            }
        }
        for dir in dirs.into_iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }
}

fn visit_paths(manager: &mut ModManager, mut visit: impl FnMut(&mut PathBuf)) {
    for game in manager.games.values_mut() {
        visit(&mut game.path);
        for profile in &mut game.profiles {
            visit(&mut profile.path);
            for path in profile.linked_config.values_mut() {
                visit(path);
            }
            for item in &mut profile.mods {
                if let ProfileModKind::Local(local) = &mut item.kind
                    && let Some(icon) = &mut local.icon
                {
                    visit(icon);
                }
            }
        }
    }
}

pub(super) fn rebase(
    manager: &mut ModManager,
    from: &Path,
    to: &Path,
    save: impl FnOnce(&ModManager) -> Result<()>,
) -> Result<()> {
    let mut previous = Vec::new();
    visit_paths(manager, |path| {
        previous.push(path.clone());
        // External/custom profile paths are independent of the managed root.
        if let Ok(relative) = path.strip_prefix(from) {
            *path = to.join(relative);
        }
    });
    let result = save(manager);
    if result.is_err() {
        let mut original = previous.into_iter();
        visit_paths(manager, |path| {
            *path = original.next().expect("same set of profiles")
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game,
        prefs::Prefs,
        profile::{LocalMod, ManagedGame, ProfileMod},
    };
    use tempfile::tempdir;
    use uuid::Uuid;

    #[test]
    fn rejects_nonempty_and_nested_destinations_without_touching_profiles() -> Result<()> {
        let source = tempdir()?;
        let target = tempdir()?;
        let data = DirPref::from(source.path().to_owned());
        let nested = data.join("folder");
        fs::create_dir(&nested)?;
        fs::write(target.path().join("original"), "keep")?;
        fs::write(data.join("profile"), "untouched")?;
        for destination in [data.get(), &nested, target.path()] {
            assert!(
                data.move_then_commit(destination, || panic!("invalid destination reached commit"))
                    .is_err()
            );
        }
        assert_eq!(fs::read(data.join("profile"))?, b"untouched");
        assert_eq!(fs::read(target.path().join("original"))?, b"keep");
        Ok(())
    }

    #[test]
    fn moves_data_and_profile_paths_together_or_rolls_back_both() -> Result<()> {
        let home = tempdir()?;
        let external = tempdir()?;
        let target = tempdir()?;
        let from = home.path();
        let to = target.path();
        let mut prefs = Prefs::default();
        prefs.data_dir.value = from.to_owned();
        let path = from.join(db::FILE_NAME);
        let db = db::Db::for_test(&path)?;
        let sql = rusqlite::Connection::open(&path)?;
        let game = game::from_slug("lethal-company").unwrap();
        let mut managed = ManagedGame {
            id: 1,
            game,
            path: from.join("lethal-company"),
            profiles: vec![],
            favorite: false,
            active_profile_id: 0,
        };
        let local = managed.create_profile("test 1".into(), None, &db)?;
        let original = local.path.clone();
        let uuid = Uuid::new_v4();
        let icon = original.join("icon.png");
        fs::write(&icon, b"icon")?;
        local.mods.push(ProfileMod {
            kind: ProfileModKind::Local(Box::new(LocalMod {
                name: "Skin".into(),
                icon: Some(icon),
                uuid,
                ..Default::default()
            })),
            enabled: true,
            install_time: chrono::Utc::now(),
        });
        local
            .linked_config
            .insert(uuid, original.join("config.cfg"));
        db.save_profile(local)?;
        managed.create_profile("external".into(), Some(external.path().to_owned()), &db)?;
        let mut manager = ModManager {
            games: [(game, managed)].into_iter().collect(),
            active_game: game,
            hidden_mods: Default::default(),
        };
        db.save_all(&manager)?;
        db.save_prefs(&prefs)?;
        let mut changed = prefs.clone();
        changed.data_dir.value = to.to_owned();
        let attempt = |manager: &mut ModManager| {
            prefs.data_dir.move_then_commit(to, || {
                rebase(manager, from, to, |m| db.save_data_move(m, &changed))
            })
        };
        let check = |manager: &ModManager, root: &Path| -> Result<()> {
            let game = manager.active_game();
            assert_eq!(game.path, root.join("lethal-company"));
            let profile = &game.profiles[game.find_profile_index("test 1").unwrap()];
            let custom = &game.profiles[game.find_profile_index("external").unwrap()];
            assert_eq!(custom.path, external.path());
            assert_eq!(profile.path, root.join("lethal-company/profiles/test 1"));
            assert_eq!(
                profile.linked_config[&uuid],
                profile.path.join("config.cfg")
            );
            let local = profile.mods[0].kind.as_local().unwrap();
            assert_eq!(local.icon, Some(profile.path.join("icon.png")));
            assert_eq!(fs::read(local.icon.as_ref().unwrap())?, b"icon");
            let expected: String = sql.query_row(
                "SELECT json_extract(data, '$.dataDir') FROM prefs",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(Path::new(&expected), root);
            let saved: String =
                sql.query_row("SELECT path FROM profiles WHERE name='test 1'", [], |row| {
                    row.get(0)
                })?;
            assert_eq!(Path::new(&saved), profile.path);
            Ok(())
        };

        // Force failure between the two writes in the SQLite transaction.
        sql.execute_batch("CREATE TRIGGER stop_move BEFORE INSERT ON profiles BEGIN SELECT RAISE(ABORT, 'full'); END;")?;
        let err = attempt(&mut manager).unwrap_err();
        assert!(format!("{err:?}").contains("full"));
        assert!(to.read_dir()?.next().is_none());
        check(&manager, from)?;
        sql.execute_batch("DROP TRIGGER stop_move")?;
        attempt(&mut manager)?;
        check(&manager, to)?;
        assert!(!original.exists());
        assert!(path.exists());
        assert!(!to.join(db::FILE_NAME).exists());
        assert!(!to.join("data.sqlite3.bak").exists());
        Ok(())
    }
}
