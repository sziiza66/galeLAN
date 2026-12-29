use super::{
    Binding, EXPIRY, Group, Incoming, JOIN_WINDOW, JoinSettings, MAX_PENDING, Node, Outgoing,
    Request, Response, Session, Shared, Ticket, VERSION,
    identity::{self, Card, Signed, comparison_code},
    network, now, transport,
};
use eyre::{OptionExt, Result, ensure, eyre};
use rustls::pki_types::CertificateDer;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    net::SocketAddrV4,
    path::Path,
    sync::Arc,
};
use uuid::Uuid;

impl Ticket {
    fn check(&self, me: &Card) -> Result<()> {
        ensure!(
            self.schema_version == VERSION && !self.id.is_nil() && !self.group.is_nil(),
            "not a Gale LAN group invitation"
        );
        ensure!(
            self.expires_at > now() && self.expires_at <= now() + EXPIRY + 120,
            "invitation expired or system time incorrect"
        );
        ensure!(
            self.owner.id != me.id && self.target.is_none_or(|id| id == me.id),
            "invitation belongs to another device"
        );
        ensure!(self.address.port() != 0, "invalid invitation address");
        super::super::check_address(self.address.into())?;
        identity::check_name(&self.group_name)?;
        self.owner.validate()
    }
}

impl Node {
    /// Membership discovery uses the chosen adapter only. It stops automatically.
    pub fn look(&self, binding: Option<Binding>) -> Result<()> {
        if let Some(b) = &binding {
            network::resolve(b)?;
        }
        let mut s = self.inner.lock();
        if let Some(b) = binding {
            if let Some(g) = s.group() {
                ensure!(
                    g.binding == b,
                    "use the active group's adapter or pause it first"
                );
            }
            s.looking = Some((b, now() + JOIN_WINDOW));
            s.notice = None;
        } else {
            s.looking = None;
            s.inbound.retain(|_, i| i.settings.is_some());
        }
        Ok(())
    }

    fn issue(&self, peer: Option<(Uuid, &str)>) -> Result<Outgoing> {
        let mut s = self.inner.lock();
        s.clean();
        let owner = &self.inner.device.card;
        let g = s.owner(owner.id)?;
        let address = s.listening.ok_or_eyre("group listener is not ready")?;
        ensure!(
            s.outbound.len() < MAX_PENDING,
            "too many pending invitations"
        );
        let mut out = Outgoing {
            ticket: Ticket {
                schema_version: VERSION,
                id: Uuid::new_v4(),
                group: g.id(),
                group_name: g.signed.roster.name.clone(),
                owner: owner.clone(),
                address,
                target: None,
                expires_at: now() + EXPIRY,
            },
            target: None,
            address: None,
            approved: false,
            joined: false,
        };
        if let Some((id, code)) = peer {
            let target = s
                .nearby
                .get(&id)
                .ok_or_eyre("device no longer discoverable")?;
            ensure!(
                id != owner.id && g.member(id).is_none(),
                "device already in group"
            );
            ensure!(
                comparison_code(g.id(), owner, &target.card) == code,
                "device identity changed"
            );
            ensure!(
                !s.outbound
                    .values()
                    .any(|o| o.target.as_ref().is_some_and(|p| p.id == id)),
                "invitation already sent"
            );
            out.ticket.target = Some(id);
            out.target = Some(target.card.clone());
            out.address = Some(target.addr);
            out.approved = true;
        }
        s.outbound.insert(out.ticket.id, out.clone());
        Ok(out)
    }

    pub async fn invite(&self, peer: Uuid, code: &str) -> Result<()> {
        let out = self.issue(Some((peer, code)))?;
        let id = out.ticket.id;
        let response = transport::call(
            &self.inner,
            out.target.as_ref().unwrap(),
            out.address.unwrap(),
            false,
            Request::Invite { ticket: out.ticket },
        )
        .await;
        if !matches!(response, Ok(Response::Ok)) {
            self.inner.lock().outbound.remove(&id);
            return Err(eyre!(
                "device did not accept the invitation, check discovery mode"
            ));
        }
        Ok(())
    }

