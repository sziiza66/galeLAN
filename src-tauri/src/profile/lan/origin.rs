//! Installation provenance only. This record never selects a peer or grants access.
//! Keep it with the profile because Gale can recycle integer IDs after deletion.
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    path::Path,
};

use eyre::{Result, ensure};
use gale_lan::Manifest;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const FILE: &str = "_state/gale-lan.origin";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Origin {
    pub repository_uuid: Uuid,
    pub profile_uuid: Uuid,
    pub revision: u64,
}

pub(super) fn write(dir: &Path, snapshot: &Manifest) -> Result<()> {
    let origin = Origin {
        repository_uuid: snapshot.repository_uuid,
        profile_uuid: snapshot.profile_uuid,
        revision: snapshot.revision,
    };
    fs::create_dir_all(dir.join("_state"))?;
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dir.join(FILE))?;
    serde_json::to_writer(&file, &origin)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn read(dir: &Path) -> Result<Option<Origin>> {
    let file = match File::open(dir.join(FILE)) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    ensure!(file.metadata()?.len() <= 1024, "invalid origin record");
    let origin: Origin = serde_json::from_reader(file.take(1024))?;
    ensure!(
        !origin.profile_uuid.is_nil() && !origin.repository_uuid.is_nil() && origin.revision > 0,
        "invalid origin record"
    );
    Ok(Some(origin))
}
