//! Persistent, owner-managed groups. Only the active group can use the listener.
//! V1 CLI invitations are independent and are never accepted as memberships.
use eyre::{OptionExt, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddrV4,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, task::JoinHandle};
use uuid::Uuid;

use super::Client;
use crate::Repository;
pub use identity::Vault;
use identity::{Card, Device, Removal, Roster, Signed, comparison_code};
pub use network::adapters;
use store::{Group, Store};
pub(super) use transport::Access;
pub use types::*;

mod identity;
mod invite;
mod network;
mod store;
mod transport;
mod types;

const VERSION: u16 = 2;
const MAX_MEMBERS: usize = 64;
const JOIN_WINDOW: u64 = 120;
const EXPIRY: u64 = 600;
const MAX_PENDING: usize = 32;
const ONLINE: Duration = Duration::from_secs(16);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct Candidate {
    card: Card,
    addr: SocketAddrV4,
    seen: Instant,
}

#[derive(Clone)]
struct Outgoing {
    ticket: Ticket,
    target: Option<Card>,
    address: Option<SocketAddrV4>,
    approved: bool,
    joined: bool,
}
#[derive(Clone)]
struct Incoming {
    ticket: Ticket,
    /// Set only after the local user accepts.
    settings: Option<JoinSettings>,
}
#[derive(Clone)]
struct JoinSettings {
    binding: Binding,
    visible: bool,
    updates: bool,
}
struct Live {
    addr: SocketAddrV4,
    seen: Instant,
    pulse: Pulse,
}

struct Session {
    groups: Vec<Group>,
    active: Option<Uuid>,
    listening: Option<SocketAddrV4>,
    looking: Option<(Binding, u64)>,
    opening: Option<(Binding, u64)>,
    rejected: Vec<(Card, u64)>,
    nearby: HashMap<Uuid, Candidate>,
    inbound: HashMap<Uuid, Incoming>,
    outbound: HashMap<Uuid, Outgoing>,
    online: HashMap<Uuid, Live>,
    known: HashMap<Uuid, SocketAddrV4>,
    error: Option<String>,
    notice: Option<String>,
    probes: Vec<SocketAddrV4>,
}

impl Session {
    fn group(&self) -> Option<&Group> {
        self.groups.iter().find(|g| Some(g.id()) == self.active)
    }
    fn active_group(&self, id: Uuid) -> Result<&Group> {
        self.group()
            .filter(|g| g.id() == id)
            .ok_or_eyre("group is no longer active")
    }
    fn owner(&self, me: Uuid) -> Result<&Group> {
        let g = self.group().ok_or_eyre("select a group first")?;
        ensure!(
            g.owner.id == me,
            "only the group creator can change membership"
        );
        Ok(g)
    }
    fn binding(&self) -> Option<Binding> {
        self.group()
            .map(|g| g.binding.clone())
            .or_else(|| self.opening.as_ref().map(|(b, _)| b.clone()))
            .or_else(|| self.looking.as_ref().map(|(b, _)| b.clone()))
            .or_else(|| {
                self.inbound
                    .values()
                    .find_map(|i| i.settings.as_ref().map(|settings| settings.binding.clone()))
            })
    }
    fn clean(&mut self) {
        let t = now();
        self.rejected.retain(|(_, until)| *until > t);
        if self.opening.as_ref().is_some_and(|(_, until)| *until <= t) {
            self.opening = None;
        }
        if self
            .inbound
            .values()
            .any(|i| i.settings.is_some() && i.ticket.expires_at <= t)
        {
            self.notice = Some("expired".into());
        }
        self.nearby.retain(|_, c| c.seen.elapsed() < ONLINE);
        self.online.retain(|_, live| live.seen.elapsed() < ONLINE);
        self.inbound.retain(|_, i| i.ticket.expires_at > t);
        self.outbound.retain(|_, i| i.ticket.expires_at > t);
        if self.looking.as_ref().is_some_and(|(_, until)| *until <= t) {
            self.looking = None;
        }
    }
    fn forget_sessions(&mut self) {
        self.looking = None;
        self.opening = None;
        self.rejected.clear();
        self.online.clear();
        self.nearby.clear();
        self.inbound.clear();
        self.outbound.clear();
        self.probes.clear();
        self.known.clear();
        self.notice = None;
    }
}

