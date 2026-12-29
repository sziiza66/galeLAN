mod common;
use common::*;
use std::fs;

use gale_lan::{
    Repository, Selection, Update,
    peer::{Client, Invitation, Share},
};
use uuid::Uuid;

async fn share(repo: &Repository) -> Share {
    Share::start(repo.clone(), "127.0.0.1:0".parse().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn explicit_share_pulls_delta_and_keeps_received_data_private() {
    let root = tempfile::tempdir().unwrap();
    let host = Repository::open(root.path().join("host")).unwrap();
    let local = Repository::open(root.path().join("friend")).unwrap();
    let p = publish(&host, root.path(), "Skin", b"skin");
    let mut d = draft(&p);
    let first = host.publish_profile(d.clone(), None).unwrap();
    let id = first.profile_uuid;
    let server = share(&host).await;
    let client = Client::new(server.invitation().clone()).unwrap();
    let cat = client.catalog().await.unwrap();
    assert_eq!(cat.packages.as_slice(), std::slice::from_ref(&p));
    assert_eq!(cat.profiles[0].profile_uuid, id);
    assert_eq!(client.package(p.version_uuid).await.unwrap(), p);
    let review = client.preview(&local, id).await.unwrap();
    assert_eq!(review.added.len(), 2);
    assert_eq!(review.download_bytes, p.file_size);
    assert!(local.subscription(host.id(), id).unwrap().is_none());
    assert!(!local.has_archive(&p).unwrap());
    client.pull(&local, &review.manifest).await.unwrap();
    assert_eq!(
        local.subscription(host.id(), id).unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        fs::read(local.verified_path(&p).unwrap()).unwrap(),
        fs::read(root.path().join("Skin.zip")).unwrap()
    );
    let repeat = client.pull(&local, &first).await.unwrap();
    assert_eq!(repeat.download_bytes, 0);
    assert!(repeat.toggled.is_empty());
    assert!(
        local.catalog().unwrap().packages.is_empty()
            && local.catalog().unwrap().profiles.is_empty()
    );

    let mut reordered = first.clone();
    reordered.revision += 1;
    reordered.name = "renamed".to_owned();
    reordered.mods.reverse();
    let reorder_plan = local.plan(reordered).unwrap();
    assert!(reorder_plan.name_changed && reorder_plan.order_changed);
    assert!(reorder_plan.added.is_empty() && reorder_plan.download_bytes == 0);

    let new = publish(&host, root.path(), "Another", b"new");
    d.mods[1] = Selection::Lan {
        version_uuid: p.version_uuid,
        enabled: true,
    };
    d.mods.push(Selection::Lan {
        version_uuid: new.version_uuid,
        enabled: true,
    });
    d.mods.remove(0);
    let second = host
        .publish_profile(
            d.clone(),
            Some(Update {
                profile_uuid: id,
                expected_revision: 1,
            }),
        )
        .unwrap();
    assert!(client.pull(&local, &first).await.is_err());
    let delta = client.pull(&local, &second).await.unwrap();
    assert!(!delta.order_changed && !delta.name_changed);
    assert_eq!(delta.removed, [Uuid::from_u128(101)]);
    assert_eq!(delta.toggled, [p.package_uuid]);
    assert_eq!(delta.added, [new.package_uuid]);
    assert_eq!(delta.download_bytes, new.file_size);
    assert!(local.plan(first.clone()).is_err());
    assert_eq!(client.profile(id, Some(1)).await.unwrap(), first);
    let mut changed = second.clone();
    changed.name = "untrusted content".into();
    assert!(local.plan(changed).is_err());

    let rebuild = publish(&host, root.path(), "Skin", b"rebuild");
    d.mods[0] = Selection::Lan {
        version_uuid: rebuild.version_uuid,
        enabled: true,
    };
    let third = host
        .publish_profile(
            d,
            Some(Update {
                profile_uuid: id,
                expected_revision: 2,
            }),
        )
        .unwrap();
    let delta = client.preview(&local, id).await.unwrap();
    assert_eq!(delta.updated, [p.package_uuid]);
    assert_eq!(delta.download_bytes, rebuild.file_size);
    fs::write(host.verified_path(&rebuild).unwrap(), b"corrupt").unwrap();
    assert!(client.pull(&local, &third).await.is_err());
    assert_eq!(local.subscription(host.id(), id).unwrap(), Some(second));
    assert!(!local.has_archive(&rebuild).unwrap());
    server.stop().await;
    assert!(client.catalog().await.is_err());
}

#[tokio::test]
async fn cached_zip_is_rechecked_and_repaired_but_never_shared_by_accident() {
    let root = tempfile::tempdir().unwrap();
    let host = Repository::open(root.path().join("owner")).unwrap();
    let local = Repository::open(root.path().join("client")).unwrap();
    let version = publish(&host, root.path(), "Single", b"single");
    let owner = share(&host).await;
    let remote = Client::new(owner.invitation().clone()).unwrap();
    remote.fetch(&local, &version).await.unwrap();
    let path = local.verified_path(&version).unwrap();
    let mut content = fs::read(&path).unwrap();
    content[0] ^= 1;
    fs::write(&path, content).unwrap();
    assert!(!local.has_archive(&version).unwrap());
    remote.fetch(&local, &version).await.unwrap();
    assert!(local.has_archive(&version).unwrap());
    let mirror = share(&local).await;
    let peer = Client::new(mirror.invitation().clone()).unwrap();
    assert!(peer.package(version.version_uuid).await.is_err());
    assert!(peer.catalog().await.unwrap().packages.is_empty());
}

#[tokio::test]
async fn does_not_listen_on_wildcards_or_accept_an_invitation_from_another_session() {
    let root = tempfile::tempdir().unwrap();
    let host = Repository::open(root.path()).unwrap();
    assert!(
        Share::start(host.clone(), "0.0.0.0:0".parse().unwrap())
            .await
            .is_err()
    );
    assert!(
        Share::start(host.clone(), "[::]:0".parse().unwrap())
            .await
            .is_err()
    );
    let server = share(&host).await;
    let valid = server.invitation().clone();
    let mut json = serde_json::to_value(&valid).unwrap();
    json["token"] = serde_json::json!(Uuid::new_v4());
    let invalid: Invitation = serde_json::from_value(json).unwrap();
    assert!(Client::new(invalid).unwrap().catalog().await.is_err());
    let second = share(&host).await;
    let mut wrong_cert = valid.clone();
    wrong_cert.address = second.invitation().address;
    let err = Client::new(wrong_cert)
        .unwrap()
        .catalog()
        .await
        .unwrap_err();
    assert!(err.to_string().contains("certificate"));
    let mut wrong_repo = valid.clone();
    wrong_repo.repository_uuid = Uuid::new_v4();
    assert!(Client::new(wrong_repo).unwrap().catalog().await.is_err());
    let client = Client::new(valid).unwrap();
    assert_eq!(client.catalog().await.unwrap().repository_uuid, host.id());
    assert!(client.profile(Uuid::new_v4(), None).await.is_err());
}

#[tokio::test]
async fn deleting_a_publication_is_scoped_and_subscriptions_are_independent() -> eyre::Result<()> {
    let root = tempfile::tempdir()?;
    let owner = Repository::open(root.path().join("owner"))?;
    let guest = Repository::open(root.path().join("guest"))?;
    let pkg = publish(&owner, root.path(), "Skin", b"data");
    let source = draft(&pkg);
    let config = gale_lan::ConfigFile::from_bytes("BepInEx/config/balance.cfg".into(), b"1")?;
    let first = owner.publish_with_configs(
        source.clone(),
        None,
        Some(vec![(config.clone(), b"1".to_vec())]),
    )?;
    let same_name = owner.publish_profile(source.clone(), None)?;
    let server = share(&owner).await;
    let client = Client::new(server.invitation().clone())?;
    client.pull(&guest, &first).await?;
    client.pull(&guest, &same_name).await?;
    let id = first.profile_uuid;
    let mut changed = source;
    changed.mods.reverse();
    let next = owner.publish_profile(
        changed,
        Some(Update {
            profile_uuid: id,
            expected_revision: 1,
        }),
    )?;
    assert_eq!(next.revision, 2);
    assert!(owner.delete_profile(guest.id(), id, 2).is_err());
    assert!(owner.delete_profile(owner.id(), id, 1).is_err());
    assert_eq!(client.profile(id, Some(1)).await?, first);
    assert_eq!(client.profile(id, None).await?, next);
    client.pull(&guest, &next).await?;
    assert!(guest.unsubscribe(owner.id(), id, 1).is_err());
    assert!(guest.unsubscribe(guest.id(), id, 2).is_err());
    assert!(guest.unsubscribe(Uuid::new_v4(), id, 2).is_err());
    guest.unsubscribe(owner.id(), id, 2)?;
    assert!(guest.subscription(owner.id(), id)?.is_none());
    assert_eq!(guest.subscriptions()?.len(), 1);
    assert_eq!(client.pull(&guest, &next).await?.download_bytes, 0);
    owner.delete_profile(owner.id(), id, 2)?;
    assert!(owner.delete_profile(owner.id(), id, 2).is_err());
    assert!(client.profile(id, None).await.is_err());
    assert!(client.profile(id, Some(1)).await.is_err());
    assert!(client.profile(id, Some(2)).await.is_err());
    let left = client.catalog().await?;
    assert_eq!(left.profiles.len(), 1);
    assert_eq!(left.profiles[0].profile_uuid, same_name.profile_uuid);
    assert_eq!(left.packages, vec![pkg.clone()]);
    assert!(owner.verified_path(&pkg)?.exists());
    server.stop().await;
    let offline = Repository::open(root.path().join("guest"))?;
    assert_eq!(offline.subscription(owner.id(), id)?, Some(next));
    assert_eq!(offline.config_bytes(&config)?, b"1");
    offline.unsubscribe(owner.id(), id, 2)?;
    assert_eq!(offline.subscriptions()?, vec![same_name]);
    assert!(offline.verified_path(&pkg)?.exists());
    Ok(())
}
