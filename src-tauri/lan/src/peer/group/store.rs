use std::{
    net::SocketAddrV4,
    path::{Path, PathBuf},
    time::Duration,
};

use eyre::{Result, ensure, eyre};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    Binding,
    identity::{Card, Device, Removal, Signed, Vault},
};

/// Device membership is independent of the catalog. Moving a catalog to another
/// device must not implicitly clone its authority to add members.
#[derive(Clone)]
pub(super) struct Store(PathBuf);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Group {
    pub owner: Card,
    pub signed: Signed,
    pub visible: bool,
    pub check_updates: bool,
    pub binding: Binding,
}

impl Group {
    pub fn id(&self) -> Uuid {
        self.signed.roster.group
    }
    pub fn version(&self) -> u64 {
        self.signed.roster.revision
    }
    pub fn member(&self, id: Uuid) -> Option<&Card> {
        self.signed.member(id)
    }
}

impl Store {
    pub fn new(root: &Path, default_name: &str, vault: &dyn Vault) -> Result<(Self, Device)> {
        std::fs::create_dir_all(root)?;
        let store = Self(root.join("groups.sqlite3"));
        let mut conn = store.open(true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        let schema: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if (app, schema) == (0, 0) {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |r| r.get(0),
            )?;
            ensure!(count == 0, "refusing to initialize a foreign database");
            tx.execute_batch(include_str!("../../../migrations/groups.sql"))?;
            tx.pragma_update(None, "application_id", 0x47475250)?;
            tx.pragma_update(None, "user_version", 1)?;
        } else {
            ensure!(
                (app, schema) == (0x47475250, 1),
                "unexpected group database"
            );
        }
        let card: Option<String> = tx
            .query_row("SELECT card FROM device WHERE row_id=1", [], |r| r.get(0))
            .optional()?;
        let device = match card {
            Some(data) => Device::open(serde_json::from_str(&data)?, vault)?,
            None => {
                let device = Device::new(default_name, vault)?;
                tx.execute(
                    "INSERT INTO device(row_id,card) VALUES(1,?)",
                    [serde_json::to_string(&device.card)?],
                )?;
                device
            }
        };
        tx.commit()?;
        Ok((store, device))
    }
    fn connect(&self) -> Result<Connection> {
        self.open(false)
    }

    fn open(&self, create: bool) -> Result<Connection> {
        // Only initialization may create a database. A stale background handle
        // must never silently turn a moved database into an empty file.
        let mut flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
        if create {
            flags |= rusqlite::OpenFlags::SQLITE_OPEN_CREATE;
        }
        let c = Connection::open_with_flags(&self.0, flags)?;
        c.busy_timeout(Duration::from_secs(5))?;
        c.pragma_update(None, "foreign_keys", true)?;
        Ok(c)
    }
    pub fn read(&self, me: &Card) -> Result<(Vec<Group>, Option<Uuid>)> {
        let conn = self.connect()?;
        let mut q = conn.prepare("SELECT id,data,active FROM groups ORDER BY active DESC,rowid")?;
        let mut groups = Vec::new();
        let mut active = None;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let g: Group = serde_json::from_str(&row.get::<_, String>(1)?)?;
            g.signed.verify(&g.owner)?;
            ensure!(
                g.id() == row.get::<_, Uuid>(0)? && g.member(me.id) == Some(me),
                "inconsistent membership"
            );
            if row.get::<_, bool>(2)? {
                active = Some(g.id());
            }
            groups.push(g);
        }
        Ok((groups, active))
    }
    pub fn save(&self, g: &Group, activate: bool) -> Result<()> {
        g.signed.verify(&g.owner)?;
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx
            .query_row("SELECT data FROM groups WHERE id=?", [g.id()], |r| r.get(0))
            .optional()?;
        if let Some(data) = previous {
            let old: Group = serde_json::from_str(&data)?;
            ensure!(
                g.owner == old.owner && (g.version() > old.version() || g.signed == old.signed),
                "conflicting or older membership"
            );
        }
        if activate {
            tx.execute("UPDATE groups SET active=0 WHERE active=1", [])?;
        }
        tx.execute(
            "INSERT INTO groups(id,data,active) VALUES(?1,?2,?3)
            ON CONFLICT(id) DO UPDATE SET data=excluded.data,active=max(active,excluded.active)",
            params![g.id(), serde_json::to_string(g)?, activate],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn select(&self, group: Option<Uuid>) -> Result<()> {
        let mut conn = self.connect()?;
        let tx = conn.transaction()?;
        tx.execute("UPDATE groups SET active=0 WHERE active=1", [])?;
        if let Some(id) = group {
            ensure!(
                tx.execute("UPDATE groups SET active=1 WHERE id=?", [id])? == 1,
                "unknown group"
            );
        }
        tx.commit()?;
        Ok(())
    }
    pub fn remove(&self, id: Uuid) -> Result<()> {
        self.connect()?
            .execute("DELETE FROM groups WHERE id=?", [id])?;
        Ok(())
    }
    pub fn remember(&self, group: Uuid, peer: Uuid, addr: SocketAddrV4) -> Result<()> {
        self.connect()?.execute(
            "INSERT INTO endpoints(group_id,peer,address) VALUES(?,?,?)
                ON CONFLICT(group_id,peer) DO UPDATE SET address=excluded.address",
            params![group, peer, addr.to_string()],
        )?;
        Ok(())
    }
    pub fn endpoints(&self, group: Uuid) -> Result<Vec<(Uuid, SocketAddrV4)>> {
        let conn = self.connect()?;
        let mut q = conn.prepare("SELECT peer,address FROM endpoints WHERE group_id=?")?;
        let pairs = q.query_map([group], |r| {
            Ok((r.get::<_, Uuid>(0)?, r.get::<_, String>(1)?))
        })?;
        pairs
            .map(|row| {
                let (id, addr) = row?;
                Ok((id, addr.parse()?))
            })
            .collect()
    }
    pub fn remember_removal(&self, card: &Card, notice: &Removal) -> Result<()> {
        self.connect()?.execute(
            "INSERT OR REPLACE INTO removals(group_id,peer,card,proof) VALUES(?,?,?,?)",
            params![
                notice.group,
                notice.peer,
                serde_json::to_string(card)?,
                serde_json::to_string(notice)?
            ],
        )?;
        Ok(())
    }
    pub fn removal(&self, group: Uuid, peer: Uuid) -> Result<Option<(Card, Removal)>> {
        let conn = self.connect()?;
        let pair = conn
            .query_row(
                "SELECT card,proof FROM removals WHERE group_id=? AND peer=?",
                params![group, peer],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        pair.map(|(card, proof)| {
            let card: Card = serde_json::from_str(&card)?;
            if card.id != peer {
                return Err(eyre!("invalid notice target"));
            }
            Ok((card, serde_json::from_str(&proof)?))
        })
        .transpose()
    }
}
