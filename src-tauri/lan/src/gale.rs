//! Narrow read-only bridge to upstream Gale profiles. No Gale schema changes.
use std::{collections::BTreeMap, path::Path};

use eyre::{Context, Result, ensure, eyre};
use rusqlite::{Connection, OpenFlags, params};
use semver::Version;
use serde::Deserialize;
use uuid::Uuid;

use crate::{Draft, PublicMod, Repository, Selection};

#[derive(Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Installed {
    Catalog {
        #[serde(default)]
        backend: Option<String>,
        package_uuid: Uuid,
        version_uuid: Uuid,
        full_name: String,
        enabled: bool,
    },
    Local {
        name: String,
        version: Option<Version>,
        enabled: bool,
    },
}

impl Repository {
    /// Resolve source ZIPs explicitly published by the owner. Never guess which
    /// build to use when multiple ZIPs share a name and a version number.
    pub fn from_gale(
        &self,
        game: String,
        name: String,
        installed: Vec<Installed>,
        mut pins: BTreeMap<String, Uuid>,
    ) -> Result<Draft> {
        let catalog = self.catalog()?;
        let mut mods = Vec::with_capacity(installed.len());
        for item in installed {
            let selection = match item {
                Installed::Catalog {
                    backend,
                    package_uuid,
                    version_uuid,
                    full_name,
                    enabled,
                } => {
                    ensure!(
                        backend.as_deref().is_none_or(|b| b == "Thunderstore"),
                        "only Thunderstore and local packages are supported in v1"
                    );
                    Selection::Thunderstore(PublicMod {
                        package_uuid,
                        version_uuid,
                        full_name,
                        enabled,
                    })
                }
                Installed::Local {
                    name,
                    version,
                    enabled,
                } => {
                    let pin = pins.remove(&name);
                    let mut matches = catalog.packages.iter().filter(|p| {
                        p.game == game
                            && p.name == name
                            && version.as_ref().is_none_or(|v| p.version == *v)
                            && pin.is_none_or(|id| p.version_uuid == id)
                    });
                    let package = matches.next().ok_or_else(|| {
                        eyre!("publish the original ZIP for {name} with the matching game and version first")
                    })?;
                    ensure!(
                        matches.next().is_none() && (version.is_some() || pin.is_some()),
                        "ambiguous local package {name}, select its versionUuid explicitly"
                    );
                    Selection::Lan {
                        version_uuid: package.version_uuid,
                        enabled,
                    }
                }
            };
            mods.push(selection);
        }
        ensure!(pins.is_empty(), "unused version pins: {:?}", pins.keys());
        Ok(Draft { game, name, mods })
    }

    /// CLI helper. Only the selected profile's mod list is read. In particular
    /// neither the settings, config files, local paths nor credentials are shared.
    pub fn read_gale_profile(
        &self,
        db: &Path,
        game: String,
        name: String,
        pins: BTreeMap<String, Uuid>,
    ) -> Result<Draft> {
        let conn = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.pragma_update(None, "query_only", true)?;
        let json: String = conn
            .query_row(
                "SELECT mods FROM profiles WHERE game_slug=?1 AND name=?2",
                params![game, name],
                |r| r.get(0),
            )
            .wrap_err("reading selected Gale profile")?;
        self.from_gale(game, name, serde_json::from_str(&json)?, pins)
    }
}
