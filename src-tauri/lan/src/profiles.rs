use std::collections::{HashMap, HashSet};

use eyre::{Result, ensure, eyre};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

use crate::{
    ConfigFile, Draft, Entry, MAX_DOCUMENT, MAX_MODS, Manifest, PROTOCOL, Plan, Repository,
    Selection, Update,
};

fn encode(manifest: &Manifest) -> Result<String> {
    let json = serde_json::to_string(manifest)?;
    ensure!(json.len() <= MAX_DOCUMENT, "profile exceeds message size");
    Ok(json)
}

fn cached(conn: &Connection, repo: Uuid, profile: Uuid) -> Result<Option<Manifest>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT manifest FROM subscriptions WHERE repository_uuid=?1 AND profile_uuid=?2",
            params![repo, profile],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|s| {
        let m: Manifest = serde_json::from_str(&s)?;
        m.validate(repo, profile)?;
        Ok(m)
    })
    .transpose()
}

fn check_progress(previous: &Manifest, next: &Manifest) -> Result<()> {
    ensure!(
        previous.game == next.game,
        "game changed for existing profile"
    );
    ensure!(
        previous.revision <= next.revision,
        "refusing to downgrade the subscription"
    );
    if previous.revision == next.revision {
        ensure!(previous == next, "conflicting data for immutable revision");
    }
    Ok(())
}

impl Repository {
    pub fn publish_profile(&self, draft: Draft, update: Option<Update>) -> Result<Manifest> {
        self.publish_with_configs(draft, update, None)
    }

    /// None retains a revision's existing selection, Some([]) explicitly clears it.
    pub fn publish_with_configs(
        &self,
        draft: Draft,
        update: Option<Update>,
        files: Option<Vec<(ConfigFile, Vec<u8>)>>,
    ) -> Result<Manifest> {
        ensure!(draft.mods.len() <= MAX_MODS, "too many mods");
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (profile_uuid, revision, previous) = match update {
            Some(u) => {
                let old = self.read_revision(&tx, u.profile_uuid, None)?;
                ensure!(
                    old.revision == u.expected_revision,
                    "stale revision: expected {}, current {}",
                    u.expected_revision,
                    old.revision
                );
                ensure!(old.game == draft.game, "cannot change a profile's game");
                (u.profile_uuid, old.revision + 1, Some(old))
            }
            None => (Uuid::new_v4(), 1, None),
        };

        let mut mods = Vec::with_capacity(draft.mods.len());
        for selection in draft.mods {
            mods.push(match selection {
                Selection::Thunderstore(item) => Entry::Thunderstore(item),
                Selection::Lan {
                    version_uuid,
                    enabled,
                } => {
                    let package = self.read_package(&tx, version_uuid)?;
                    ensure!(
                        self.has_archive(&package)?,
                        "missing or corrupted ZIP for {}",
                        package.name
                    );
                    Entry::Lan { package, enabled }
                }
            });
        }
        let mut configs: Vec<ConfigFile> = match &files {
            Some(files) => files.iter().map(|(file, _)| file.clone()).collect(),
            None => previous
                .as_ref()
                .map(|old| old.configs.clone())
                .unwrap_or_default(),
        };
        configs.sort_by(|a, b| a.path.cmp(&b.path));
        let manifest = Manifest {
            schema_version: if configs.is_empty() {
                PROTOCOL
            } else {
                crate::configs::CONFIG_SCHEMA
            },
            configs,
            repository_uuid: self.id(),
            profile_uuid,
            revision,
            game: draft.game,
            name: draft.name,
            mods,
        };
        manifest.validate(self.id(), profile_uuid)?;
        let json = encode(&manifest)?;
        if let Some(files) = files {
            for (file, bytes) in files {
                self.cache_config(&file, &bytes)?;
            }
        } else {
            ensure!(
                self.missing_configs(&manifest.configs)?.is_empty(),
                "missing config, reselect files to repair the snapshot"
            );
        }
        if let Some(old) = previous
            && old.configs == manifest.configs
            && old.mods == manifest.mods
            && old.name == manifest.name
        {
            return Ok(old);
        }
        tx.execute("INSERT INTO profiles(uuid,game,name,head,mod_count) VALUES(?1,?2,?3,?4,?5)
                    ON CONFLICT(uuid) DO UPDATE SET name=excluded.name,head=excluded.head,mod_count=excluded.mod_count",
            params![profile_uuid,manifest.game,manifest.name,revision,manifest.mods.len()])?;
        tx.execute(
            "INSERT INTO revisions(profile_uuid,revision,manifest) VALUES(?1,?2,?3)",
            params![profile_uuid, revision, json],
        )?;
        tx.commit()?;
        Ok(manifest)
    }

