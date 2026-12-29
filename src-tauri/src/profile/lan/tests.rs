use super::{finalize, prepare_local, prepare_locals, public_installs, validate_name};
use crate::{game, profile::Profile, thunderstore::Thunderstore};
use gale_lan::{
    Draft, Package, Repository,
    peer::{Client, Share},
};
use gale_lan::{Selection, Update};
use std::io::Write;
use std::path::Path;
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

fn fixture(root: &Path) -> Profile {
    let path = root.join("staging");
    std::fs::create_dir(&path).unwrap();
    Profile {
        id: 1,
        name: "stage".into(),
        path,
        game: game::from_slug("lethal-company").unwrap(),
        mods: vec![],
        ignored_version_updates: Default::default(),
        ignored_package_updates: Default::default(),
        config_cache: Default::default(),
        linked_config: Default::default(),
        modpack: None,
        sync: None,
        custom_args: String::new(),
        server_settings: None,
        missing: false,
        excluded_export_files: Default::default(),
    }
}

fn make_package(repo: &Repository, base: &Path, name: &str) -> Package {
    let file = base.join(format!("{name}.zip"));
    let mut zip = ZipWriter::new(std::fs::File::create(&file).unwrap());
    let opts = SimpleFileOptions::default();
    zip.start_file("manifest.json", opts).unwrap();
    let json = serde_json::json!({"name":name,"version_number":"1.0.0","description":"Example","dependencies":[],"website_url":""});
    zip.write_all(json.to_string().as_bytes()).unwrap();
    zip.start_file("BepInEx/plugins/CustomSkin/skin.png", opts)
        .unwrap();
    zip.write_all(b"sample asset").unwrap();
    zip.start_file("icon.png", opts).unwrap();
    zip.write_all(b"example icon").unwrap();
    zip.finish().unwrap();
    repo.publish_zip("lethal-company", file).unwrap()
}

#[test]
fn rejects_empty_or_path_based_target_names() {
    for s in [
        "",
        " ",
        ".",
        "..",
        "a/../b",
        r"C:\Gale",
        "not.a.folder.",
        "CON",
        "NUL.jpg",
        "COM2",
        "trailing ",
        "abc\n",
    ] {
        assert!(validate_name(s).is_err(), "accepted {s:?}");
    }
    assert!(validate_name("Friends 2").is_ok());
}

#[test]
fn desktop_data_and_update_policy_are_isolated() {
    // Tauri merges the desktop overlay into upstream's versioned base config.
    let context: tauri::Context<tauri::Wry> = tauri::generate_context!();
    let config = context.config();
    assert_eq!(config.identifier, crate::util::path::APP_GUID);
    assert_ne!(config.identifier, "com.kesomannen.gale");
    assert_eq!(config.product_name.as_deref(), Some("Gale LAN"));
    assert_eq!(
        config.plugins.0["updater"]["endpoints"],
        serde_json::json!([])
    );
    assert_eq!(
        config.plugins.0["deep-link"]["desktop"]["schemes"],
        serde_json::json!([])
    );
    assert!(
        config
            .bundle
            .file_associations
            .as_ref()
            .is_none_or(Vec::is_empty)
    );
    // Keep platform differences explicit if we ever need any.
    let windows = include_str!("../../../tauri.windows.conf.json");
    for overlay in [
        include_str!("../../../tauri.linux.conf.json"),
        include_str!("../../../tauri.macos.conf.json"),
    ] {
        assert_eq!(windows, overlay);
    }
}