    pub fn save_invite(&self, path: &Path) -> Result<()> {
        let out = self.issue(None)?;
        let write = || -> Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(path)?;
            file.write_all(&serde_json::to_vec_pretty(&out.ticket)?)?;
            file.sync_all()?;
            Ok(())
        };
        if let Err(e) = write() {
            self.inner.lock().outbound.remove(&out.ticket.id);
            return Err(e);
        }
        Ok(())
    }

    pub fn load_invite(&self, path: &Path) -> Result<Uuid> {
        let file = File::open(path)?;
        ensure!(
            file.metadata()?.is_file() && file.metadata()?.len() <= 8192,
            "invalid invitation file"
        );
        let t: Ticket = serde_json::from_reader(file.take(8192))
            .map_err(|_| eyre!("expected a Gale LAN group invitation file"))?;
        ensure!(t.target.is_none(), "expected a file invitation");
        let id = t.id;
        self.inner.receive_invite(t, None)?;
        Ok(id)
    }

    pub fn approve(&self, id: Uuid, code: &str) -> Result<()> {
        let mut s = self.inner.lock();
        s.clean();
        let me = &self.inner.device.card;
        let group = s.owner(me.id)?.id();
        let o = s.outbound.get_mut(&id).ok_or_eyre("invitation expired")?;
        let card = o.target.as_ref().ok_or_eyre("no applicant")?;
        ensure!(
            group == o.ticket.group && comparison_code(group, me, card) == code && !o.joined,
            "invalid approval"
        );
        o.approved = true;
        Ok(())
    }

    pub fn cancel(&self, id: Uuid) -> Result<()> {
        let mut s = self.inner.lock();
        s.owner(self.inner.device.card.id)?;
        let ticket = s.outbound.remove(&id).ok_or_eyre("unknown invitation")?;
        if let Some(card) = ticket.target {
            if s.rejected.len() >= MAX_PENDING {
                s.rejected.remove(0);
            }
            // Allow the authenticated claimant to receive a definite rejection,
            // without granting any permissions to the certificate.
            s.rejected.push((card, ticket.ticket.expires_at));
        }
        Ok(())
    }

    pub async fn decline(&self, id: Uuid) -> Result<()> {
        let incoming = self
            .inner
            .lock()
            .inbound
            .remove(&id)
            .ok_or_eyre("unknown invitation")?;
        let t = incoming.ticket;
        if t.target.is_some() || incoming.settings.is_some() {
            let _ = transport::call(
                &self.inner,
                &t.owner,
                t.address,
                true,
                Request::Decline {
                    id,
                    peer: self.inner.device.card.id,
                },
            )
            .await;
        }
        Ok(())
    }

    /// The caller previews the invitation and explicitly chooses repository visibility.
    pub async fn accept(
        &self,
        id: Uuid,
        binding: Binding,
        visible: bool,
        updates: bool,
    ) -> Result<()> {
        let adapter = network::resolve(&binding)?;
        let t = {
            let mut s = self.inner.lock();
            s.clean();
            let t = s
                .inbound
                .get(&id)
                .ok_or_eyre("invitation expired")?
                .ticket
                .clone();
            ensure!(
                adapter.permits(*t.address.ip()),
                "invitation is on another network"
            );
            if let Some(g) = s.group() {
                ensure!(
                    binding == g.binding,
                    "pause the active group to use a different adapter"
                );
            }
            ensure!(
                s.inbound.values().all(|i| i.settings.is_none()),
                "another application is pending"
            );
            s.opening = Some((binding.clone(), now() + 16));
            s.looking = None;
            s.notice = None;
            t
        };
        let port = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Some(addr) = self.inner.lock().listening
                    && *addr.ip() == adapter.ip
                    && (binding.port == 0 || addr.port() == binding.port)
                {
                    return addr.port();
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| eyre!("listener is not ready, check network adapter and port"))?;

        if t.target.is_none() {
            let request = Request::Apply {
                id,
                applicant: self.inner.device.card.clone(),
                port,
            };
            let reply = transport::call(&self.inner, &t.owner, t.address, false, request).await?;
            ensure!(
                matches!(reply, Response::Waiting),
                "file invitation is no longer available"
            );
        }
        {
            let mut s = self.inner.lock();
            let i = s.inbound.get_mut(&id).ok_or_eyre("invitation expired")?;
            i.settings = Some(JoinSettings {
                binding,
                visible,
                updates,
            });
            s.opening = None;
        }
        if t.target.is_some() {
            Shared::claim(&self.inner, id).await?;
        }
        Ok(())
    }
}

impl Shared {
    pub(super) fn receive_invite(
        &self,
        ticket: Ticket,
        source: Option<SocketAddrV4>,
    ) -> Result<()> {
        ticket.check(&self.device.card)?;
        let mut s = self.lock();
        s.clean();
        if let Some(addr) = source {
            ensure!(
                ticket.target == Some(self.device.card.id) && addr.ip() == ticket.address.ip(),
                "invalid invitation target"
            );
            ensure!(s.looking.is_some(), "not in discovery mode");
        }
        ensure!(
            s.inbound.len() < MAX_PENDING && !s.inbound.contains_key(&ticket.id),
            "invitation already received"
        );
        if let Some(g) = s.groups.iter().find(|g| g.id() == ticket.group) {
            ensure!(
                g.owner == ticket.owner && g.owner.id != self.device.card.id,
                "different owner for existing group"
            );
        }
        s.inbound.insert(
            ticket.id,
            Incoming {
                ticket,
                settings: None,
            },
        );
        Ok(())
    }

