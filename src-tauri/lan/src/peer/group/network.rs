//! Discovery is a hint, never a permission check. Broadcast only on the chosen
//! IPv4 subnet. Manual probes go to a single explicit address, never an IP range.
use super::{Adapter, Binding, Candidate, Card, MAX_PENDING, Shared, VERSION, now, transport};
use eyre::{Result, ensure, eyre};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, UdpSocket},
    task::JoinSet,
    time::{MissedTickBehavior, interval},
};
use uuid::Uuid;

const DISCOVERY_PORT: u16 = 37422;
const BEACON_LIMIT: usize = 1600;
const MARKER: &[u8] = b"GALE-LAN/2 ";
const PERIOD: Duration = Duration::from_secs(4);

pub fn adapters() -> Result<Vec<Adapter>> {
    let mut list = Vec::new();
    for interface in if_addrs::get_if_addrs()? {
        let if_addrs::IfAddr::V4(v) = &interface.addr else {
            continue;
        };
        if !v.ip.is_loopback() && !interface.is_oper_up() {
            continue;
        }
        if !allowed(v.ip) {
            continue;
        }
        #[cfg(windows)]
        let id = interface.adapter_name.clone();
        #[cfg(not(windows))]
        let id = interface.name.clone();
        list.push(Adapter {
            ip: v.ip,
            name: interface.name,
            adapter: id,
            mask: v.netmask,
            broadcast: v.broadcast,
        });
    }
    if !list.iter().any(|a| a.ip == Ipv4Addr::LOCALHOST) {
        list.push(localhost());
    }
    list.sort_by_key(|a| (a.ip.is_loopback(), a.ip.octets()[0] != 26, a.ip));
    Ok(list)
}

fn localhost() -> Adapter {
    Adapter {
        ip: Ipv4Addr::LOCALHOST,
        name: "Loopback".into(),
        adapter: String::new(),
        mask: Ipv4Addr::new(255, 0, 0, 0),
        broadcast: None,
    }
}

fn allowed(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.octets()[0] == 26
}

pub(super) fn resolve(b: &Binding) -> Result<Adapter> {
    ensure!(allowed(b.ip), "select a private LAN address");
    if b.ip == Ipv4Addr::LOCALHOST {
        return Ok(localhost());
    }
    let list = adapters()?;
    let same = |a: &&Adapter| b.adapter.is_empty() || b.adapter == a.adapter;
    list.iter()
        .find(|a| a.ip == b.ip && same(a))
        .or_else(|| {
            list.iter()
                .find(|a| !b.adapter.is_empty() && same(a) && !a.ip.is_loopback())
        })
        .cloned()
        .ok_or_else(|| eyre!("selected network adapter unavailable"))
}

impl Adapter {
    pub(super) fn permits(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::from(self.mask);
        allowed(ip)
            && mask != 0
            && (u32::from(ip) & mask) == (u32::from(self.ip) & mask)
            && ip.is_loopback() == self.ip.is_loopback()
            && Some(ip) != self.broadcast
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Beacon {
    protocol: u16,
    id: Uuid,
    group: Option<Uuid>,
    revision: Option<u64>,
    looking: Option<Card>,
    reply: bool,
}

fn packet(state: &Shared, reply: bool) -> Result<Vec<u8>> {
    let s = state.lock();
    let data = Beacon {
        protocol: VERSION,
        id: state.device.card.id,
        group: s.active,
        revision: s.group().map(|g| g.version()),
        looking: s
            .looking
            .as_ref()
            .is_some_and(|(_, until)| *until > now())
            .then(|| state.device.card.clone()),
        reply,
    };
    let mut bytes = MARKER.to_vec();
    serde_json::to_writer(&mut bytes, &data)?;
    ensure!(bytes.len() <= BEACON_LIMIT, "device announcement too large");
    Ok(bytes)
}

fn udp_listener() -> Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.set_nonblocking(true)?;
    sock.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).into())?;
    Ok(UdpSocket::from_std(sock.into())?)
}