struct Shared {
    repo: Repository,
    store: Store,
    device: Device,
    state: Mutex<Session>,
    access: watch::Sender<u64>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Session> {
        self.state.lock().expect("group state poisoned")
    }
    fn invalidate(&self) {
        self.access.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn activate(&self, s: &mut Session, id: Option<Uuid>) -> Result<()> {
        let known = match id {
            Some(id) => self.store.endpoints(id)?.into_iter().collect(),
            None => HashMap::new(),
        };
        s.forget_sessions();
        s.active = id;
        s.known = known
            .into_iter()
            .filter(|(peer, _)| s.group().is_some_and(|g| g.member(*peer).is_some()))
            .collect();
        s.error = None;
        self.invalidate();
        Ok(())
    }

    fn set_group(&self, s: &mut Session, g: Group, activate: bool) -> Result<()> {
        self.store.save(&g, activate)?;
        let id = g.id();
        s.groups.retain(|item| item.id() != id);
        s.groups.push(g);
        if activate {
            self.activate(s, Some(id))?;
        } else if s.active == Some(id) {
            let retained: HashSet<_> = s
                .group()
                .unwrap()
                .signed
                .roster
                .members
                .iter()
                .map(|m| m.id)
                .collect();
            s.online.retain(|k, _| retained.contains(k));
            s.known.retain(|k, _| retained.contains(k));
            s.nearby.retain(|k, _| !retained.contains(k));
            self.invalidate();
        }
        Ok(())
    }

    fn remember(&self, s: &mut Session, peer: Uuid, addr: SocketAddrV4) {
        if let Some(id) = s.active
            && s.known.get(&peer) != Some(&addr)
        {
            s.known.insert(peer, addr);
            let _ = self.store.remember(id, peer, addr);
        }
    }

    fn remove_local(&self, s: &mut Session, id: Uuid) -> Result<()> {
        self.store.remove(id)?;
        s.groups.retain(|g| g.id() != id);
        if s.active == Some(id) {
            self.activate(s, None)?;
        }
        Ok(())
    }

    // Only the pinned creator can change a roster, even if an ordinary member
    // relays the new snapshot after the creator has gone offline.
    fn apply_roster(&self, s: &mut Session, signed: Signed) -> Result<()> {
        let mut g = s.active_group(signed.roster.group)?.clone();
        if g.signed == signed {
            return Ok(());
        }
        ensure!(
            g.owner.id != self.device.card.id,
            "the owner is authoritative"
        );
        ensure!(
            signed.roster.revision > g.version(),
            "stale membership version"
        );
        signed.verify(&g.owner)?;
        if signed.member(self.device.card.id) != Some(&self.device.card) {
            self.remove_local(s, g.id())?;
            s.notice = Some("removed".into());
            return Ok(());
        }
        g.signed = signed;
        self.set_group(s, g, false)
    }

    fn apply_removal(&self, s: &mut Session, proof: Removal) -> Result<()> {
        let g = s.active_group(proof.group)?;
        ensure!(
            proof.peer == self.device.card.id
                && g.owner.id != proof.peer
                && proof.revision > g.version(),
            "invalid removal"
        );
        proof.verify(&g.owner)?;
        self.remove_local(s, proof.group)?;
        s.notice = Some("removed".into());
        Ok(())
    }
}

/// Keep exactly one node per application instance. There is no listener until
/// a group is activated or the user explicitly enters invitation mode.
pub struct Node {
    inner: Arc<Shared>,
    worker: JoinHandle<()>,
}
impl Drop for Node {
    fn drop(&mut self) {
        self.inner.invalidate();
        self.worker.abort();
    }
}

impl Node {
    /// Stop accepting requests and let outstanding blocking database calls
    /// drain before the desktop moves the directory holding these databases.
    pub async fn shutdown(mut self) -> Result<()> {
        self.inner.invalidate();
        self.worker.abort();
        let _ = (&mut self.worker).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while Arc::strong_count(&self.inner) > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| eyre::eyre!("LAN is still in use"))?;
        Ok(())
    }

