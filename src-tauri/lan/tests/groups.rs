mod common;
use common::*;
use eyre::{Result, eyre};
use gale_lan::{
    Repository,
    peer::group::{Binding, Node, Snapshot, Vault},
};
use std::fs;
use std::{collections::HashMap, path::Path, sync::Mutex, time::Duration};
use tempfile::tempdir;
use uuid::Uuid;

#[derive(Default)]
struct Memory(Mutex<HashMap<Uuid, Vec<u8>>>);
impl Vault for Memory {
    fn save(&self, id: Uuid, secret: &[u8]) -> Result<()> {
        self.0.lock().unwrap().insert(id, secret.to_vec());
        Ok(())
    }
    fn load(&self, id: Uuid) -> Result<Vec<u8>> {
        self.0
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .ok_or_else(|| eyre!("missing key"))
    }
}
fn start(root: &Path, name: &str, vault: &Memory) -> (Node, Repository) {
    let dir = root.join(name);
    let repo = Repository::open(&dir).unwrap();
    (Node::open(repo.clone(), &dir, name, vault).unwrap(), repo)
}
async fn wait(node: &Node, why: &str, mut ok: impl FnMut(&Snapshot) -> bool) -> Snapshot {
    for _ in 0..250 {
        let status = node.snapshot();
        if ok(&status) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    panic!("{why}: {:?}", node.snapshot());
}
fn sees(state: &Snapshot, id: Uuid) -> bool {
    state
        .groups
        .iter()
        .filter(|g| g.active)
        .flat_map(|g| &g.members)
        .any(|m| m.id == id && m.online && m.repository_uuid.is_some())
}
async fn ready(n: &Node) -> std::net::SocketAddrV4 {
    wait(n, "listener", |s| s.listening.is_some())
        .await
        .listening
        .unwrap()
}
async fn join(host: &Node, friend: &Node, visible: bool) {
    let target = friend.snapshot().me;
    friend.look(Some(Binding::loopback())).unwrap();
    let addr = ready(friend).await;
    ready(host).await;
    host.probe(addr).unwrap();
    let seen = wait(host, "guest announcement", |s| {
        s.nearby.iter().any(|m| m.id == target)
    })
    .await;
    let guest = seen.nearby.iter().find(|m| m.id == target).unwrap();
    assert!(host.invite(target, "wrong identity").await.is_err());
    host.invite(target, &guest.code).await.unwrap();
    let incoming = friend.snapshot().incoming[0].clone();
    assert_eq!(incoming.code.as_deref(), Some(guest.code.as_str()));
    assert!(!incoming.from_file);
    friend
        .accept(incoming.id, Binding::loopback(), visible, true)
        .await
        .unwrap();
    assert!(friend.snapshot().groups[0].active);
    assert!(host.snapshot().outgoing.is_empty());
}

#[tokio::test]
async fn discovery_join_visibility_pull_restart_switch_and_remove() {
    let root = tempdir().unwrap();
    let vault = Memory::default();
    let (a, ra) = start(root.path(), "Alice", &vault);
    let (b, rb) = start(root.path(), "Bob", &vault);
    let alice = a.snapshot().me;
    let bob = b.snapshot().me;
    assert!(a.snapshot().listening.is_none());
    let id = a
        .create("Friends".into(), Binding::loopback(), true, true)
        .unwrap();
    let package = publish(&ra, root.path(), "Skin", b"skin");
    let manifest = ra.publish_profile(draft(&package), None).unwrap();
    join(&a, &b, false).await;
    assert!(b.remove_member(id, alice).await.is_err());
    assert!(a.remove_member(id, alice).await.is_err());
    assert!(b.save_invite(&root.path().join("no.json")).is_err());
    wait(&b, "automatic group access", |s| sees(s, alice)).await;
    let client = b.client(id, alice).unwrap();
    assert_eq!(client.catalog().await.unwrap().profiles.len(), 1);
    let plan = client.preview(&rb, manifest.profile_uuid).await.unwrap();
    client.pull(&rb, &plan.manifest).await.unwrap();
    assert!(rb.verified_path(&package).is_ok());
    assert!(a.client(id, bob).is_err());
    b.settings(id, Binding::loopback(), true, true).unwrap();
    wait(&a, "visible repository", |s| sees(s, bob)).await;
    let old = a.client(id, bob).unwrap();
    // Publishing an independent ZIP also changes the presence signal.
    publish(&rb, root.path(), "Extra", b"standalone");
    wait(&a, "standalone release promoted", |s| {
        s.groups[0]
            .members
            .iter()
            .any(|m| m.id == bob && m.published_releases == Some(1))
    })
    .await;
    assert!(old.catalog().await.is_ok());
    b.settings(id, Binding::loopback(), false, true).unwrap();
    assert!(old.catalog().await.is_err());
    let second = b
        .create("Other".into(), Binding::loopback(), true, true)
        .unwrap();
    assert!(client.catalog().await.is_err());
    assert!(old.catalog().await.is_err());
    assert_eq!(b.snapshot().groups[0].id, second);
    b.select(Some(id)).unwrap();
    assert_eq!(b.snapshot().groups[0].id, id);
    assert!(!b.snapshot().groups[0].visible);
    drop(b);
    let (b, rb) = start(root.path(), "Bob", &vault);
    assert_eq!(b.snapshot().me, bob);
    wait(&b, "reconnected without new invitation", |s| sees(s, alice)).await;
    assert_eq!(
        rb.subscription(ra.id(), manifest.profile_uuid).unwrap(),
        Some(manifest)
    );
    wait(&a, "new address after restart", |s| {
        s.groups[0]
            .members
            .iter()
            .any(|m| m.id == bob && m.address == b.snapshot().listening)
    })
    .await;
    a.remove_member(id, bob).await.unwrap();
    wait(&b, "owner revocation", |s| {
        !s.groups.iter().any(|g| g.id == id)
    })
    .await;
    assert_eq!(a.snapshot().groups[0].version, 3);
    assert!(a.client(id, bob).is_err());
}

#[tokio::test]
async fn file_enrollment_is_scoped_to_one_approved_guest() {
    let root = tempdir().unwrap();
    let vault = Memory::default();
    let (a, _) = start(root.path(), "Alice", &vault);
    let (b, _) = start(root.path(), "Bob", &vault);
    let (c, _) = start(root.path(), "Cathy", &vault);
    let id = a
        .create("Team".into(), Binding::loopback(), true, true)
        .unwrap();
    ready(&a).await;
    let path = root.path().join("group.gale.json");
    a.save_invite(&path).unwrap();
    assert!(a.save_invite(&path).is_err());
    let key = b.load_invite(&path).unwrap();
    assert!(b.snapshot().incoming[0].from_file);
    b.accept(key, Binding::loopback(), true, true)
        .await
        .unwrap();
    assert!(b.snapshot().groups.is_empty());
    assert_eq!(a.snapshot().groups[0].members.len(), 1);
    let application = a.snapshot().outgoing[0].clone();
    assert_eq!(application.name.as_deref(), Some("Bob"));
    assert_eq!(application.code, b.snapshot().incoming[0].code);
    let other = c.load_invite(&path).unwrap();
    assert!(
        c.accept(other, Binding::loopback(), true, true)
            .await
            .is_err()
    );
    assert!(a.approve(key, "invalid").is_err());
    a.approve(key, application.code.as_ref().unwrap()).unwrap();
    wait(&b, "file accepted", |s| s.groups.iter().any(|g| g.id == id)).await;
    assert!(
        c.accept(other, Binding::loopback(), false, true)
            .await
            .is_err()
    );
    assert_eq!(a.snapshot().groups[0].members.len(), 2);
}

#[tokio::test]
async fn newer_signed_roster_reaches_offline_member_without_owner() {
    let root = tempdir().unwrap();
    let vault = Memory::default();
    let (a, _) = start(root.path(), "Alice", &vault);
    let (b, _) = start(root.path(), "Bob", &vault);
    let (c, _) = start(root.path(), "Cathy", &vault);
    let id = a
        .create("Team".into(), Binding::loopback(), false, true)
        .unwrap();
    join(&a, &b, true).await;
    drop(b);
    join(&a, &c, true).await;
    drop(a);
    let (b, _) = start(root.path(), "Bob", &vault);
    let addr = ready(&b).await;
    assert_eq!(b.snapshot().groups[0].version, 2);
    c.probe(addr).unwrap();
    wait(&b, "offline roster propagation", |s| {
        s.groups[0].version == 3 && sees(s, c.snapshot().me)
    })
    .await;
    wait(&c, "mutual access", |s| sees(s, b.snapshot().me)).await;
    assert!(
        c.client(id, b.snapshot().me)
            .unwrap()
            .catalog()
            .await
            .is_ok()
    );
    assert!(
        b.client(id, c.snapshot().me)
            .unwrap()
            .catalog()
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn owner_cancellation_and_file_expiry_do_not_enroll_a_device() {
    let root = tempdir().unwrap();
    let vault = Memory::default();
    let (a, _) = start(root.path(), "Owner", &vault);
    let (b, _) = start(root.path(), "Reader", &vault);
    a.create("Team".into(), Binding::loopback(), false, true)
        .unwrap();
    ready(&a).await;
    let path = root.path().join("invite.gale.json");
    a.save_invite(&path).unwrap();
    let mut expired: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    expired["expiresAt"] = serde_json::json!(1);
    let copy = root.path().join("expired.json");
    fs::write(&copy, expired.to_string()).unwrap();
    assert!(b.load_invite(&copy).is_err());
    let id = b.load_invite(&path).unwrap();
    b.accept(id, Binding::loopback(), false, true)
        .await
        .unwrap();
    assert!(b.snapshot().discoverable_until.is_none());
    a.cancel(id).unwrap();
    wait(&b, "definite rejection", |s| {
        s.incoming.is_empty() && s.notice.as_deref() == Some("denied")
    })
    .await;
    assert!(b.snapshot().groups.is_empty());
    assert_eq!(a.snapshot().groups[0].members.len(), 1);
}

#[tokio::test]
async fn no_secrets_in_public_state_and_only_the_active_group_is_restored() {
    let root = tempfile::tempdir().unwrap();
    let vault = Memory::default();
    let (node, _) = start(root.path(), "Alice", &vault);
    let first = node
        .create("Zulu".into(), Binding::loopback(), true, true)
        .unwrap();
    let second = node
        .create("Alpha".into(), Binding::loopback(), false, false)
        .unwrap();
    node.select(Some(first)).unwrap();
    assert!(node.snapshot().groups[0].active);
    let public = serde_json::to_string(&node.snapshot()).unwrap();
    for field in [
        "privateKey",
        "cert",
        "ticket",
        "secret",
        "signature",
        "token",
    ] {
        assert!(!public.contains(&format!("\"{field}\":")));
    }
    drop(node);
    let (node, _) = start(root.path(), "Alice", &vault);
    let groups = node.snapshot().groups;
    assert_eq!(groups[0].id, first);
    assert_eq!(groups[1].id, second);
    assert!(groups[0].active && !groups[1].active);
    assert!(groups[0].visible && !groups[1].visible);
    node.select(None).unwrap();
    drop(node);
    let (node, _) = start(root.path(), "Alice", &vault);
    assert!(!node.snapshot().groups.iter().any(|g| g.active));
    assert!(node.snapshot().listening.is_none());
}

#[tokio::test]
async fn only_consented_devices_can_be_invited_and_declining_requires_no_cleanup() {
    let root = tempdir().unwrap();
    let vault = Memory::default();
    let (host, _) = start(root.path(), "Owner", &vault);
    let (guest, _) = start(root.path(), "Guest", &vault);
    host.create("Group".into(), Binding::loopback(), true, true)
        .unwrap();
    assert!(host.invite(guest.snapshot().me, "unknown").await.is_err());
    guest.look(Some(Binding::loopback())).unwrap();
    ready(&host).await;
    host.probe(ready(&guest).await).unwrap();
    let status = wait(&host, "discover", |s| !s.nearby.is_empty()).await;
    host.invite(guest.snapshot().me, &status.nearby[0].code)
        .await
        .unwrap();
    let id = guest.snapshot().incoming[0].id;
    guest.decline(id).await.unwrap();
    assert!(host.snapshot().outgoing.is_empty());
    assert_eq!(host.snapshot().groups[0].members.len(), 1);
    guest.look(None).unwrap();
    wait(&guest, "stop discovery", |s| s.listening.is_none()).await;
}

#[tokio::test]
async fn stale_handles_do_not_recreate_missing_databases() -> Result<()> {
    let root = tempdir()?;
    let vault = Memory::default();
    let (node, repo) = start(root.path(), "Local", &vault);
    let groups = root.path().join("Local/groups.sqlite3");
    let catalog = root.path().join("Local/repository.sqlite3");
    fs::rename(&groups, root.path().join("groups.sqlite3"))?;
    fs::rename(&catalog, root.path().join("repository.sqlite3"))?;
    assert!(
        node.create("TEST".into(), Binding::loopback(), true, false)
            .is_err()
    );
    assert!(repo.catalog().is_err());
    assert!(!groups.exists());
    assert!(!catalog.exists());
    node.shutdown().await
}

#[tokio::test]
async fn config_only_publication_reaches_group_without_republishing_guests_files() -> Result<()> {
    let root = tempdir()?;
    let vault = Memory::default();
    let (a, host) = start(root.path(), "Owner", &vault);
    let (b, guest) = start(root.path(), "Subscriber", &vault);
    let group = a.create("Config".into(), Binding::loopback(), true, true)?;
    let draft = draft(&publish(&host, root.path(), "Fix", b"skin"));
    let old = host.publish_profile(draft.clone(), None)?;
    join(&a, &b, true).await;
    let owner = a.snapshot().me;
    wait(&b, "owner catalog", |s| sees(s, owner)).await;
    let client = b.client(group, owner)?;
    client.pull(&guest, &old).await?;
    let file = gale_lan::ConfigFile::from_bytes("BepInEx/config/level.cfg".into(), b"a=2")?;
    let next = host.publish_with_configs(
        draft,
        Some(gale_lan::Update {
            profile_uuid: old.profile_uuid,
            expected_revision: old.revision,
        }),
        Some(vec![(file.clone(), b"a=2".to_vec())]),
    )?;
    wait(&b, "configuration update", |s| {
        s.groups[0].members.iter().any(|p| {
            p.id == owner
                && p.profiles
                    .iter()
                    .any(|v| v.profile_uuid == next.profile_uuid && v.revision == 2)
        })
    })
    .await;
    let plan = client.pull(&guest, &next).await?;
    assert_eq!(plan.download_bytes, 3);
    assert_eq!(guest.config_bytes(&file)?, b"a=2");
    wait(&a, "guest catalog", |s| sees(s, b.snapshot().me)).await;
    let reverse = a.client(group, b.snapshot().me)?;
    assert!(reverse.profile(next.profile_uuid, None).await.is_err());
    a.settings(group, Binding::loopback(), false, true)?;
    assert!(client.profile(next.profile_uuid, None).await.is_err());
    Ok(())
}