struct Runtime {
    tcp: TcpListener,
    udp: UdpSocket,
    discovery: Option<UdpSocket>,
    adapter: Adapter,
    address: SocketAddrV4,
    requested: Binding,
    incoming: JoinSet<()>,
    outgoing: JoinSet<()>,
    recently: HashMap<Uuid, Instant>,
    replied: HashMap<SocketAddrV4, Instant>,
}

impl Runtime {
    async fn start(binding: Binding) -> Result<Self> {
        let adapter = resolve(&binding)?;
        let tcp = TcpListener::bind(SocketAddrV4::new(adapter.ip, binding.port)).await?;
        let SocketAddr::V4(address) = tcp.local_addr()? else {
            return Err(eyre!("expected IPv4"));
        };
        let udp = UdpSocket::bind(address).await?;
        udp.set_broadcast(true)?;
        let discovery = if adapter.ip.is_loopback() {
            None
        } else {
            udp_listener().ok()
        };
        Ok(Self {
            tcp,
            udp,
            discovery,
            adapter,
            address,
            requested: binding,
            incoming: JoinSet::new(),
            outgoing: JoinSet::new(),
            recently: HashMap::new(),
            replied: HashMap::new(),
        })
    }

    fn ping(&mut self, shared: &Arc<Shared>, peer: Uuid, addr: SocketAddrV4, hint: Option<u64>) {
        if !self.adapter.permits(*addr.ip()) || addr == self.address || self.outgoing.len() >= 24 {
            return;
        }
        if self
            .recently
            .get(&peer)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.recently.insert(peer, Instant::now());
        let this = shared.clone();
        self.outgoing.spawn(async move {
            let _ = transport::sync(&this, peer, addr, hint).await;
        });
    }

    async fn announce(&mut self, shared: &Arc<Shared>, regular: bool) {
        let (known, probes, pending) = {
            let mut s = shared.lock();
            let pending = s
                .inbound
                .iter()
                .find_map(|(id, i)| i.settings.is_some().then_some(*id));
            (s.known.clone(), std::mem::take(&mut s.probes), pending)
        };
        let Ok(bytes) = packet(shared, true) else {
            return;
        };
        for dest in probes {
            if self.adapter.permits(*dest.ip()) {
                let _ = self.udp.send_to(&bytes, dest).await;
            }
        }
        if !regular {
            return;
        }
        if let Some(id) = pending
            && self.outgoing.len() < 24
        {
            let this = shared.clone();
            self.outgoing.spawn(async move {
                let _ = Shared::claim(&this, id).await;
            });
        }
        self.recently.retain(|_, t| t.elapsed() < PERIOD);
        self.replied.retain(|_, t| t.elapsed() < PERIOD);
        let public_presence = {
            let s = shared.lock();
            s.active.is_some() || s.looking.is_some()
        };
        if public_presence
            && !self.adapter.ip.is_loopback()
            && let Some(ip) = self.adapter.broadcast
        {
            let _ = self
                .udp
                .send_to(&bytes, SocketAddrV4::new(ip, DISCOVERY_PORT))
                .await;
        }
        for (id, addr) in known {
            if !self.adapter.permits(*addr.ip()) {
                continue;
            }
            let last = shared.lock().online.get(&id).map(|p| p.pulse.version);
            self.ping(shared, id, addr, last);
        }
    }

