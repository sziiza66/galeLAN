mod common;
use common::*;
use eyre::Result;
use gale_lan::{
    ConfigFile, Manifest, Repository, Update,
    peer::{Client, Share},
};
use std::fs;
use tempfile::tempdir;

fn cfg(name: &str, contents: &[u8]) -> (ConfigFile, Vec<u8>) {
    (
        ConfigFile::from_bytes(format!("BepInEx/config/{name}"), contents).unwrap(),
        contents.to_vec(),
    )
}

fn update(m: &Manifest) -> Option<Update> {
    Some(Update {
        profile_uuid: m.profile_uuid,
        expected_revision: m.revision,
    })
}

#[test]
fn old_manifests_stay_compatible_and_only_explicit_updates_change_files() -> Result<()> {
    let root = tempdir()?;
    let repo = Repository::open(root.path())?;
    let mods = draft(&publish(&repo, root.path(), "Fix", b"mod"));
    let first = repo.publish_profile(mods.clone(), None)?;
    let json = serde_json::to_string(&first)?;
    assert!(!json.contains("configs"));
    assert_eq!(first.schema_version, 1);
    assert_eq!(serde_json::from_str::<Manifest>(&json)?, first);
    let configs = vec![cfg("B.cfg", b"1"), cfg("A.json", b"{}")];
    let second = repo.publish_with_configs(mods.clone(), update(&first), Some(configs.clone()))?;
    assert_eq!(second.revision, 2);
    assert_eq!(second.schema_version, 2);
    assert!(second.configs[0].path.ends_with("A.json"));
    let same = repo.publish_with_configs(
        mods.clone(),
        update(&second),
        Some(configs.into_iter().rev().collect()),
    )?;
    assert_eq!(same, second);
    assert_eq!(repo.publish_profile(mods.clone(), update(&second))?, second);
    assert!(
        repo.publish_with_configs(mods.clone(), update(&first), Some(vec![]))
            .is_err()
    );
    let cleared = repo.publish_with_configs(mods, update(&second), Some(vec![]))?;
    assert_eq!(cleared.revision, 3);
    assert!(cleared.configs.is_empty());
    assert_eq!(repo.profile(second.profile_uuid, Some(2))?, second);
    Ok(())
}

#[test]
fn malformed_config_manifests_and_stale_file_approvals_are_rejected() -> Result<()> {
    let root = tempdir()?;
    let repo = Repository::open(root.path())?;
    let mods = draft(&publish(&repo, root.path(), "Fix", b"mod"));
    let file = cfg("settings.cfg", b"good");
    let published = repo.publish_with_configs(mods.clone(), None, Some(vec![file.clone()]))?;
    for unsafe_path in [
        "../bad.cfg",
        "bad.cfg/../x.cfg",
        "/Users/name.cfg",
        r"C:\test.cfg",
        "BepInEx/config/ab:cd.cfg",
        "_StAtE/conf.cfg",
        "x.DLL",
        "con.txt",
        "x.txt./x.cfg",
        "BepInEx/plugins/Evil/manifest.json",
        "a//b.ini",
        "a. /b.cfg",
        r"..\escape.txt",
        "mods.yml",
        "Bad.CmD",
        "x.lnk",
        "file.txt\u{0}.cfg",
    ] {
        let mut bad = published.clone();
        bad.configs[0].path = unsafe_path.to_string();
        assert!(
            bad.validate(repo.id(), bad.profile_uuid).is_err(),
            "{unsafe_path}"
        );
    }
    for invalid in [
        vec![file.clone(), cfg("SETTINGS.CFG", b"1")],
        vec![file.clone(), cfg("settings.cfg/x.txt", b"1")],
        vec![(file.0.clone(), b"evil".to_vec())],
    ] {
        assert!(
            repo.publish_with_configs(mods.clone(), update(&published), Some(invalid))
                .is_err()
        );
    }
    assert_eq!(repo.profile(published.profile_uuid, None)?, published);
    Ok(())
}