    pub(super) fn apply(&self, id: Uuid, card: Card, addr: SocketAddrV4) -> Result<Response> {
        let mut s = self.lock();
        s.clean();
        let g = s.owner(self.device.card.id)?;
        let group = g.id();
        let item = s.outbound.get(&id).ok_or_eyre("unknown invitation")?;
        ensure!(
            item.ticket.group == group
                && item.ticket.target.is_none()
                && !item.joined
                && addr.port() != 0,
            "invitation cannot be used"
        );
        ensure!(g.member(card.id).is_none(), "already a member");
        card.validate()?;
        let out = s.outbound.get_mut(&id).unwrap();
        ensure!(
            out.target.as_ref().is_none_or(|c| c == &card),
            "file already claimed"
        );
        out.target = Some(card);
        out.address = Some(addr);
        Ok(Response::Waiting)
    }

    pub(super) fn grant(
        &self,
        id: Uuid,
        peer: Uuid,
        addr: SocketAddrV4,
        cert: Option<&CertificateDer<'_>>,
    ) -> Result<Response> {
        let mut s = self.lock();
        s.clean();
        let mut g = s.owner(self.device.card.id)?.clone();
        let o = s.outbound.get(&id).ok_or_eyre("invalid invitation")?;
        let card = o.target.clone().ok_or_eyre("missing application")?;
        ensure!(
            g.id() == o.ticket.group
                && peer == card.id
                && card.matches_cert(cert)
                && addr.port() != 0,
            "invalid claim"
        );
        if !o.approved {
            return Ok(Response::Waiting);
        }
        if !o.joined {
            ensure!(g.member(peer).is_none(), "already a member");
            let mut roster = g.signed.roster.clone();
            roster.members.push(card.clone());
            roster.revision += 1;
            g.signed = Signed::create(&self.device, roster)?;
            self.set_group(&mut s, g.clone(), false)?;
            s.outbound.get_mut(&id).unwrap().joined = true;
        }
        // A lost response can be retried only by the very same authenticated device.
        ensure!(g.member(peer) == Some(&card), "access revoked");
        self.remember(&mut s, peer, addr);
        Ok(Response::Joined(g.signed))
    }

    pub(super) fn decline(
        &self,
        id: Uuid,
        peer: Uuid,
        cert: Option<&CertificateDer<'_>>,
    ) -> Result<()> {
        let mut s = self.lock();
        let o = s.outbound.get(&id).ok_or_eyre("unknown invitation")?;
        ensure!(
            !o.joined
                && o.target
                    .as_ref()
                    .is_some_and(|c| c.id == peer && c.matches_cert(cert)),
            "invalid rejection"
        );
        s.outbound.remove(&id);
        Ok(())
    }

    pub(super) async fn claim(this: &Arc<Self>, id: Uuid) -> Result<()> {
        let pending = this
            .lock()
            .inbound
            .get(&id)
            .cloned()
            .ok_or_eyre("invitation expired")?;
        let t = pending.ticket;
        let port = this
            .lock()
            .listening
            .ok_or_eyre("listener unavailable")?
            .port();
        let result = transport::call(
            this,
            &t.owner,
            t.address,
            true,
            Request::Claim {
                id,
                peer: this.device.card.id,
                port,
            },
        )
        .await;
        let mut s = this.lock();
        s.clean();
        let Some(settings) = s.inbound.get(&id).and_then(|i| i.settings.clone()) else {
            return Ok(());
        };
        match result {
            Ok(Response::Joined(signed)) => {
                signed.verify(&t.owner)?;
                ensure!(
                    signed.roster.group == t.group
                        && signed.member(this.device.card.id) == Some(&this.device.card),
                    "invalid group admission"
                );
                let g = Group {
                    owner: t.owner.clone(),
                    signed,
                    binding: settings.binding,
                    visible: settings.visible,
                    check_updates: settings.updates,
                };
                this.set_group(&mut s, g, true)?;
                this.remember(&mut s, t.owner.id, t.address);
                s.notice = Some("joined".into());
            }
            Ok(Response::Waiting) => {}
            Ok(_) => {
                s.inbound.remove(&id);
                s.notice = Some("denied".into());
            }
            Err(error) => {
                // Keep a pending request for retries when the owner's adapter is briefly unavailable.
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn roots(&self, s: &Session) -> Result<rustls::RootCertStore> {
        let mut roots = rustls::RootCertStore::empty();
        // Keep the verifier usable when discovery is the only active operation.
        roots.add(self.device.card.certificate()?)?;
        if let Some(g) = s.group() {
            for c in &g.signed.roster.members {
                if c.id != self.device.card.id {
                    roots.add(c.certificate()?)?;
                }
            }
        }
        for out in s
            .outbound
            .values()
            .filter(|o| o.ticket.expires_at > now() && !o.joined)
        {
            if let Some(c) = &out.target {
                roots.add(c.certificate()?)?;
            }
        }
        for (c, expiry) in &s.rejected {
            if *expiry > now() {
                roots.add(c.certificate()?)?;
            }
        }
        Ok(roots)
    }
}
