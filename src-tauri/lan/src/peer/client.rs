use std::sync::Arc;

use base64::{Engine, prelude::BASE64_STANDARD};
use eyre::{Context, Result, bail, ensure};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName},
};
use tokio::{
    io::{self, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    task::spawn_blocking,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use uuid::Uuid;

use super::{
    CONTROL_TIMEOUT, Invitation, Query, Reply, Request, TLS_NAME, TRANSFER_TIMEOUT, check_address,
    receive, send,
};
use crate::{Catalog, MAX_DOCUMENT, Manifest, PROTOCOL, Package, Plan, Repository};

pub struct Client {
    repository_uuid: Uuid,
    route: Route,
}

enum Route {
    Legacy(Invitation, TlsConnector),
    Member(super::group::Access),
}

impl Client {
    pub fn new(invite: Invitation) -> Result<Self> {
        check_address(invite.address)?;
        ensure!(
            invite.address.port() != 0
                && invite.schema_version == PROTOCOL
                && !invite.repository_uuid.is_nil()
                && !invite.token.is_nil()
                && invite.certificate.len() <= 8192,
            "invalid invitation"
        );
        let der = CertificateDer::from(BASE64_STANDARD.decode(&invite.certificate)?);
        // No system roots or disabled certificate checks: the sole trust anchor
        // is the ephemeral certificate in the invitation from the selected peer.
        let mut roots = RootCertStore::empty();
        roots.add(der)?;
        let provider = rustls::crypto::ring::default_provider();
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            repository_uuid: invite.repository_uuid,
            route: Route::Legacy(invite, TlsConnector::from(Arc::new(config))),
        })
    }

    pub(super) fn for_member(access: super::group::Access) -> Self {
        Self {
            repository_uuid: access.repository,
            route: Route::Member(access),
        }
    }

    fn ensure_active(&self) -> Result<()> {
        if let Route::Member(access) = &self.route {
            access.check()?;
        }
        Ok(())
    }

    async fn request(&self, query: Query) -> Result<(Reply, TlsStream<TcpStream>)> {
        let (invite, tls) = match &self.route {
            Route::Member(access) => return access.request(query).await,
            Route::Legacy(invite, tls) => (invite, tls),
        };
        timeout(CONTROL_TIMEOUT, async {
            let socket = TcpStream::connect(invite.address)
                .await
                .wrap_err("connecting to LAN repository")?;
            let mut stream = tls
                .connect(ServerName::try_from(TLS_NAME)?, socket)
                .await
                .wrap_err("checking LAN certificate")?;
            let req = Request {
                schema_version: PROTOCOL,
                repository_uuid: self.repository_uuid,
                token: invite.token,
                query,
            };
            send(&mut stream, &req).await?;
            let response = receive(&mut stream, MAX_DOCUMENT + 1024).await?;
            match response {
                Reply::Denied => {
                    bail!("invitation rejected");
                }
                Reply::Unavailable => {
                    bail!("item is missing or unavailable on this peer");
                }
                _ => Ok((response, stream)),
            }
        })
        .await
        .wrap_err("LAN request timed out")?
    }

    pub async fn catalog(&self) -> Result<Catalog> {
        let (Reply::Catalog(catalog), _) = self.request(Query::Catalog).await? else {
            return Err(eyre::eyre!("expected catalog"));
        };
        catalog.validate(self.repository_uuid)?;
        Ok(catalog)
    }

    pub async fn profile(&self, profile_uuid: Uuid, revision: Option<u64>) -> Result<Manifest> {
        let (Reply::Profile(manifest), _) = self
            .request(Query::Profile {
                profile_uuid,
                revision,
            })
            .await?
        else {
            return Err(eyre::eyre!("expected profile"));
        };
        manifest.validate(self.repository_uuid, profile_uuid)?;
        ensure!(
            revision.is_none_or(|r| r == manifest.revision),
            "requested revision was not returned"
        );
        Ok(manifest)
    }

    pub async fn package(&self, version_uuid: Uuid) -> Result<Package> {
        let (Reply::Package(p), _) = self.request(Query::Package { version_uuid }).await? else {
            return Err(eyre::eyre!("expected package"));
        };
        p.validate(self.repository_uuid)?;
        ensure!(p.version_uuid == version_uuid, "incorrect package version");
        Ok(p)
    }

    pub async fn fetch(&self, local: &Repository, package: &Package) -> Result<()> {
        self.ensure_active()?;
        package.validate(self.repository_uuid)?;
        let (repo, p) = (local.clone(), package.clone());
        if spawn_blocking(move || repo.has_archive(&p)).await?? {
            return Ok(());
        }
        let (Reply::Archive(meta), mut stream) = self
            .request(Query::Archive {
                version_uuid: package.version_uuid,
            })
            .await?
        else {
            return Err(eyre::eyre!("expected ZIP"));
        };
        ensure!(
            meta == *package,
            "archive metadata differs from approved package"
        );
        let temp = local.temporary()?;
        let mut file = tokio::fs::File::from_std(temp.reopen()?);
        let received = timeout(TRANSFER_TIMEOUT, async {
            let total = io::copy(&mut (&mut stream).take(package.file_size), &mut file).await?;
            file.flush().await?;
            Ok::<_, eyre::Report>(total)
        })
        .await
        .wrap_err("LAN transfer timed out")??;
        drop(file);
        self.ensure_active()?;
        ensure!(received == package.file_size, "incomplete ZIP");
        let (repo, p) = (local.clone(), package.clone());
        spawn_blocking(move || repo.accept_download(temp, &p)).await?
    }

    async fn fetch_configs(&self, local: &Repository, plan: &Plan) -> Result<()> {
        let manifest = &plan.manifest;
        let mut remaining = plan.config_downloads.as_slice();
        while !remaining.is_empty() {
            self.ensure_active()?;
            let mut indices = Vec::new();
            let mut total = 0;
            for file in remaining.iter().take(crate::configs::MAX_BATCH) {
                if total + file.file_size > crate::MAX_CONFIG_BYTES {
                    break;
                }
                let index = manifest
                    .configs
                    .iter()
                    .position(|item| item == file)
                    .ok_or_else(|| eyre::eyre!("unreviewed config"))?;
                indices.push(u16::try_from(index)?);
                total += file.file_size;
            }
            ensure!(!indices.is_empty(), "invalid config batch");
            let (batch, rest) = remaining.split_at(indices.len());
            remaining = rest;
            let (Reply::Configs { size }, mut stream) = self
                .request(Query::Configs {
                    profile_uuid: manifest.profile_uuid,
                    revision: manifest.revision,
                    indices,
                })
                .await?
            else {
                bail!("expected configuration data");
            };
            ensure!(size == total, "unexpected size for config download");
            let mut bytes = vec![0; usize::try_from(total)?];
            timeout(TRANSFER_TIMEOUT, stream.read_exact(&mut bytes))
                .await
                .wrap_err("config transfer timed out")??;
            self.ensure_active()?;
            let files = batch.to_vec();
            let repo = local.clone();
            spawn_blocking(move || {
                let mut data = bytes.as_slice();
                for file in files {
                    let (chunk, tail) = data.split_at(file.file_size as usize);
                    repo.cache_config(&file, chunk)?;
                    data = tail;
                }
                Ok::<_, eyre::Report>(())
            })
            .await??;
        }
        Ok(())
    }

    pub async fn preview(&self, local: &Repository, id: Uuid) -> Result<Plan> {
        let manifest = self.profile(id, None).await?;
        let repo = local.clone();
        spawn_blocking(move || repo.plan(manifest)).await?
    }

    /// The caller must pass the reviewed manifest. Don't silently download a
    /// different set if a new revision was published while the user was reading.
    pub async fn pull(&self, local: &Repository, reviewed: &Manifest) -> Result<Plan> {
        reviewed.validate(self.repository_uuid, reviewed.profile_uuid)?;
        let plan = self.preview(local, reviewed.profile_uuid).await?;
        ensure!(
            plan.manifest == *reviewed,
            "profile changed, review the new revision first"
        );
        for package in &plan.downloads {
            self.fetch(local, package).await?;
        }
        self.fetch_configs(local, &plan).await?;
        self.ensure_active()?;
        let (repo, snapshot) = (local.clone(), plan.manifest.clone());
        spawn_blocking(move || repo.commit_subscription(&snapshot)).await??;
        Ok(plan)
    }
}
