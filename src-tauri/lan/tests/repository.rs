mod common;
use common::*;

use gale_lan::{ContentId, Entry, Manifest, Repository, Selection, Update, gale::Installed};
use rusqlite::Connection;
use std::{collections::BTreeMap, fs};
use uuid::Uuid;

#[test]
fn stable_repository_package_and_build_ids() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::open(root.path()).unwrap();
    let a = publish(&repo, root.path(), "Skin", b"skin");
    let reopened = Repository::open(root.path()).unwrap();
    assert_eq!(repo.id(), reopened.id());
    assert_eq!(
        a,
        reopened
            .publish_zip(GAME, root.path().join("Skin.zip"))
            .unwrap()
    );
    let b = publish(&reopened, root.path(), "Skin", b"other");
    assert_eq!(a.package_uuid, b.package_uuid);
    assert_eq!(a.version, b.version);
    assert_ne!(a.version_uuid, b.version_uuid);
    assert_ne!(a.sha256, b.sha256);
    assert_eq!(repo.catalog().unwrap().packages.len(), 2);
    assert_eq!(repo.package(a.version_uuid).unwrap(), a);
    assert!(repo.verified_path(&a).unwrap().exists());
    assert!(repo.verified_path(&b).unwrap().exists());
}

#[test]
fn history_is_immutable_and_writers_cannot_clobber_updates() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::open(root.path()).unwrap();
    let p = publish(&repo, root.path(), "Skin", b"skin");
    let mut d = draft(&p);
    let first = repo.publish_profile(d.clone(), None).unwrap();
    assert_eq!(first.revision, 1);
    let edit = Update {
        profile_uuid: first.profile_uuid,
        expected_revision: 1,
    };
    assert_eq!(repo.publish_profile(d.clone(), Some(edit)).unwrap(), first);
    d.mods[1] = Selection::Lan {
        version_uuid: p.version_uuid,
        enabled: true,
    };
    let second = repo.publish_profile(d.clone(), Some(edit)).unwrap();
    assert_eq!(second.revision, 2);
    assert!(repo.publish_profile(d, Some(edit)).is_err());
    let repo = Repository::open(root.path()).unwrap();
    assert_eq!(repo.profile(first.profile_uuid, Some(1)).unwrap(), first);
    assert_eq!(repo.profile(first.profile_uuid, None).unwrap(), second);
    assert!(repo.profile(first.profile_uuid, Some(3)).is_err());
    let json = serde_json::to_value(&first).unwrap();
    assert_eq!(json["schemaVersion"], 1);
    assert_eq!(json["mods"][0]["source"], "Thunderstore");
    assert_eq!(json["mods"][1]["source"], "LAN");
    assert_eq!(
        json["mods"][1]["package"]["versionUuid"],
        p.version_uuid.to_string()
    );
    assert!(!first.mods[1].enabled());
    assert_eq!(serde_json::from_value::<Manifest>(json).unwrap(), first);
}

#[test]
fn wrong_game_duplicate_missing_or_corrupted_packages_prevent_publication() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::open(root.path()).unwrap();
    let p = publish(&repo, root.path(), "Skin", b"skin");
    let mut wrong_game = draft(&p);
    wrong_game.game = "valheim".into();
    assert!(repo.publish_profile(wrong_game, None).is_err());
    let mut duplicate = draft(&p);
    duplicate.mods.push(duplicate.mods[1].clone());
    assert!(repo.publish_profile(duplicate, None).is_err());
    let mut missing = draft(&p);
    missing.mods[1] = Selection::Lan {
        version_uuid: Uuid::new_v4(),
        enabled: true,
    };
    assert!(repo.publish_profile(missing, None).is_err());
    let file = repo.verified_path(&p).unwrap();
    let mut bytes = fs::read(&file).unwrap();
    bytes[1] ^= 1;
    fs::write(file, bytes).unwrap();
    assert!(repo.publish_profile(draft(&p), None).is_err());
    assert!(repo.catalog().unwrap().profiles.is_empty());
    assert_eq!(
        p,
        repo.publish_zip(GAME, root.path().join("Skin.zip"))
            .unwrap()
    );
    repo.verified_path(&p).unwrap();
}

#[test]
fn rejects_malformed_archive_metadata_and_nonportable_paths() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::open(root.path()).unwrap();
    let path = root.path().join("invalid.zip");
    for (name, entry) in [
        ("../bad", "ok.txt"),
        ("CON", "ok.txt"),
        ("Fine", "../bad.txt"),
        ("Fine", "c:/oops.txt"),
        ("Fine", r"plugins\..\outside.dll"),
        ("Fine", "x:stream"),
        ("Fine", "/a.dll"),
        ("Fine", "x/NUL.txt"),
        ("Fine", "x/COM1"),
        ("Fine", "x/naMe. "),
        ("Fine", "Manifest.JSON"),
    ] {
        make_zip(&path, name, "1.0.0", b"x", entry);
        assert!(
            repo.publish_zip(GAME, &path).is_err(),
            "accepted {name} with {entry}"
        );
    }
    fs::write(&path, b"missing ZIP").unwrap();
    assert!(repo.publish_zip(GAME, &path).is_err());
    assert!(repo.catalog().unwrap().packages.is_empty());
    for id in [
        "..".to_string(),
        "Z".repeat(64),
        "A".repeat(64),
        "3".repeat(63),
    ] {
        assert!(ContentId::try_from(id).is_err());
    }
}

