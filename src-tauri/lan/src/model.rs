use std::collections::HashSet;

use eyre::{Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PROTOCOL: u16 = 1;
pub const MAX_ARCHIVE: u64 = 512 * 1024 * 1024;
pub const MAX_DOCUMENT: usize = 4 * 1024 * 1024;
pub const MAX_MODS: usize = 4096;

// Only validated content IDs may be used for on-disk filenames.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ContentId(String);

impl ContentId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn from_bytes(digest: &[u8; 32]) -> Self {
        Self(hex::encode(digest))
    }
}

impl TryFrom<String> for ContentId {
    type Error = eyre::Report;
    fn try_from(value: String) -> Result<Self> {
        ensure!(
            value.len() == 64
                && value
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "expected a lowercase SHA-256 digest"
        );
        Ok(Self(value))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Package {
    pub repository_uuid: Uuid,
    pub package_uuid: Uuid,
    pub version_uuid: Uuid,
    pub game: String,
    pub name: String,
    pub version: Version,
    pub sha256: ContentId,
    pub file_size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicMod {
    pub package_uuid: Uuid,
    pub version_uuid: Uuid,
    /// Exact Thunderstore owner-name-version, including any prerelease suffix.
    pub full_name: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(tag = "source", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Selection {
    Thunderstore(PublicMod),
    #[serde(rename = "LAN")]
    Lan {
        version_uuid: Uuid,
        enabled: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(tag = "source", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Entry {
    Thunderstore(PublicMod),
    #[serde(rename = "LAN")]
    Lan {
        package: Package,
        enabled: bool,
    },
}

impl Entry {
    pub fn enabled(&self) -> bool {
        match self {
            Self::Lan { enabled, .. } => *enabled,
            Self::Thunderstore(item) => item.enabled,
        }
    }

    pub fn package_uuid(&self) -> Uuid {
        match self {
            Self::Lan { package, .. } => package.package_uuid,
            Self::Thunderstore(item) => item.package_uuid,
        }
    }

    pub fn version_uuid(&self) -> Uuid {
        match self {
            Self::Lan { package, .. } => package.version_uuid,
            Self::Thunderstore(item) => item.version_uuid,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Draft {
    pub game: String,
    pub name: String,
    pub mods: Vec<Selection>,
}

/// Publishing an update requires the revision the editor started from.
#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Update {
    pub profile_uuid: Uuid,
    pub expected_revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u16,
    pub repository_uuid: Uuid,
    pub profile_uuid: Uuid,
    pub revision: u64,
    pub game: String,
    pub name: String,
    pub mods: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configs: Vec<crate::ConfigFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileSummary {
    pub profile_uuid: Uuid,
    pub revision: u64,
    pub game: String,
    pub name: String,
    pub mod_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Catalog {
    pub schema_version: u16,
    pub repository_uuid: Uuid,
    pub packages: Vec<Package>,
    pub profiles: Vec<ProfileSummary>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub previous_revision: Option<u64>,
    pub name_changed: bool,
    pub order_changed: bool,
    pub manifest: Manifest,
    pub added: Vec<Uuid>,
    pub updated: Vec<Uuid>,
    pub removed: Vec<Uuid>,
    pub toggled: Vec<Uuid>,
    pub downloads: Vec<Package>,
    pub config_downloads: Vec<crate::ConfigFile>,
    pub download_bytes: u64,
}

/// Keep the same owner-name-version split as Gale, including hyphens in
/// team names and a prerelease suffix. The value is only a catalog key.
pub(crate) fn public_ident(name: &str) -> bool {
    if name.len() > 512
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
    {
        return false;
    }
    name.rmatch_indices('-').take(2).any(|(i, _)| {
        Version::parse(&name[i + 1..]).is_ok()
            && name[..i]
                .rsplit_once('-')
                .is_some_and(|(owner, package)| !owner.is_empty() && !package.is_empty())
    })
}

/// The desktop adapter also needs to reject Windows device filenames in
/// a user-chosen destination, even when running on another platform.
pub fn valid_profile_folder(name: &str) -> bool {
    name.len() <= 160
        && name.trim() == name
        && !name.contains('/')
        && crate::archive::safe_component(name)
}

pub(crate) fn check_game(game: &str) -> Result<()> {
    ensure!(
        (1..=96).contains(&game.len())
            && game
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "invalid game slug"
    );
    Ok(())
}

pub(crate) fn check_label(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 240 && !name.chars().any(char::is_control),
        "invalid profile name"
    );
    Ok(())
}

pub(crate) fn check_name(name: &str) -> Result<()> {
    ensure!(
        (1..=128).contains(&name.len())
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "invalid local package name"
    );
    ensure!(
        !crate::archive::reserved(name),
        "reserved local package name"
    );
    Ok(())
}

impl Package {
    pub(crate) fn validate(&self, repository: Uuid) -> Result<()> {
        ensure!(
            self.repository_uuid == repository && !repository.is_nil(),
            "foreign package repository"
        );
        ensure!(
            !self.package_uuid.is_nil() && !self.version_uuid.is_nil(),
            "empty package or version identifier"
        );
        check_game(&self.game)?;
        check_name(&self.name)?;
        ensure!(
            (1..=MAX_ARCHIVE).contains(&self.file_size),
            "invalid archive size"
        );
        ensure!(self.version.to_string().len() <= 128, "version too long");
        Ok(())
    }
}

impl Catalog {
    pub fn validate(&self, repository: Uuid) -> Result<()> {
        ensure!(
            self.schema_version == PROTOCOL
                && !repository.is_nil()
                && self.repository_uuid == repository,
            "incompatible repository catalog"
        );
        let mut versions = HashSet::new();
        for p in &self.packages {
            p.validate(repository)?;
            ensure!(versions.insert(p.version_uuid), "duplicate catalog version");
        }
        let mut profiles = HashSet::new();
        for p in &self.profiles {
            check_game(&p.game)?;
            check_label(&p.name)?;
            ensure!(
                !p.profile_uuid.is_nil()
                    && profiles.insert(p.profile_uuid)
                    && p.revision > 0
                    && p.mod_count <= MAX_MODS,
                "invalid catalog profile"
            );
        }
        Ok(())
    }
}

impl Manifest {
    pub fn validate(&self, repository: Uuid, profile: Uuid) -> Result<()> {
        ensure!(
            self.schema_version
                == if self.configs.is_empty() {
                    PROTOCOL
                } else {
                    crate::configs::CONFIG_SCHEMA
                },
            "unsupported profile schema"
        );
        ensure!(
            self.repository_uuid == repository && !repository.is_nil(),
            "unexpected repository"
        );
        ensure!(
            self.profile_uuid == profile && !profile.is_nil(),
            "unexpected profile"
        );
        ensure!(
            (1..=i64::MAX as u64).contains(&self.revision),
            "invalid revision"
        );
        check_label(&self.name)?;
        check_game(&self.game)?;
        crate::configs::validate_list(&self.configs)?;
        ensure!(self.mods.len() <= MAX_MODS, "too many mods");
        let mut packages = HashSet::new();
        let mut versions = HashSet::new();
        let mut names = HashSet::new();
        for entry in &self.mods {
            let id = entry.package_uuid();
            ensure!(
                !id.is_nil() && packages.insert(id),
                "empty or duplicate package UUID"
            );
            ensure!(
                !entry.version_uuid().is_nil() && versions.insert(entry.version_uuid()),
                "empty or duplicate version UUID"
            );
            match entry {
                Entry::Lan { package, .. } => {
                    package.validate(repository)?;
                    ensure!(
                        package.game == self.game,
                        "package belongs to a different game"
                    );
                    ensure!(
                        names.insert(package.name.to_ascii_lowercase()),
                        "duplicate local package name"
                    );
                }
                Entry::Thunderstore(p) => {
                    ensure!(
                        public_ident(&p.full_name),
                        "invalid Thunderstore identifier"
                    );
                }
            }
        }
        Ok(())
    }

    pub fn lan_packages(&self) -> impl Iterator<Item = &Package> {
        self.mods.iter().filter_map(|m| match m {
            Entry::Lan { package, .. } => Some(package),
            Entry::Thunderstore(_) => None,
        })
    }
}