    pub fn open(
        repo: Repository,
        root: &Path,
        default_name: &str,
        vault: &dyn Vault,
    ) -> Result<Self> {
        let (store, device) = Store::new(root, default_name, vault)?;
        let (groups, active) = store.read(&device.card)?;
        let known = if let Some(id) = active {
            store.endpoints(id)?.into_iter().collect()
        } else {
            HashMap::new()
        };
        let mut known: HashMap<Uuid, SocketAddrV4> = known;
        known.retain(|peer, _| {
            groups
                .iter()
                .any(|g| Some(g.id()) == active && g.member(*peer).is_some())
        });
        let inner = Arc::new(Shared {
            repo,
            store,
            device,
            access: watch::channel(0).0,
            state: Mutex::new(Session {
                groups,
                active,
                known,
                listening: None,
                looking: None,
                opening: None,
                rejected: Vec::new(),
                nearby: HashMap::new(),
                inbound: HashMap::new(),
                outbound: HashMap::new(),
                online: HashMap::new(),
                error: None,
                notice: None,
                probes: Vec::new(),
            }),
        });
        let worker = tokio::spawn(network::run(inner.clone()));
        Ok(Self { inner, worker })
    }

    pub fn snapshot(&self) -> Snapshot {
        let shared = &self.inner;
        let me = &shared.device.card;
        let mut s = shared.lock();
        s.clean();
        let mut groups = Vec::new();
        for g in &s.groups {
            let active = s.active == Some(g.id());
            let members = g
                .signed
                .roster
                .members
                .iter()
                .map(|p| {
                    let live = active.then(|| s.online.get(&p.id)).flatten();
                    let own = me.id == p.id && active;
                    MemberInfo {
                        id: p.id,
                        name: p.name.clone(),
                        online: if own {
                            s.listening.is_some()
                        } else {
                            live.is_some()
                        },
                        address: if own {
                            s.listening
                        } else {
                            live.map(|l| l.addr)
                        },
                        repository_uuid: if own {
                            g.visible.then_some(shared.repo.id())
                        } else {
                            live.and_then(|l| l.pulse.repository)
                        },
                        published_releases: live.and_then(|l| l.pulse.published_releases),
                        profiles: if g.check_updates {
                            live.map(|l| l.pulse.profiles.clone()).unwrap_or_default()
                        } else {
                            Vec::new()
                        },
                    }
                })
                .collect();
            groups.push(GroupInfo {
                id: g.id(),
                name: g.signed.roster.name.clone(),
                owner: g.owner.id,
                version: g.version(),
                active,
                visible: g.visible,
                check_updates: g.check_updates,
                binding: g.binding.clone(),
                members,
            });
        }
        groups.sort_by_key(|g| (!g.active, g.name.to_lowercase(), g.id));
        let mut nearby = Vec::new();
        if let Ok(g) = s.owner(me.id) {
            for c in s.nearby.values().filter(|c| g.member(c.card.id).is_none()) {
                nearby.push(Nearby {
                    id: c.card.id,
                    name: c.card.name.clone(),
                    address: c.addr,
                    code: comparison_code(g.id(), me, &c.card),
                });
            }
        }
        nearby.sort_by_key(|c| c.name.to_lowercase());
        let incoming = s
            .inbound
            .values()
            .map(|i| {
                let t = &i.ticket;
                OfferInfo {
                    id: t.id,
                    group: t.group,
                    group_name: t.group_name.clone(),
                    name: Some(t.owner.name.clone()),
                    address: Some(t.address),
                    code: Some(comparison_code(t.group, &t.owner, me)),
                    expires_at: t.expires_at,
                    from_file: t.target.is_none(),
                    pending: i.settings.is_some(),
                    approved: false,
                }
            })
            .collect();
        let outgoing = s
            .outbound
            .values()
            .filter(|o| !o.joined)
            .map(|o| {
                let t = &o.ticket;
                OfferInfo {
                    id: t.id,
                    group: t.group,
                    group_name: t.group_name.clone(),
                    name: o.target.as_ref().map(|p| p.name.clone()),
                    address: o.address,
                    code: o.target.as_ref().map(|p| comparison_code(t.group, me, p)),
                    expires_at: t.expires_at,
                    from_file: t.target.is_none(),
                    pending: !o.approved && o.target.is_some(),
                    approved: o.approved,
                }
            })
            .collect();
        Snapshot {
            client_version: env!("CARGO_PKG_VERSION"),
            me: me.id,
            name: me.name.clone(),
            groups,
            nearby,
            incoming,
            outgoing,
            listening: s.listening,
            discoverable_until: s.looking.as_ref().map(|(_, t)| *t).filter(|t| *t > now()),
            error: s.error.clone(),
            notice: s.notice.clone(),
        }
    }