#[test]
fn unknown_or_newer_database_is_rejected_without_overwriting() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repository.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE unrelated(a INTEGER);INSERT INTO unrelated VALUES(741);")
        .unwrap();
    assert!(Repository::open(root.path()).is_err());
    assert_eq!(
        conn.query_row("SELECT a FROM unrelated", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        741
    );
    conn.pragma_update(None, "user_version", 999).unwrap();
    assert!(Repository::open(root.path()).is_err());
}

#[test]
fn gale_readonly_mapping_keeps_toggles_and_requires_ambiguous_build_pins() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::open(root.path()).unwrap();
    let file = root.path().join("fixture.sqlite3");
    let db = Connection::open(&file).unwrap();
    db.execute_batch("CREATE TABLE profiles(game_slug TEXT,name TEXT,mods TEXT)")
        .unwrap();
    let items = serde_json::json!([
        {"backend":"Thunderstore","packageUuid":Uuid::from_u128(101),"versionUuid":Uuid::from_u128(102),
            "fullName":"BepInEx-BepInExPack-5.4.2305","enabled":true},
        {"name":"Skin","uuid":Uuid::new_v4(),"version":"1.0.0","enabled":false,"readme":"private","icon":"private"}
    ]);
    db.execute(
        "INSERT INTO profiles VALUES('lethal-company','Friends',?)",
        [items.to_string()],
    )
    .unwrap();
    drop(db);
    let read = |pins| repo.read_gale_profile(&file, GAME.into(), "Friends".into(), pins);
    let before = fs::read(&file).unwrap();
    assert!(read(BTreeMap::new()).is_err());
    let p = publish(&repo, root.path(), "Skin", b"a");
    let d = read(BTreeMap::new()).unwrap();
    assert_eq!(d, draft(&p));
    assert!(!serde_json::to_string(&d).unwrap().contains("private"));
    publish(&repo, root.path(), "Skin", b"b");
    assert!(read(BTreeMap::new()).is_err());
    assert_eq!(
        read(BTreeMap::from([("Skin".into(), p.version_uuid)])).unwrap(),
        d
    );
    assert_eq!(before, fs::read(file).unwrap());
    let unsupported = Installed::Catalog {
        backend: Some("Hexium".into()),
        package_uuid: Uuid::new_v4(),
        version_uuid: Uuid::new_v4(),
        full_name: "Test-Mod-1.0.0".into(),
        enabled: true,
    };
    assert!(
        repo.from_gale(GAME.into(), "A".into(), vec![unsupported], BTreeMap::new())
            .is_err()
    );
}

#[test]
fn manifest_must_be_scoped_to_the_originating_repository() {
    let root = tempfile::tempdir().unwrap();
    let repo = Repository::open(root.path()).unwrap();
    let p = publish(&repo, root.path(), "Skin", b"foo");
    let mut m = repo.publish_profile(draft(&p), None).unwrap();
    assert!(m.validate(Uuid::new_v4(), m.profile_uuid).is_err());
    assert!(m.validate(repo.id(), Uuid::new_v4()).is_err());
    let Entry::Lan { package, .. } = &mut m.mods[1] else {
        unreachable!()
    };
    package.repository_uuid = Uuid::new_v4();
    assert!(m.validate(repo.id(), m.profile_uuid).is_err());
}

#[test]
fn public_identifiers_are_pinned_to_a_package_and_semver() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::open(dir.path()).unwrap();
    let p = publish(&repo, dir.path(), "Sample", b"sample");
    for (name, valid) in [
        ("My-Team-TestMod-1.0.0-rc.2", true),
        ("Team-Mod-1.0.0", true),
        ("Team-Mod-latest", false),
        ("-Mod-1.0.0", false),
        ("https://example.invalid/Team-Mod-1.0.0", false),
        ("Team--1.2.3", false),
    ] {
        let mut d = draft(&p);
        let Selection::Thunderstore(item) = &mut d.mods[0] else {
            unreachable!()
        };
        item.full_name = name.to_owned();
        assert_eq!(repo.publish_profile(d, None).is_ok(), valid, "{name}");
    }
}

#[test]
fn concurrent_edits_only_one_wins() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::open(dir.path()).unwrap();
    let p = publish(&repo, dir.path(), "Demo", b"demo");
    let d = draft(&p);
    let id = repo.publish_profile(d.clone(), None).unwrap().profile_uuid;
    let update = Update {
        profile_uuid: id,
        expected_revision: 1,
    };
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let run = |label: &str| {
            let mut input = d.clone();
            input.name = label.to_owned();
            barrier.wait();
            repo.publish_profile(input, Some(update)).is_ok()
        };
        let task = s.spawn(move || run("left"));
        let other = run("right");
        assert_ne!(other, task.join().unwrap());
    });
    let head = repo.profile(id, None).unwrap();
    assert_eq!(head.revision, 2);
    assert!(matches!(head.name.as_str(), "left" | "right"));
    assert_eq!(repo.profile(id, Some(1)).unwrap().name, "Friends");
}
