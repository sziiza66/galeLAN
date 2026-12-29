//! One set of storage roots for the desktop commands and the background node.
//! A data-folder change must have exclusive access to both.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use eyre::{Context, Result, ensure, eyre};
use gale_lan::peer::group::Node;
use rusqlite::{Connection, OpenFlags};
use tokio::sync::{OnceCell, RwLock};

use crate::util::path::default_app_data_dir;

pub(crate) struct Workspace {
    pub(super) repository: PathBuf,
    pub(super) membership: PathBuf,
    pub(super) node: OnceCell<Arc<Node>>,
}

impl Default for Workspace {
    fn default() -> Self {
        let home = default_app_data_dir();
        Self::at(&home, &home)
    }
}

fn present(path: &Path) -> bool {
    // A previous build would create an empty SQLite file when its old
    // connection path disappeared. It must not shadow a real database.
    match path.metadata() {
        Ok(meta) => meta.len() != 0,
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}

fn has_data(db: &Path, groups: bool) -> Option<bool> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let sql = if groups {
        "SELECT EXISTS(SELECT 1 FROM groups)"
    } else {
        "SELECT EXISTS(SELECT 1 FROM packages)
             OR EXISTS(SELECT 1 FROM profiles)
             OR EXISTS(SELECT 1 FROM subscriptions)"
    };
    conn.query_row(sql, [], |r| r.get(0)).ok()
}

fn select_root(preferred: &Path, legacy: &Path, groups: bool) -> PathBuf {
    if preferred == legacy {
        return preferred.to_owned();
    }
    let file = if groups {
        "groups.sqlite3"
    } else {
        "repository.sqlite3"
    };
    let relocated = preferred.join(file);
    let original = legacy.join(file);
    // A user could have configured an external data directory before ever
    // visiting LAN. In those builds only AppData had the actual LAN databases.
    // Prefer populated data over a new empty catalog. Never merge identities.
    if present(&original)
        && (!present(&relocated)
            || (has_data(&relocated, groups) == Some(false)
                && has_data(&original, groups) == Some(true)))
    {
        return legacy.to_owned();
    }
    preferred.to_owned()
}

impl Workspace {
    pub(crate) fn at(data_dir: &Path, home: &Path) -> Self {
        let preferred = data_dir.join("lan");
        let legacy = home.join("lan");
        Self {
            membership: select_root(&preferred, &legacy, true),
            repository: select_root(&preferred, &legacy, false),
            node: OnceCell::new(),
        }
    }

    pub(crate) fn should_resume(&self) -> bool {
        present(&self.membership.join("groups.sqlite3"))
    }

