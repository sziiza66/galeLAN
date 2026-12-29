use std::{
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use eyre::{Context, Result, bail, ensure, eyre};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use tempfile::NamedTempFile;
use uuid::Uuid;

use crate::{
    Catalog, ContentId, MAX_DOCUMENT, PROTOCOL, Package, ProfileSummary, archive, check_game,
};

const APP_ID: i64 = 0x474C414E; // GLAN
const SCHEMA: i64 = 1;

#[derive(Clone, Debug)]
pub struct Repository {
    root: PathBuf,
    id: Uuid,
}

fn connect(root: &Path, create: bool) -> Result<Connection> {
    let mut flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        flags |= rusqlite::OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(root.join("repository.sqlite3"), flags)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(conn)
}

impl Repository {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(root.as_ref())?;
        let root = root.as_ref().canonicalize()?;
        let mut conn = connect(&root, true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        let schema: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        match (app, schema) {
            (0, 0) => {
                let count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                    [],
                    |row| row.get(0),
                )?;
                ensure!(
                    count == 0,
                    "refusing to initialize a nonempty foreign database"
                );
                tx.execute_batch(include_str!("../migrations/001.sql"))?;
                tx.execute("INSERT INTO repository VALUES(1, ?)", [Uuid::new_v4()])?;
                tx.pragma_update(None, "application_id", APP_ID)?;
                tx.pragma_update(None, "user_version", SCHEMA)?;
            }
            (APP_ID, SCHEMA) => {}
            _ => {
                bail!("unsupported LAN repository database (app {app}, schema {schema})");
            }
        }
        let id = tx.query_row("SELECT uuid FROM repository WHERE singleton=1", [], |row| {
            row.get(0)
        })?;
        tx.commit()?;
        let this = Self { root, id };
        fs::create_dir_all(this.objects())?;
        Ok(this)
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) fn connection(&self) -> Result<Connection> {
        let conn = connect(&self.root, false)?;
        let id: Uuid =
            conn.query_row("SELECT uuid FROM repository WHERE singleton=1", [], |r| {
                r.get(0)
            })?;
        ensure!(id == self.id, "repository has changed on disk");
        Ok(conn)
    }

    pub(crate) fn objects(&self) -> PathBuf {
        self.root.join("objects")
    }

    fn object(&self, id: &ContentId) -> PathBuf {
        self.objects().join(format!("{}.zip", id.as_str()))
    }

    pub(crate) fn temporary(&self) -> Result<NamedTempFile> {
        Ok(NamedTempFile::new_in(self.objects())?)
    }

    /// The local (game, package name) pair is Gale's install slot. A rebuild
    /// with the same SemVer is a different immutable version if its bytes differ.
    pub fn publish_zip(&self, game: &str, path: impl AsRef<Path>) -> Result<Package> {
        check_game(game)?;
        let (tmp, meta, sha, size) = archive::stage(&self.objects(), path.as_ref())?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO packages(uuid,game,name) VALUES(?1,?2,?3)
                    ON CONFLICT(game,name) DO NOTHING",
            params![Uuid::new_v4(), game, meta.name],
        )?;
        let (id, canonical): (Uuid, String) = tx.query_row(
            "SELECT uuid,name FROM packages WHERE game=?1 AND name=?2",
            params![game, meta.name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(
            canonical == meta.name,
            "package name differs only in case from {canonical}"
        );
        tx.execute(
            "INSERT INTO versions(uuid,package_uuid,version,sha256,size) VALUES(?1,?2,?3,?4,?5)
                    ON CONFLICT(package_uuid,sha256) DO NOTHING",
            params![
                Uuid::new_v4(),
                id,
                meta.version_number.to_string(),
                sha.as_str(),
                size
            ],
        )?;
        let version_uuid = tx.query_row(
            "SELECT uuid FROM versions WHERE package_uuid=?1 AND sha256=?2",
            params![id, sha.as_str()],
            |r| r.get(0),
        )?;
        let result = Package {
            repository_uuid: self.id,
            package_uuid: id,
            version_uuid,
            game: game.into(),
            name: canonical,
            version: meta.version_number,
            sha256: sha,
            file_size: size,
        };
        // Make the bytes durable before making the database record visible.
        if !self.has_archive(&result)? {
            archive::persist(tmp, &self.object(&result.sha256))?;
        }
        tx.commit()?;
        Ok(result)
    }

    pub fn package(&self, id: Uuid) -> Result<Package> {
        self.read_package(&self.connection()?, id)
    }

    pub(crate) fn read_package(&self, conn: &Connection, id: Uuid) -> Result<Package> {
        let row = conn
            .query_row(
                "SELECT p.uuid, p.game, p.name, v.version, v.sha256, v.size
             FROM versions v JOIN packages p ON p.uuid=v.package_uuid WHERE v.uuid=?1",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| eyre!("unknown published version {id}"))?;
        let p = Package {
            repository_uuid: self.id,
            version_uuid: id,
            package_uuid: row.0,
            game: row.1,
            name: row.2,
            version: row.3.parse()?,
            sha256: row.4.try_into()?,
            file_size: row.5,
        };
        p.validate(self.id)?;
        Ok(p)
    }

    pub fn catalog(&self) -> Result<Catalog> {
        let mut conn = self.connection()?;
        let tx = conn.transaction()?;
        let mut packages = Vec::new();
        let mut versions = tx.prepare(
            "SELECT v.uuid FROM versions v JOIN packages p ON v.package_uuid=p.uuid
             ORDER BY p.game,p.name,v.rowid",
        )?;
        for version in versions.query_map([], |r| r.get::<_, Uuid>(0))? {
            packages.push(self.read_package(&tx, version?)?);
        }
        let mut stmt = tx.prepare(
            "SELECT uuid,head,game,name,mod_count FROM profiles ORDER BY game,name,uuid",
        )?;
        let profiles = stmt
            .query_map([], |r| {
                Ok(ProfileSummary {
                    profile_uuid: r.get(0)?,
                    revision: r.get(1)?,
                    game: r.get(2)?,
                    name: r.get(3)?,
                    mod_count: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let catalog = Catalog {
            schema_version: PROTOCOL,
            repository_uuid: self.id,
            packages,
            profiles,
        };
        catalog.validate(self.id)?;
        ensure!(
            serde_json::to_vec(&catalog)?.len() <= MAX_DOCUMENT,
            "catalog exceeds v1 message size"
        );
        Ok(catalog)
    }

    /// Small, read-only dependency hint for the draft editor. Never use
    /// this fast path for installation, which verifies the complete ZIP.
    pub fn dependency_hints(&self, p: &Package) -> Result<Vec<String>> {
        let file = File::open(self.object(&p.sha256))?;
        let mut zip = zip::ZipArchive::new(file)?;
        let manifest = zip.by_name("manifest.json")?;
        ensure!(
            manifest.size() <= archive::MAX_MANIFEST,
            "manifest.json too large"
        );
        let mut text = String::new();
        manifest
            .take(archive::MAX_MANIFEST + 1)
            .read_to_string(&mut text)?;
        ensure!(
            (text.len() as u64) <= archive::MAX_MANIFEST,
            "manifest.json too large"
        );
        let meta: archive::Metadata = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
        ensure!(
            p.name == meta.name && p.version == meta.version_number,
            "unexpected local release"
        );
        Ok(meta.dependencies)
    }

    pub fn has_archive(&self, p: &Package) -> Result<bool> {
        archive::cached(&self.object(&p.sha256), p)
    }

    /// Only explicitly published version UUIDs can reach the network. A client
    /// cannot request an arbitrary path or a digest from the subscriber cache.
    pub(crate) fn published_file(&self, id: Uuid) -> Result<(Package, File)> {
        let p = self.package(id)?;
        let mut file = File::open(self.object(&p.sha256))?;
        archive::verify(&mut file, &p)?;
        Ok((p, file))
    }

    pub(crate) fn accept_download(&self, mut temp: NamedTempFile, p: &Package) -> Result<()> {
        archive::check_contents(temp.as_file_mut(), p)?;
        archive::persist(temp, &self.object(&p.sha256))
    }

    /// Verify the actual bytes that will be passed to Gale's in-memory ZIP installer.
    pub fn verified_bytes(&self, p: &Package) -> Result<Vec<u8>> {
        p.validate(p.repository_uuid)?;
        let file = File::open(self.object(&p.sha256))?;
        let mut bytes = Vec::new();
        file.take(p.file_size + 1).read_to_end(&mut bytes)?;
        archive::check_contents(&mut Cursor::new(&bytes), p)?;
        Ok(bytes)
    }

    /// Check the local archive before returning its CLI path.
    pub fn verified_path(&self, p: &Package) -> Result<PathBuf> {
        let path = self.object(&p.sha256);
        let mut file = File::open(&path).wrap_err_with(|| format!("missing package {}", p.name))?;
        archive::check_contents(&mut file, p)?;
        Ok(path)
    }
}
