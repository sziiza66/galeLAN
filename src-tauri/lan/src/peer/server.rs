use std::{fs::File, net::SocketAddr, sync::Arc, time::Duration};

use base64::{Engine, prelude::BASE64_STANDARD};
use eyre::{Result, ensure};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use tokio::{
    io::{self, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

use super::{
    CONTROL_TIMEOUT, Invitation, MAX_QUERY, Query, Reply, Request, TLS_NAME, TRANSFER_TIMEOUT,
    check_address, receive, send,
};
use crate::{PROTOCOL, Repository};

const MAX_CONNECTIONS: usize = 8;

/// The share is alive only as long as its handle is retained by the caller.
pub struct Share {
    invitation: Invitation,
    listener: JoinHandle<()>,
}

impl Share {
    pub async fn start(repo: Repository, bind: SocketAddr) -> Result<Self> {
        check_address(bind)?;
        let key = rcgen::generate_simple_self_signed(vec![TLS_NAME.to_owned()])?;
        let der = key.cert.der().clone();
        let private = PrivatePkcs8KeyDer::from(key.signing_key.serialize_der());
        let provider = rustls::crypto::ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], private.into())?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let server = TcpListener::bind(bind).await?;
        let token = Uuid::new_v4();
        let invitation = Invitation {
            address: server.local_addr()?,
            repository_uuid: repo.id(),
            schema_version: PROTOCOL,
            token,
            certificate: BASE64_STANDARD.encode(der.as_ref()),
        };
        let listener = tokio::spawn(async move {
            let mut workers = JoinSet::new();
            loop {
                tokio::select! {
                    Some(_) = workers.join_next(), if !workers.is_empty()=>{},
                    result=server.accept(), if workers.len()<MAX_CONNECTIONS=>{
                        let Ok((socket,_))=result else {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        };
                        let (tls,repository)=(acceptor.clone(),repo.clone());
                        workers.spawn(async move{
                            // A disconnected or invalid client cannot stop the listener.
                            let _=serve_one(socket,tls,repository,token).await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            invitation,
            listener,
        })
    }

    pub fn invitation(&self) -> &Invitation {
        &self.invitation
    }

    pub async fn stop(mut self) {
        self.listener.abort();
        let _ = (&mut self.listener).await;
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

pub(super) enum Transfer {
    Archive(File, u64),
    Configs(Vec<u8>),
}

impl Transfer {
    pub(super) async fn write(self, stream: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
        match self {
            Self::Archive(file, size) => {
                let mut file = tokio::fs::File::from_std(file).take(size);
                let sent = io::copy(&mut file, stream).await?;
                ensure!(sent == size, "archive changed while streaming");
            }
            Self::Configs(bytes) => stream.write_all(&bytes).await?,
        }
        Ok(())
    }
}

pub(super) fn answer(repo: &Repository, query: Query) -> Result<(Reply, Option<Transfer>)> {
    Ok(match query {
        Query::Catalog => (Reply::Catalog(repo.catalog()?), None),
        Query::Profile {
            profile_uuid,
            revision,
        } => (Reply::Profile(repo.profile(profile_uuid, revision)?), None),
        Query::Package { version_uuid } => (Reply::Package(repo.package(version_uuid)?), None),
        Query::Archive { version_uuid } => {
            let (package, file) = repo.published_file(version_uuid)?;
            let size = package.file_size;
            (Reply::Archive(package), Some(Transfer::Archive(file, size)))
        }
        Query::Configs {
            profile_uuid,
            revision,
            indices,
        } => {
            let bytes = repo.published_configs(profile_uuid, revision, &indices)?;
            (
                Reply::Configs {
                    size: bytes.len() as u64,
                },
                Some(Transfer::Configs(bytes)),
            )
        }
    })
}

async fn serve_one(
    socket: TcpStream,
    acceptor: TlsAcceptor,
    repo: Repository,
    token: Uuid,
) -> Result<()> {
    let (mut stream, request) = timeout(CONTROL_TIMEOUT, async {
        let mut stream = acceptor.accept(socket).await?;
        let request: Request = receive(&mut stream, MAX_QUERY).await?;
        Ok::<_, eyre::Report>((stream, request))
    })
    .await??;
    if request.token != token
        || request.schema_version != PROTOCOL
        || request.repository_uuid != repo.id()
    {
        timeout(CONTROL_TIMEOUT, send(&mut stream, &Reply::Denied)).await??;
        return Ok(());
    }
    let (reply, file) = tokio::task::spawn_blocking(move || answer(&repo, request.query))
        .await?
        .unwrap_or((Reply::Unavailable, None));
    timeout(TRANSFER_TIMEOUT, async {
        send(&mut stream, &reply).await?;
        if let Some(transfer) = file {
            transfer.write(&mut stream).await?;
        }
        stream.shutdown().await?;
        Ok::<_, eyre::Report>(())
    })
    .await??;
    Ok(())
}
