//! TLS 1.3. All membership and data operations check the exact certificate
//! from the owner's signed roster. Bootstrap requests can only deliver an
//! invitation, request approval, or relay a verifiable signed change.
use eyre::{OptionExt, Result, ensure, eyre};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, ServerName},
    server::WebPkiClientVerifier,
};
use std::{net::SocketAddrV4, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpSocket, TcpStream},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};
use uuid::Uuid;

use super::super::{Query, Reply, TLS_NAME, TRANSFER_TIMEOUT, receive, send, server};
use super::{Card, Live, ONLINE, Pulse, Request, Response, Session, Shared};
use crate::{MAX_DOCUMENT, ProfileSummary};

const CONTROL: Duration = Duration::from_secs(8);
const MAX_CONTROL: usize = 256 * 1024;

pub(in crate::peer) struct Access {
    inner: Arc<Shared>,
    group: Uuid,
    member: Card,
    address: SocketAddrV4,
    pub(in crate::peer) repository: Uuid,
    generation: u64,
}

impl Access {
    pub(super) fn new(
        inner: &Arc<Shared>,
        group: Uuid,
        member: Card,
        address: SocketAddrV4,
        repository: Uuid,
    ) -> Self {
        Self {
            inner: inner.clone(),
            group,
            member,
            address,
            repository,
            generation: *inner.access.borrow(),
        }
    }

    pub(in crate::peer) fn check(&self) -> Result<()> {
        let s = self.inner.lock();
        let g = s.active_group(self.group)?;
        ensure!(
            self.generation == *self.inner.access.borrow()
                && g.member(self.member.id) == Some(&self.member),
            "membership changed"
        );
        ensure!(
            s.online.get(&self.member.id).is_some_and(
                |p| p.seen.elapsed() < ONLINE && p.pulse.repository == Some(self.repository)
            ),
            "peer offline or repository hidden"
        );
        Ok(())
    }

    pub(in crate::peer) async fn request(
        &self,
        query: Query,
    ) -> Result<(Reply, TlsStream<TcpStream>)> {
        self.check()?;
        let req = Request::Read {
            group: self.group,
            peer: self.inner.device.card.id,
            repository: self.repository,
            query,
        };
        let (response, stream) =
            exchange(&self.inner, &self.member, self.address, true, req).await?;
        self.check()?;
        match response {
            Response::Data(data) => Ok((data, stream)),
            _ => Err(eyre!("repository is hidden or access was revoked")),
        }
    }
}

async fn exchange(
    shared: &Arc<Shared>,
    card: &Card,
    addr: SocketAddrV4,
    mutual: bool,
    request: Request,
) -> Result<(Response, TlsStream<TcpStream>)> {
    let source = shared
        .lock()
        .listening
        .ok_or_eyre("local network adapter unavailable")?;
    let mut roots = RootCertStore::empty();
    roots.add(card.certificate()?)?;
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots);
    let config = if mutual {
        config.with_client_auth_cert(
            vec![shared.device.card.certificate()?],
            shared.device.private_key(),
        )?
    } else {
        config.with_no_client_auth()
    };
    let tls = TlsConnector::from(Arc::new(config));
    timeout(CONTROL, async {
        let socket = TcpSocket::new_v4()?;
        socket.bind(SocketAddrV4::new(*source.ip(), 0).into())?;
        let tcp = socket.connect(addr.into()).await?;
        let mut stream = tls.connect(ServerName::try_from(TLS_NAME)?, tcp).await?;
        ensure!(
            card.matches_cert(
                stream
                    .get_ref()
                    .1
                    .peer_certificates()
                    .and_then(|list| list.first())
            ),
            "server device mismatch"
        );
        send(&mut stream, &request).await?;
        let response = receive(&mut stream, MAX_DOCUMENT + 1024).await?;
        Ok::<_, eyre::Report>((response, stream))
    })
    .await?
}

pub(super) async fn call(
    shared: &Arc<Shared>,
    card: &Card,
    addr: SocketAddrV4,
    mutual: bool,
    request: Request,
) -> Result<Response> {
    Ok(exchange(shared, card, addr, mutual, request).await?.0)
}

fn authorize<'a>(
    s: &'a Session,
    group: Uuid,
    peer: Uuid,
    cert: Option<&CertificateDer<'_>>,
) -> Result<&'a super::Group> {
    let g = s.active_group(group)?;
    let member = g.member(peer).ok_or_eyre("peer not in active group")?;
    ensure!(member.matches_cert(cert), "client certificate mismatch");
    Ok(g)
}

