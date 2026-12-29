//! Only profile revisions refer to published files. Paths are metadata, never
//! cache keys or network addresses. Received objects stay private by default.
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{ErrorKind, Read, Write},
    path::PathBuf,
};

use eyre::{Result, ensure, eyre};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{ContentId, Repository, archive};

pub const CONFIG_SCHEMA: u16 = 2;
pub const MAX_CONFIG_FILES: usize = 1024;
pub const MAX_CONFIG_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_CONFIG_TOTAL: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_BATCH: usize = 128;

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigFile {
    pub path: String,
    pub file_size: u64,
    pub sha256: ContentId,
}

/// Gale finds text formats throughout the profile and more formats in the
/// loader's config directories. The desktop also applies the game's rules.
pub fn config_path_allowed(path: &str) -> bool {
    if path.len() > 512
        || path.split('/').count() > 24
        || !path.split('/').all(archive::safe_component)
    {
        return false;
    }
    let lower = path.to_lowercase();
    let root = lower.split('/').next().unwrap_or_default();
    if matches!(root, "_state" | "snapshots" | "dotnet" | "melonloader")
        || lower == "mods.yml"
        || lower.starts_with("gdweave/core/")
        || lower.starts_with("gdweave/mods/")
        || (lower.starts_with("bepinex/plugins/") && lower.ends_with("/manifest.json"))
    {
        return false;
    }
    let name = lower.rsplit('/').next().unwrap_or_default();
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && matches!(
            ext,
            "cfg"
                | "txt"
                | "json"
                | "yml"
                | "yaml"
                | "ini"
                | "toml"
                | "xml"
                | "conf"
                | "config"
                | "properties"
                | "jsonc"
                | "json5"
        )
}

impl ConfigFile {
    pub fn from_bytes(path: String, data: &[u8]) -> Result<Self> {
        let file = Self {
            path,
            file_size: data.len() as u64,
            sha256: ContentId::from_bytes(&Sha256::digest(data).into()),
        };
        file.validate()?;
        Ok(file)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            config_path_allowed(&self.path),
            "invalid config file path or format"
        );
        ensure!(
            self.file_size <= MAX_CONFIG_BYTES,
            "config file exceeds 8 MiB"
        );
        Ok(())
    }

    pub fn verify(&self, data: &[u8]) -> Result<()> {
        self.validate()?;
        ensure!(
            data.len() as u64 == self.file_size
                && self.sha256 == ContentId::from_bytes(&Sha256::digest(data).into()),
            "config changed or its checksum is incorrect: {}",
            self.path
        );
        Ok(())
    }
}

pub(crate) fn validate_list(files: &[ConfigFile]) -> Result<()> {
    ensure!(
        files.len() <= MAX_CONFIG_FILES,
        "too many config files (limit 1024)"
    );
    let mut total = 0;
    let mut seen = HashSet::new();
    let mut sizes = HashMap::new();
    for file in files {
        file.validate()?;
        total += file.file_size;
        ensure!(
            total <= MAX_CONFIG_TOTAL,
            "configs exceed 32 MiB per profile"
        );
        ensure!(
            sizes
                .insert(&file.sha256, file.file_size)
                .is_none_or(|old| old == file.file_size),
            "inconsistent sizes for identical config data"
        );
        let key = if file.path.starts_with("config/") {
            format!("BepInEx/{}", file.path).to_lowercase()
        } else {
            file.path.to_lowercase()
        };
        ensure!(seen.insert(key), "duplicate config path");
    }
    for key in &seen {
        ensure!(
            !key.match_indices('/')
                .any(|(i, _)| seen.contains(&key[..i])),
            "config file conflicts with a directory"
        );
    }
    Ok(())
}

impl Repository {
    fn config_object(&self, file: &ConfigFile) -> PathBuf {
        self.objects()
            .join(format!("{}.config", file.sha256.as_str()))
    }

    fn cached_config(&self, file: &ConfigFile) -> Result<Option<Vec<u8>>> {
        file.validate()?;
        let handle = match File::open(self.config_object(file)) {
            Ok(f) => f,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut bytes = Vec::new();
        handle.take(file.file_size + 1).read_to_end(&mut bytes)?;
        Ok(file.verify(&bytes).ok().map(|_| bytes))
    }

    pub fn config_bytes(&self, file: &ConfigFile) -> Result<Vec<u8>> {
        self.cached_config(file)?
            .ok_or_else(|| eyre!("missing or damaged config: {}", file.path))
    }

    pub(crate) fn cache_config(&self, file: &ConfigFile, bytes: &[u8]) -> Result<()> {
        file.verify(bytes)?;
        if self.cached_config(file)?.is_none() {
            let mut tmp = self.temporary()?;
            tmp.write_all(bytes)?;
            tmp.flush()?;
            archive::persist(tmp, &self.config_object(file))?;
        }
        Ok(())
    }

    pub(crate) fn missing_configs(&self, files: &[ConfigFile]) -> Result<Vec<ConfigFile>> {
        let mut seen = HashSet::new();
        let mut missing = Vec::new();
        for file in files {
            if seen.insert(&file.sha256) && self.cached_config(file)?.is_none() {
                missing.push(file.clone());
            }
        }
        Ok(missing)
    }

    /// Look up only an owner's published revision. Requests contain bounded
    /// indices into that revision, never filesystem paths or arbitrary digests.
    pub(crate) fn published_configs(
        &self,
        profile: uuid::Uuid,
        revision: u64,
        indices: &[u16],
    ) -> Result<Vec<u8>> {
        ensure!(
            (1..=MAX_BATCH).contains(&indices.len()),
            "invalid config batch"
        );
        let manifest = self.profile(profile, Some(revision))?;
        ensure!(manifest.revision == revision, "wrong config revision");
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for &index in indices {
            ensure!(seen.insert(index), "duplicate config request");
            let file = manifest
                .configs
                .get(usize::from(index))
                .ok_or_else(|| eyre!("unknown config"))?;
            ensure!(
                out.len() as u64 + file.file_size <= MAX_CONFIG_BYTES,
                "config batch too large"
            );
            out.extend(self.config_bytes(file)?);
        }
        Ok(out)
    }
}