#[tokio::test]
async fn review_then_install_uses_gale_rules_and_keeps_existing_profiles() {
    let root = tempdir().unwrap();
    let base = root.path();
    let owner = Repository::open(base.join("owner")).unwrap();
    let local = Repository::open(base.join("friend")).unwrap();
    let a = make_package(&owner, base, "FirstSkin");
    let b = make_package(&owner, base, "SecondSkin");
    let draft = Draft {
        game: "lethal-company".into(),
        name: "untrusted / upstream name".into(),
        mods: vec![
            Selection::Lan {
                version_uuid: b.version_uuid,
                enabled: false,
            },
            Selection::Lan {
                version_uuid: a.version_uuid,
                enabled: true,
            },
        ],
    };
    let m = owner.publish_profile(draft.clone(), None).unwrap();
    let mut p = fixture(base);
    assert!(prepare_locals(&local, p.game, base, &m).is_err());
    let share = Share::start(owner.clone(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(share.invitation().clone()).unwrap();
    client.pull(&local, &m).await.unwrap();
    assert!(
        public_installs(&Thunderstore::new(), &m)
            .unwrap()
            .is_empty()
    );
    let mut forged = m.clone();
    forged.name = "different".into();
    assert!(prepare_locals(&local, p.game, base, &forged).is_err());
    let prepared = prepare_locals(&local, p.game, base, &m).unwrap();
    finalize(&mut p, &m, prepared, None, "Friends").unwrap();
    assert_eq!(p.path, base.join("Friends"));
    let origin = super::super::origin::read(&p.path).unwrap().unwrap();
    assert_eq!(origin.repository_uuid, m.repository_uuid);
    assert_eq!(origin.profile_uuid, m.profile_uuid);
    assert_eq!(origin.revision, m.revision);
    assert_eq!(p.mods[0].uuid(), b.package_uuid);
    assert!(!p.mods[0].enabled && p.mods[1].enabled);
    assert_eq!(p.mods[1].uuid(), a.package_uuid);
    let mod_root = p.path.join("BepInEx/plugins");
    assert!(mod_root.join("FirstSkin/CustomSkin/skin.png").is_file());
    assert!(
        mod_root
            .join("SecondSkin/CustomSkin/skin.png.old")
            .is_file()
    );
    assert!(!mod_root.join("SecondSkin/CustomSkin/skin.png").exists());
    assert!(
        p.mods[1]
            .kind
            .as_local()
            .unwrap()
            .icon
            .as_ref()
            .unwrap()
            .exists()
    );
    p.force_toggle_mod(b.package_uuid).unwrap();
    assert!(mod_root.join("SecondSkin/CustomSkin/skin.png").is_file());
    let mut copy = fixture(base);
    let prepared = prepare_locals(&local, copy.game, base, &m).unwrap();
    assert!(finalize(&mut copy, &m, prepared, None, "Friends").is_err());
    assert!(mod_root.join("SecondSkin/CustomSkin/skin.png").is_file());
    let mut change = draft;
    change.mods.pop();
    let next = owner
        .publish_profile(
            change,
            Some(Update {
                profile_uuid: m.profile_uuid,
                expected_revision: 1,
            }),
        )
        .unwrap();
    client.pull(&local, &next).await.unwrap();
    assert!(prepare_locals(&local, p.game, base, &m).is_err());
    assert!(mod_root.join("FirstSkin/CustomSkin/skin.png").is_file());
    share.stop().await;
}

#[test]
fn altered_archive_is_rejected_before_extraction() {
    let temp = tempdir().unwrap();
    let repo = Repository::open(temp.path()).unwrap();
    let p = make_package(&repo, temp.path(), "Sample");
    let path = repo.verified_path(&p).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[25] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert!(
        prepare_local(
            &repo,
            game::from_slug("lethal-company").unwrap(),
            temp.path(),
            &p,
            true
        )
        .is_err()
    );
}

#[tokio::test]
async fn build_own_and_received_snapshots_with_missing_dependency_and_never_trust_edited_payloads()
-> eyre::Result<()> {
    let tmp = tempdir()?;
    let dir = tmp.path();
    let host = Repository::open(dir.join("host"))?;
    let guest = Repository::open(dir.join("guest"))?;
    let file = dir.join("skin.zip");
    let mut zip = ZipWriter::new(std::fs::File::create(&file)?);
    let options = SimpleFileOptions::default();
    zip.start_file("manifest.json", options)?;
    zip.write_all(br#"{"name":"CruiserSkinFix","version_number":"1.1.1","description":"Example","dependencies":["BepInEx-BepInExPack-5.4.2305"],"website_url":""}"#)?;
    zip.start_file("BepInEx/plugins/skin.png", options)?;
    zip.write_all(b"asset")?;
    zip.finish()?;
    let package = host.publish_zip("lethal-company", &file)?;
    assert_eq!(
        host.dependency_hints(&package)?,
        ["BepInEx-BepInExPack-5.4.2305"]
    );
    let mut draft = Draft {
        game: "lethal-company".into(),
        name: "Friends".into(),
        mods: vec![Selection::Lan {
            version_uuid: package.version_uuid,
            enabled: true,
        }],
    };
    let m = host.publish_profile(draft.clone(), None)?;
    let mut p = fixture(dir);
    let game = p.game;
    let mut edited = m.clone();
    edited.mods.clear();
    assert!(prepare_locals(&host, game, dir, &edited).is_err());
    assert!(prepare_locals(&guest, game, dir, &m).is_err());
    let prepared = prepare_locals(&host, game, dir, &m)?;
    finalize(&mut p, &m, prepared, None, "Owner copy")?;
    assert_eq!(p.mods.len(), 1);
    assert_eq!(p.mods[0].uuid(), package.package_uuid);
    assert!(host.subscriptions()?.is_empty());
    let share = Share::start(host.clone(), "127.0.0.1:0".parse()?).await?;
    Client::new(share.invitation().clone())?
        .pull(&guest, &m)
        .await?;
    share.stop().await;
    draft.name = "New version".into();
    let next = host.publish_profile(
        draft,
        Some(Update {
            profile_uuid: m.profile_uuid,
            expected_revision: 1,
        }),
    )?;
    assert!(prepare_locals(&host, game, dir, &m).is_ok());
    host.delete_profile(host.id(), m.profile_uuid, next.revision)?;
    assert!(prepare_locals(&host, game, dir, &m).is_err());
    let mut other = fixture(dir);
    let prepared = prepare_locals(&guest, game, dir, &m)?;
    finalize(&mut other, &m, prepared, None, "Guest copy")?;
    guest.unsubscribe(host.id(), m.profile_uuid, 1)?;
    assert!(prepare_locals(&guest, game, dir, &m).is_err());
    assert!(other.path.exists() && p.path.exists());
    assert!(super::super::origin::read(&other.path)?.is_some());
    Ok(())
}