fn summaries(conn: &rusqlite::Connection) -> Result<Vec<ProfileSummary>> {
    let mut stmt =
        conn.prepare("SELECT uuid,head,game,name,mod_count FROM profiles ORDER BY uuid")?;
    let rows = stmt.query_map([], |r| {
        Ok(ProfileSummary {
            profile_uuid: r.get(0)?,
            revision: r.get(1)?,
            game: r.get(2)?,
            name: r.get(3)?,
            mod_count: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn respond(
    shared: &Shared,
    mut addr: SocketAddrV4,
    cert: Option<&CertificateDer<'_>>,
    req: Request,
) -> Result<(Response, Option<server::Transfer>)> {
    let reply = match req {
        Request::Invite { ticket } => {
            shared.receive_invite(ticket, Some(addr))?;
            Response::Ok
        }
        Request::Apply {
            id,
            applicant,
            port,
        } => {
            addr.set_port(port);
            shared.apply(id, applicant, addr)?
        }
        Request::Claim { id, peer, port } => {
            addr.set_port(port);
            shared.grant(id, peer, addr, cert)?
        }
        Request::Decline { id, peer } => {
            shared.decline(id, peer, cert)?;
            Response::Ok
        }
        Request::Roster { signed } => {
            shared.apply_roster(&mut shared.lock(), signed)?;
            Response::Ok
        }
        Request::Removed { proof } => {
            shared.apply_removal(&mut shared.lock(), proof)?;
            Response::Ok
        }
        Request::Status {
            group,
            peer,
            version,
            port,
            updates,
        } => {
            ensure!(port != 0, "invalid service port");
            let mut s = shared.lock();
            let g = authorize(&s, group, peer, cert)?;
            let roster = (version < g.version()).then(|| g.signed.clone());
            let (version, visible) = (g.version(), g.visible);
            addr.set_port(port);
            shared.remember(&mut s, peer, addr);
            drop(s);

            // The archive store is append-only. A small change indicator also
            // refreshes open mod lists when a ZIP is published without a new profile.
            let (published_releases, profiles) = if visible {
                let conn = shared.repo.connection()?;
                let count = conn.query_row("SELECT COUNT(*) FROM versions", [], |row| {
                    row.get::<_, u64>(0)
                })?;
                (
                    Some(count),
                    if updates {
                        summaries(&conn)?
                    } else {
                        Vec::new()
                    },
                )
            } else {
                (None, Vec::new())
            };
            let pulse = Pulse {
                group,
                peer: shared.device.card.id,
                version,
                repository: visible.then_some(shared.repo.id()),
                published_releases,
                profiles,
            };
            Response::Online { pulse, roster }
        }
        Request::Read {
            group,
            peer,
            repository,
            query,
        } => {
            {
                let s = shared.lock();
                let g = authorize(&s, group, peer, cert)?;
                ensure!(
                    g.visible && repository == shared.repo.id(),
                    "repository hidden"
                );
            }
            let (response, file) = server::answer(&shared.repo, query)?;
            return Ok((Response::Data(response), file));
        }
    };
    Ok((reply, None))
}

pub(super) async fn serve(
    shared: Arc<Shared>,
    socket: TcpStream,
    addr: SocketAddrV4,
) -> Result<()> {
    let roots = shared.roots(&shared.lock())?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .allow_unauthenticated()
        .build()?;
    let tls = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![shared.device.card.certificate()?],
            shared.device.private_key(),
        )?;
    let (mut stream, req) = timeout(CONTROL, async {
        let mut stream = TlsAcceptor::from(Arc::new(tls)).accept(socket).await?;
        let req: Request = receive(&mut stream, MAX_CONTROL).await?;
        Ok::<_, eyre::Report>((stream, req))
    })
    .await??;
    let cancel_on_change = matches!(req, Request::Read { .. } | Request::Status { .. });
    let mut changed = shared.access.subscribe();
    let cert = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|list| list.first())
        .cloned();
    let (response, file) =
        tokio::task::spawn_blocking(move || respond(&shared, addr, cert.as_ref(), req))
            .await?
            .unwrap_or((Response::Denied, None));
    let transfer = async {
        send(&mut stream, &response).await?;
        if let Some(transfer) = file {
            transfer.write(&mut stream).await?;
        }
        stream.shutdown().await?;
        Ok::<_, eyre::Report>(())
    };
    tokio::select! {
        biased;
        _=changed.changed(),if cancel_on_change=>Err(eyre!("group or visibility changed")),
        result=timeout(TRANSFER_TIMEOUT,transfer)=>result?,
    }
}

/// A newly admitted peer may be the only online holder of a newer roster.
/// Send it only to a server whose pinned certificate the owner authorized.
pub(super) async fn sync(
    shared: &Arc<Shared>,
    peer: Uuid,
    addr: SocketAddrV4,
    hint: Option<u64>,
) -> Result<()> {
    let (g, port) = {
        let s = shared.lock();
        let g = s.group().ok_or_eyre("inactive")?.clone();
        let port = s.listening.ok_or_eyre("listener unavailable")?.port();
        (g, port)
    };
    let Some(card) = g.member(peer) else {
        if g.owner.id == shared.device.card.id
            && let Some((card, proof)) = shared.store.removal(g.id(), peer)?
        {
            call(shared, &card, addr, false, Request::Removed { proof }).await?;
        }
        return Ok(());
    };
    if hint.is_none_or(|v| v < g.version()) {
        let _ = call(
            shared,
            card,
            addr,
            false,
            Request::Roster {
                signed: g.signed.clone(),
            },
        )
        .await?;
    }
    let req = Request::Status {
        group: g.id(),
        peer: shared.device.card.id,
        version: g.version(),
        port,
        updates: g.check_updates,
    };
    let Response::Online { pulse, roster } = call(shared, card, addr, true, req).await? else {
        return Err(eyre!("inactive peer"));
    };
    ensure!(
        pulse.group == g.id() && pulse.peer == peer && pulse.repository != Some(shared.repo.id()),
        "unexpected peer"
    );
    let mut s = shared.lock();
    ensure!(
        s.active_group(g.id())?.member(peer) == Some(card),
        "membership changed"
    );
    if let Some(signed) = roster {
        shared.apply_roster(&mut s, signed)?;
    }
    ensure!(
        s.active_group(g.id())?.version() == pulse.version
            && s.group().and_then(|g| g.member(peer)) == Some(card),
        "stale member"
    );
    shared.remember(&mut s, peer, addr);
    s.online.insert(
        peer,
        Live {
            addr,
            seen: std::time::Instant::now(),
            pulse,
        },
    );
    Ok(())
}