    async fn receive(&mut self, shared: &Arc<Shared>, data: &[u8], addr: SocketAddrV4) {
        if !self.adapter.permits(*addr.ip())
            || addr == self.address
            || data.len() > BEACON_LIMIT
            || addr.port() == 0
        {
            return;
        }
        let Some(json) = data.strip_prefix(MARKER) else {
            return;
        };
        let Ok(b) = serde_json::from_slice::<Beacon>(json) else {
            return;
        };
        if b.protocol != VERSION || b.id.is_nil() || b.id == shared.device.card.id {
            return;
        }
        let (reply, contact) = {
            let mut s = shared.lock();
            let same_group = b.group.is_some() && s.active == b.group;
            let interested = s.looking.is_some() || same_group;
            if let Some(card) = b.looking
                && card.id == b.id
                && card.validate().is_ok()
                && s.nearby.len() < MAX_PENDING
                && s.owner(shared.device.card.id)
                    .is_ok_and(|g| g.member(b.id).is_none())
            {
                s.nearby.insert(
                    b.id,
                    Candidate {
                        card,
                        addr,
                        seen: Instant::now(),
                    },
                );
            }
            let known = s
                .group()
                .is_some_and(|g| g.member(b.id).is_some() || g.owner.id == shared.device.card.id);
            (interested && b.reply, same_group && known)
        };
        if reply
            && self.replied.len() < 128
            && self
                .replied
                .get(&addr)
                .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.replied.insert(addr, Instant::now());
            if let Ok(bytes) = packet(shared, false) {
                let _ = self.udp.send_to(&bytes, addr).await;
            }
        }
        if contact {
            self.ping(shared, b.id, addr, b.revision);
        }
    }

    async fn run(&mut self, shared: &Arc<Shared>) {
        let mut tick = interval(Duration::from_millis(350));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut announcement = None;
        let mut next_interface_check = Instant::now() + Duration::from_secs(10);
        let mut buf = [0u8; BEACON_LIMIT + 1];
        let mut broadcast = [0u8; BEACON_LIMIT + 1];
        loop {
            tokio::select! {
                _=tick.tick()=>{
                    let (binding,look,probes)={
                        let mut s=shared.lock();s.clean();
                        (s.binding(),s.looking.is_some(),!s.probes.is_empty())
                    };
                    if binding.as_ref()!=Some(&self.requested){return;}
                    if Instant::now()>=next_interface_check {
                        if !resolve(&self.requested).is_ok_and(|a|a.ip==self.adapter.ip){return;}
                        next_interface_check=Instant::now()+Duration::from_secs(10);
                    }
                    let regular=announcement.is_none_or(|(t,prev):(Instant,bool)|prev!=look || t.elapsed()>=PERIOD);
                    if regular || probes{self.announce(shared,regular).await;}
                    if regular{announcement=Some((Instant::now(),look));}
                }
                Some(_)=self.incoming.join_next(),if !self.incoming.is_empty()=>{}
                Some(_)=self.outgoing.join_next(),if !self.outgoing.is_empty()=>{}
                result=self.tcp.accept(),if self.incoming.len()<16=>{
                    if let Ok((socket,SocketAddr::V4(addr)))=result && self.adapter.permits(*addr.ip()){
                        let state=shared.clone();
                        self.incoming.spawn(async move{let _=transport::serve(state,socket,addr).await;});
                    }
                }
                r=self.udp.recv_from(&mut buf)=>{
                    if let Ok((n,SocketAddr::V4(addr)))=r {self.receive(shared,&buf[..n],addr).await;}
                }
                r=async{self.discovery.as_ref().unwrap().recv_from(&mut broadcast).await}, if self.discovery.is_some()=>{
                    if let Ok((n,SocketAddr::V4(addr)))=r {self.receive(shared,&broadcast[..n],addr).await;}
                }
            }
        }
    }
}

pub(super) async fn run(shared: Arc<Shared>) {
    loop {
        let binding = {
            let mut s = shared.lock();
            s.clean();
            s.binding()
        };
        if let Some(b) = binding {
            match Runtime::start(b.clone()).await {
                Ok(mut runtime) => {
                    {
                        let mut s = shared.lock();
                        if s.binding().as_ref() != Some(&b) {
                            continue;
                        }
                        s.listening = Some(runtime.address);
                        s.error =
                            if !runtime.adapter.ip.is_loopback() && runtime.discovery.is_none() {
                                Some("manualOnly".into())
                            } else {
                                None
                            };
                    }
                    runtime.run(&shared).await;
                    let mut state = shared.lock();
                    state.listening = None;
                    state.online.clear();
                    shared.invalidate();
                }
                Err(error) => {
                    shared.lock().error = Some(error.to_string());
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        } else {
            shared.lock().error = None;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}