#[tokio::test]
async fn pulls_changed_configs_in_batches_repairs_corruption_and_keeps_cache_private() -> Result<()>
{
    let root = tempdir()?;
    let owner = Repository::open(root.path().join("owner"))?;
    let guest = Repository::open(root.path().join("guest"))?;
    let package = publish(&owner, root.path(), "Skin", b"skin");
    let draft = draft(&package);
    let mut files: Vec<_> = (0..135)
        .map(|i| cfg(&format!("sub/файл-{i}.cfg"), format!("v{i}").as_bytes()))
        .collect();
    files.push(cfg("empty.cfg", b""));
    files.push(cfg("same.cfg", b"v0"));
    let first = owner.publish_with_configs(draft.clone(), None, Some(files.clone()))?;
    let share = Share::start(owner.clone(), "127.0.0.1:0".parse()?).await?;
    let client = Client::new(share.invitation().clone())?;
    let id = first.profile_uuid;
    let plan = client.preview(&guest, id).await?;
    assert_eq!(plan.config_downloads.len(), 136);
    assert_eq!(
        plan.download_bytes,
        package.file_size
            + files
                .iter()
                .take(135)
                .map(|(f, _)| f.file_size)
                .sum::<u64>()
    );
    client.pull(&guest, &first).await?;
    for (file, data) in &files {
        assert_eq!(guest.config_bytes(file)?, *data);
    }
    assert!(guest.catalog()?.profiles.is_empty());
    assert!(guest.profile(id, None).is_err());
    assert!(
        client
            .preview(&guest, id)
            .await?
            .config_downloads
            .is_empty()
    );
    files[5] = cfg("sub/файл-5.cfg", b"updated");
    files.remove(4);
    let second = owner.publish_with_configs(draft, update(&first), Some(files))?;
    assert!(client.pull(&guest, &first).await.is_err());
    let delta = client.preview(&guest, id).await?;
    assert_eq!(delta.config_downloads.len(), 1);
    assert_eq!(delta.download_bytes, 7);
    assert!(delta.downloads.is_empty());
    let file = &delta.config_downloads[0];
    let object = format!("objects/{}.config", file.sha256.as_str());
    fs::write(root.path().join("owner").join(&object), b"damaged")?;
    assert!(client.pull(&guest, &second).await.is_err());
    assert_eq!(guest.subscription(owner.id(), id)?, Some(first));
    fs::write(root.path().join("owner").join(&object), b"updated")?;
    client.pull(&guest, &second).await?;
    fs::write(root.path().join("guest").join(&object), b"damaged")?;
    assert_eq!(client.pull(&guest, &second).await?.download_bytes, 7);
    share.stop().await;
    let offline = Repository::open(root.path().join("guest"))?;
    assert_eq!(offline.config_bytes(file)?, b"updated");
    assert_eq!(offline.subscription(owner.id(), id)?, Some(second));
    Ok(())
}

#[tokio::test]
async fn respects_config_size_limits_and_batches_large_files_without_losing_zero_length_files()
-> Result<()> {
    let root = tempdir()?;
    let host = Repository::open(root.path().join("owner"))?;
    let local = Repository::open(root.path().join("friend"))?;
    let mods = draft(&publish(&host, root.path(), "Settings", b"fixture"));
    let chunk = gale_lan::MAX_CONFIG_BYTES as usize;
    let first = cfg("large.cfg", &vec![b'a'; chunk]);
    let second = cfg("other.cfg", &[b'b'; 128]);
    let m = host.publish_with_configs(mods.clone(), None, Some(vec![first, second]))?;
    let share = Share::start(host.clone(), "127.0.0.1:0".parse()?).await?;
    let client = Client::new(share.invitation().clone())?;
    let plan = client.pull(&local, &m).await?;
    assert_eq!(plan.config_downloads.len(), 2);
    assert_eq!(local.config_bytes(&m.configs[0])?.len(), chunk);
    assert_eq!(local.config_bytes(&m.configs[1])?.len(), 128);

    let mut invalid = m.clone();
    invalid.configs[0].file_size += 1;
    assert!(invalid.validate(host.id(), m.profile_uuid).is_err());
    invalid.configs = (0..5)
        .map(|index| {
            let mut f = m.configs[0].clone();
            f.path = format!("BepInEx/config/{index}.cfg");
            f
        })
        .collect();
    assert!(invalid.validate(host.id(), m.profile_uuid).is_err());
    invalid.configs.truncate(4);
    invalid.validate(host.id(), m.profile_uuid)?;

    let next = host.publish_with_configs(mods, update(&m), Some(vec![cfg("empty.cfg", b"")]))?;
    let empty = client.preview(&local, m.profile_uuid).await?;
    assert_eq!(empty.download_bytes, 0);
    assert_eq!(empty.config_downloads.len(), 1);
    client.pull(&local, &next).await?;
    assert!(local.config_bytes(&next.configs[0])?.is_empty());
    assert!(
        client
            .preview(&local, m.profile_uuid)
            .await?
            .config_downloads
            .is_empty()
    );
    Ok(())
}
