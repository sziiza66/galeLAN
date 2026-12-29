//! ZIPs are treated as immutable input. No entries are extracted by the transport.
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
};

use eyre::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use zip::ZipArchive;

use crate::{ContentId, MAX_ARCHIVE, Package, check_name};

const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
pub(crate) const MAX_MANIFEST: u64 = 128 * 1024;
const MAX_FILES: usize = 8192;

/// Required fields of Gale's local ZIP format. Extra metadata stays in the archive.
#[derive(Deserialize)]
pub(crate) struct Metadata {
    pub name: String,
    pub version_number: Version,
    #[serde(rename = "description")]
    _description: String,
    #[serde(rename = "website_url")]
    _website_url: String,
    pub dependencies: Vec<String>,
}

pub(crate) fn reserved(name: &str) -> bool {
    let n = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        n.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((n.starts_with("COM") || n.starts_with("LPT"))
        && matches!(
            &n[3..],
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        ))
}

pub(crate) fn safe_component(s: &str) -> bool {
    !s.is_empty()
        && !s.ends_with([' ', '.'])
        && !reserved(s)
        && !s
            .chars()
            .any(|c| c.is_control() || r#"<>:"\|?*"#.contains(c))
}

pub(crate) fn inspect(file: &mut (impl Read + Seek)) -> Result<Metadata> {
    file.rewind()?;
    let mut zip = ZipArchive::new(file).wrap_err("reading mod ZIP")?;
    ensure!(
        (1..=MAX_FILES).contains(&zip.len()),
        "invalid ZIP entry count"
    );
    let mut total = 0;
    let mut seen = HashSet::new();
    let mut manifest = None;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().strip_suffix('/').unwrap_or(entry.name());
        ensure!(
            entry.enclosed_name().is_some()
                && !entry.is_symlink()
                && name.split('/').all(safe_component),
            "unsafe ZIP entry"
        );
        ensure!(seen.insert(name.to_lowercase()), "duplicate ZIP path");
        ensure!(
            entry.size() <= MAX_UNPACKED - total,
            "unpacked ZIP too large"
        );
        total += entry.size();
        if entry.is_dir() {
            ensure!(entry.size() == 0, "data in directory entry");
            continue;
        }
        let size = entry.size();
        // Drain each entry with a strict limit to check actual size and CRC.
        if name == "manifest.json" {
            ensure!(size <= MAX_MANIFEST, "manifest.json too large");
            let mut json = String::new();
            entry.take(size + 1).read_to_string(&mut json)?;
            ensure!(json.len() as u64 == size, "wrong manifest length");
            let meta: Metadata = serde_json::from_str(json.trim_start_matches('\u{feff}'))
                .wrap_err("invalid manifest.json")?;
            check_name(&meta.name)?;
            ensure!(
                meta.version_number.to_string().len() <= 128,
                "version too long"
            );
            ensure!(
                meta.dependencies
                    .iter()
                    .all(|d| crate::model::public_ident(d)),
                "invalid dependency"
            );
            manifest = Some(meta);
        } else {
            let actual = io::copy(&mut entry.by_ref().take(size + 1), &mut io::sink())?;
            ensure!(actual == size, "wrong ZIP entry length");
        }
    }
    manifest.ok_or_else(|| eyre::eyre!("missing root manifest.json"))
}

fn digest(file: &mut (impl Read + Seek)) -> Result<ContentId> {
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut count = 0;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= MAX_ARCHIVE, "ZIP exceeds size limit");
        hash.update(&buffer[..n]);
    }
    Ok(ContentId::from_bytes(&hash.finalize().into()))
}

pub(crate) fn stage(
    objects: &Path,
    path: &Path,
) -> Result<(NamedTempFile, Metadata, ContentId, u64)> {
    let source = File::open(path)?;
    let size = source.metadata()?.len();
    ensure!(
        source.metadata()?.is_file() && (1..=MAX_ARCHIVE).contains(&size),
        "invalid package file or size"
    );
    let mut tmp = NamedTempFile::new_in(objects)?;
    let actual = io::copy(&mut source.take(size + 1), &mut tmp)?;
    ensure!(actual == size, "package changed while copying");
    tmp.flush()?;
    let metadata = inspect(tmp.as_file_mut())?;
    let id = digest(tmp.as_file_mut())?;
    Ok((tmp, metadata, id, size))
}

pub(crate) fn verify(file: &mut (impl Read + Seek), package: &Package) -> Result<()> {
    ensure!(
        file.seek(io::SeekFrom::End(0))? == package.file_size,
        "archive size mismatch"
    );
    ensure!(digest(file)? == package.sha256, "archive SHA-256 mismatch");
    file.rewind()?;
    Ok(())
}

pub(crate) fn check_contents(file: &mut (impl Read + Seek), package: &Package) -> Result<()> {
    verify(file, package)?;
    let meta = inspect(file)?;
    ensure!(
        meta.name == package.name && meta.version_number == package.version,
        "archive manifest does not match package"
    );
    file.rewind()?;
    Ok(())
}

pub(crate) fn persist(tmp: NamedTempFile, destination: &Path) -> Result<()> {
    tmp.as_file().sync_all()?;
    // Atomic replacement also repairs a corrupted local copy of the same hash.
    tmp.persist(destination).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn cached(path: &Path, package: &Package) -> Result<bool> {
    match fs::File::open(path) {
        Ok(mut file) => Ok(verify(&mut file, package).is_ok()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