    fn read_revision(
        &self,
        conn: &Connection,
        profile: Uuid,
        revision: Option<u64>,
    ) -> Result<Manifest> {
        let raw: String = conn
            .query_row(
                "SELECT r.manifest FROM revisions r JOIN profiles p ON p.uuid=r.profile_uuid
             WHERE p.uuid=?1 AND r.revision=COALESCE(?2,p.head)",
                params![profile, revision],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| eyre!("unknown profile or revision"))?;
        let manifest: Manifest = serde_json::from_str(&raw)?;
        manifest.validate(self.id(), profile)?;
        Ok(manifest)
    }

    pub fn profile(&self, profile: Uuid, revision: Option<u64>) -> Result<Manifest> {
        self.read_revision(&self.connection()?, profile, revision)
    }

    /// Remove exactly the publication shown in the confirmation dialog.
    /// ZIP releases have their own lifetime. Config blobs are content-addressed
    /// and may still belong to another revision or a private subscription.
    pub fn delete_profile(
        &self,
        repository: Uuid,
        profile: Uuid,
        expected_revision: u64,
    ) -> Result<()> {
        ensure!(repository == self.id(), "not the owner of this publication");
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<u64> = tx
            .query_row("SELECT head FROM profiles WHERE uuid=?1", [profile], |r| {
                r.get(0)
            })
            .optional()?;
        ensure!(
            current == Some(expected_revision),
            "publication changed or was removed"
        );
        tx.execute("DELETE FROM revisions WHERE profile_uuid=?1", [profile])?;
        ensure!(
            tx.execute(
                "DELETE FROM profiles WHERE uuid=?1 AND head=?2",
                params![profile, expected_revision]
            )? == 1,
            "publication changed or was removed"
        );
        tx.commit()?;
        Ok(())
    }

    /// Unsubscribe locally, including offline. Never delete installed profiles
    /// or drop an unseen, more recent snapshot stored by another operation.
    pub fn unsubscribe(
        &self,
        repository: Uuid,
        profile: Uuid,
        expected_revision: u64,
    ) -> Result<()> {
        ensure!(
            repository != self.id(),
            "own publications are not subscriptions"
        );
        let removed = self.connection()?.execute(
            "DELETE FROM subscriptions WHERE repository_uuid=?1 AND profile_uuid=?2 AND revision=?3",
            params![repository, profile, expected_revision],
        )?;
        ensure!(removed == 1, "subscription changed or was removed");
        Ok(())
    }

    pub fn subscription(&self, repo: Uuid, profile: Uuid) -> Result<Option<Manifest>> {
        cached(&self.connection()?, repo, profile)
    }