    pub fn create(
        &self,
        name: String,
        binding: Binding,
        visible: bool,
        check_updates: bool,
    ) -> Result<Uuid> {
        identity::check_name(&name)?;
        network::resolve(&binding)?;
        let me = &self.inner.device;
        let id = Uuid::new_v4();
        let signed = Signed::create(
            me,
            Roster {
                group: id,
                name,
                owner: me.card.id,
                revision: 1,
                members: vec![me.card.clone()],
            },
        )?;
        let mut s = self.inner.lock();
        self.inner.set_group(
            &mut s,
            Group {
                owner: me.card.clone(),
                signed,
                visible,
                check_updates,
                binding,
            },
            true,
        )?;
        Ok(id)
    }

    pub fn select(&self, group: Option<Uuid>) -> Result<()> {
        let mut s = self.inner.lock();
        if let Some(id) = group {
            ensure!(s.groups.iter().any(|g| g.id() == id), "unknown group");
        }
        self.inner.store.select(group)?;
        self.inner.activate(&mut s, group)
    }

    pub fn settings(
        &self,
        group: Uuid,
        binding: Binding,
        visible: bool,
        check_updates: bool,
    ) -> Result<()> {
        let mut s = self.inner.lock();
        let mut g = s
            .groups
            .iter()
            .find(|g| g.id() == group)
            .cloned()
            .ok_or_eyre("unknown group")?;
        // A disconnected adapter must not prevent an owner from hiding the repository.
        if g.binding != binding {
            network::resolve(&binding)?;
        }
        let restart = s.active == Some(group) && g.binding != binding;
        g.visible = visible;
        g.check_updates = check_updates;
        g.binding = binding;
        self.inner.set_group(&mut s, g, restart)
    }

    pub fn forget(&self, id: Uuid) -> Result<()> {
        let mut s = self.inner.lock();
        let g = s
            .groups
            .iter()
            .find(|g| g.id() == id)
            .ok_or_eyre("unknown group")?;
        ensure!(
            g.owner.id != self.inner.device.card.id || g.signed.roster.members.len() == 1,
            "remove members before deleting a group"
        );
        self.inner.remove_local(&mut s, id)
    }

    pub async fn remove_member(&self, group: Uuid, peer: Uuid) -> Result<()> {
        let (card, notice, address) = {
            let mut s = self.inner.lock();
            let device = &self.inner.device;
            let mut g = s.owner(device.card.id)?.clone();
            ensure!(
                g.id() == group && device.card.id != peer,
                "cannot remove the owner or edit an inactive group"
            );
            let card = g.member(peer).cloned().ok_or_eyre("unknown member")?;
            let mut next = g.signed.roster.clone();
            next.members.retain(|p| p.id != peer);
            next.revision += 1;
            let notice = Removal::new(device, group, peer, next.revision)?;
            g.signed = Signed::create(device, next)?;
            let address = s.known.get(&peer).copied();
            self.inner.store.remember_removal(&card, &notice)?;
            self.inner.set_group(&mut s, g, false)?;
            s.outbound
                .retain(|_, o| o.target.as_ref().is_none_or(|p| p.id != peer));
            (card, notice, address)
        };
        if let Some(addr) = address {
            let _ = transport::call(
                &self.inner,
                &card,
                addr,
                false,
                Request::Removed { proof: notice },
            )
            .await;
        }
        Ok(())
    }

    pub fn client(&self, group: Uuid, peer: Uuid) -> Result<Client> {
        let s = self.inner.lock();
        let g = s.active_group(group)?;
        let card = g.member(peer).cloned().ok_or_eyre("not a group member")?;
        let live = s
            .online
            .get(&peer)
            .filter(|l| l.seen.elapsed() < ONLINE)
            .ok_or_eyre("peer is offline")?;
        let repo = live.pulse.repository.ok_or_eyre("repository is hidden")?;
        Ok(Client::for_member(Access::new(
            &self.inner,
            group,
            card,
            live.addr,
            repo,
        )))
    }

    pub fn probe(&self, address: SocketAddrV4) -> Result<()> {
        let mut s = self.inner.lock();
        let binding = s
            .binding()
            .ok_or_eyre("enable discovery or choose a group first")?;
        let adapter = network::resolve(&binding)?;
        ensure!(
            adapter.permits(*address.ip()) && address.port() > 0 && Some(address) != s.listening,
            "address outside selected LAN"
        );
        ensure!(s.probes.len() < 8, "too many requests");
        s.probes.push(address);
        Ok(())
    }
}