    pub(crate) async fn stop(&mut self) -> Result<()> {
        if let Some(node) = self.node.take() {
            match Arc::try_unwrap(node) {
                Ok(node) => node
                    .shutdown()
                    .await
                    .context("could not stop background LAN access")?,
                Err(node) => {
                    self.node
                        .set(node)
                        .map_err(|_| eyre!("cannot reclaim LAN session"))?;
                    return Err(eyre!(
                        "LAN is busy, try the move again when the operation finishes"
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(crate) type Storage = Arc<RwLock<Workspace>>;

pub(crate) async fn move_exclusively(
    storage: Storage,
    old: &Path,
    new: &Path,
    home: &Path,
    relocate: impl FnOnce() -> Result<()> + Send + 'static,
) -> Result<()> {
    let mut ws = storage
        .try_write_owned()
        .map_err(|_| eyre!("LAN is busy, finish the transfer before moving data"))?;
    ensure!(old != new, "source and destination are identical");
    ws.stop().await?;
    let new = new.to_owned();
    let home = home.to_owned();
    tokio::task::spawn_blocking(move || {
        let result = relocate();
        if result.is_ok() {
            *ws = Workspace::at(&new, &home);
        }
        result
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::DirPref;
    use gale_lan::{
        Repository,
        peer::group::{Binding, Vault},
    };
    use std::{collections::HashMap, fs, sync::Mutex, time::Duration};
    use tempfile::tempdir;
    use uuid::Uuid;

    #[derive(Default)]
    struct Memory(Mutex<HashMap<Uuid, Vec<u8>>>);
    impl Vault for Memory {
        fn save(&self, id: Uuid, key: &[u8]) -> Result<()> {
            self.0.lock().unwrap().insert(id, key.to_vec());
            Ok(())
        }
        fn load(&self, id: Uuid) -> Result<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .ok_or_else(|| eyre!("no test key"))
        }
    }

    fn open(ws: &Workspace, vault: &Memory) -> Result<(Node, Uuid)> {
        let repo = Repository::open(&ws.repository)?;
        let id = repo.id();
        Ok((Node::open(repo, &ws.membership, "PC", vault)?, id))
    }

    async fn listening(node: &Node) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(5), async {
            while node.snapshot().listening.is_none() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn recovers_moved_identity_and_creates_group_despite_empty_old_database() -> Result<()> {
        let home = tempdir()?;
        let data = tempdir()?;
        let home = home.path();
        let data = data.path();
        let vault = Memory::default();
        let (original, repo_id) = open(&Workspace::at(home, home), &vault)?;
        let me = original.snapshot().me;
        original.shutdown().await?;

        // Old Gale moved the databases, then a stale connection created a
        // zero-byte groups.sqlite3 and the UI started another empty catalog.
        fs::rename(home.join("lan"), data.join("lan"))?;
        let old_repo = Repository::open(home.join("lan"))?;
        assert_ne!(old_repo.id(), repo_id);
        let orphan = home.join("lan/groups.sqlite3");
        fs::write(&orphan, [])?;
        let ws = Workspace::at(data, home);
        assert!(ws.should_resume());
        let (node, id) = open(&ws, &vault)?;
        assert_eq!(id, repo_id);
        assert_eq!(node.snapshot().me, me);
        let group = node.create("TEST".into(), Binding::loopback(), true, false)?;
        listening(&node).await?;
        node.shutdown().await?;

        let (restarted, id) = open(&Workspace::at(data, home), &vault)?;
        assert_eq!(id, repo_id);
        let snapshot = restarted.snapshot();
        assert_eq!(snapshot.me, me);
        assert_eq!(snapshot.groups.len(), 1);
        let g = &snapshot.groups[0];
        assert_eq!(g.id, group);
        assert!(g.active && g.visible && !g.check_updates);
        assert_eq!(fs::metadata(orphan)?.len(), 0);
        assert_eq!(Repository::open(home.join("lan"))?.id(), old_repo.id());
        restarted.shutdown().await
    }

    #[tokio::test]
    async fn moves_live_group_with_data_and_keeps_old_location_on_failure() -> Result<()> {
        let home = tempdir()?;
        let data = tempdir()?;
        let vault = Memory::default();
        let ws = Workspace::at(home.path(), home.path());
        let (node, repo) = open(&ws, &vault)?;
        let me = node.snapshot().me;
        let group = node.create("A".into(), Binding::loopback(), true, false)?;
        listening(&node).await?;
        assert!(ws.node.set(Arc::new(node)).is_ok());
        let storage = Arc::new(RwLock::new(ws));
        let relocate = |ok: bool| {
            let from = DirPref::from(home.path().to_owned());
            let to = data.path().to_owned();
            move || {
                from.move_then_commit(&to, || {
                    ensure!(ok, "simulated database commit failure");
                    Ok(())
                })
            }
        };
        let request = storage.read().await;
        assert!(
            move_exclusively(
                storage.clone(),
                home.path(),
                data.path(),
                home.path(),
                relocate(true)
            )
            .await
            .is_err()
        );
        assert!(request.node.get().unwrap().snapshot().listening.is_some());
        drop(request);
        assert!(
            move_exclusively(
                storage.clone(),
                home.path(),
                data.path(),
                home.path(),
                relocate(false)
            )
            .await
            .is_err()
        );
        assert!(data.path().read_dir()?.next().is_none());
        {
            let ws = storage.read().await;
            assert_eq!(ws.membership, home.path().join("lan"));
            let (node, id) = open(&ws, &vault)?;
            assert_eq!(id, repo);
            assert_eq!(node.snapshot().me, me);
            listening(&node).await?;
            assert!(ws.node.set(Arc::new(node)).is_ok());
        }
        move_exclusively(
            storage.clone(),
            home.path(),
            data.path(),
            home.path(),
            relocate(true),
        )
        .await?;
        let ws = storage.read().await;
        assert_eq!(ws.membership, data.path().join("lan"));
        assert!(!home.path().join("lan/groups.sqlite3").exists());
        let (restarted, id) = open(&ws, &vault)?;
        assert_eq!(id, repo);
        assert_eq!(restarted.snapshot().me, me);
        assert_eq!(restarted.snapshot().groups[0].id, group);
        listening(&restarted).await?;
        restarted.shutdown().await
    }

    #[tokio::test]
    async fn preserves_legacy_lan_data_when_external_directory_has_no_groups() -> Result<()> {
        let home = tempdir()?;
        let data = tempdir()?;
        let vault = Memory::default();
        let fresh = Workspace::at(data.path(), home.path());
        assert_eq!(fresh.membership, data.path().join("lan"));
        assert_eq!(fresh.repository, fresh.membership);
        assert!(!fresh.should_resume());
        let (legacy, repo) = open(&Workspace::at(home.path(), home.path()), &vault)?;
        let group = legacy.create("Friends".into(), Binding::loopback(), false, false)?;
        legacy.shutdown().await?;
        let (node, id) = open(&Workspace::at(data.path(), home.path()), &vault)?;
        assert_eq!(id, repo);
        assert_eq!(node.snapshot().groups[0].id, group);
        node.shutdown().await?;
        let (empty, _) = open(&fresh, &vault)?;
        empty.shutdown().await?;
        let resolved = Workspace::at(data.path(), home.path());
        assert_eq!(resolved.membership, home.path().join("lan"));
        assert_eq!(resolved.repository, data.path().join("lan"));
        Ok(())
    }
}