    pub fn subscriptions(&self) -> Result<Vec<Manifest>> {
        let conn = self.connection()?;
        let mut stmt = conn
            .prepare("SELECT manifest FROM subscriptions ORDER BY repository_uuid,profile_uuid")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| {
            let manifest: Manifest = serde_json::from_str(&r?)?;
            manifest.validate(manifest.repository_uuid, manifest.profile_uuid)?;
            Ok(manifest)
        })
        .collect()
    }

    /// Compare to the last fully downloaded revision. Installed Gale files
    /// are intentionally a separate concern and are never mutated by a pull.
    pub fn plan(&self, manifest: Manifest) -> Result<Plan> {
        manifest.validate(manifest.repository_uuid, manifest.profile_uuid)?;
        ensure!(
            manifest.repository_uuid != self.id(),
            "cannot subscribe to this repository itself"
        );
        let old = self.subscription(manifest.repository_uuid, manifest.profile_uuid)?;
        if let Some(previous) = &old {
            check_progress(previous, &manifest)?;
        }
        let old_entries = old.as_ref().map(|m| m.mods.as_slice()).unwrap_or_default();
        let before: HashMap<_, _> = old_entries.iter().map(|m| (m.package_uuid(), m)).collect();
        let mut after = HashSet::new();
        let mut added = Vec::new();
        let mut updated = Vec::new();
        let mut toggled = Vec::new();
        let mut downloads = Vec::new();
        let mut download_bytes = 0;
        for entry in &manifest.mods {
            let id = entry.package_uuid();
            after.insert(id);
            if let Some(prev) = before.get(&id) {
                if prev.version_uuid() != entry.version_uuid() {
                    updated.push(id);
                }
                if prev.enabled() != entry.enabled() {
                    toggled.push(id);
                }
                match (prev, entry) {
                    (Entry::Lan { package: a, .. }, Entry::Lan { package: b, .. }) => {
                        ensure!(
                            a.name == b.name && (a.version_uuid != b.version_uuid || a == b),
                            "inconsistent package identity"
                        );
                    }
                    (Entry::Thunderstore(a), Entry::Thunderstore(b)) => {
                        ensure!(
                            a.version_uuid != b.version_uuid || a.full_name == b.full_name,
                            "inconsistent public mod identity"
                        );
                    }
                    _ => {
                        eyre::bail!("package source changed");
                    }
                }
            } else {
                added.push(id);
            }
            if let Entry::Lan { package, .. } = entry
                && !self.has_archive(package)?
            {
                download_bytes += package.file_size;
                downloads.push(package.clone());
            }
        }
        let removed = old_entries
            .iter()
            .map(Entry::package_uuid)
            .filter(|id| !after.contains(id))
            .collect();
        // Compare only common IDs. An insertion by itself is not a reorder.
        let order_changed = old_entries
            .iter()
            .map(Entry::package_uuid)
            .filter(|id| after.contains(id))
            .ne(manifest
                .mods
                .iter()
                .map(Entry::package_uuid)
                .filter(|id| before.contains_key(id)));
        let config_downloads = self.missing_configs(&manifest.configs)?;
        download_bytes += config_downloads.iter().map(|f| f.file_size).sum::<u64>();
        Ok(Plan {
            config_downloads,
            name_changed: old.as_ref().is_some_and(|p| p.name != manifest.name),
            order_changed,
            previous_revision: old.as_ref().map(|m| m.revision),
            manifest,
            added,
            updated,
            removed,
            toggled,
            downloads,
            download_bytes,
        })
    }

    pub(crate) fn commit_subscription(&self, manifest: &Manifest) -> Result<()> {
        manifest.validate(manifest.repository_uuid, manifest.profile_uuid)?;
        ensure!(
            self.missing_configs(&manifest.configs)?.is_empty(),
            "incomplete config download"
        );
        for package in manifest.lan_packages() {
            self.verified_path(package)?;
        }
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(old) = cached(&tx, manifest.repository_uuid, manifest.profile_uuid)? {
            check_progress(&old, manifest)?;
        }
        tx.execute(
            "INSERT INTO subscriptions(repository_uuid,profile_uuid,revision,manifest)
                   VALUES(?1,?2,?3,?4) ON CONFLICT(repository_uuid,profile_uuid)
                   DO UPDATE SET revision=excluded.revision,manifest=excluded.manifest",
            params![
                manifest.repository_uuid,
                manifest.profile_uuid,
                manifest.revision,
                encode(manifest)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}
