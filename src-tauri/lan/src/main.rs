//! Diagnostic CLI for the same repository operations used by desktop Gale.
#![forbid(unsafe_code)]
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};

use clap::{Args, Parser, Subcommand};
use eyre::{Context, Result, ensure, eyre};
use gale_lan::{
    Draft, MAX_DOCUMENT, Manifest, Repository, Update,
    peer::{Client, Invitation, Share},
};
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Dedicated LAN data directory, never a game or BepInEx folder.
    #[arg(long)]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Edit {
    /// Update an existing publication. Omit for a new independent UUID.
    #[arg(long, requires = "expected_revision")]
    profile_uuid: Option<Uuid>,
    #[arg(long, requires = "profile_uuid")]
    expected_revision: Option<u64>,
}

impl Edit {
    fn update(self) -> Option<Update> {
        self.profile_uuid
            .zip(self.expected_revision)
            .map(|(profile_uuid, expected_revision)| Update {
                profile_uuid,
                expected_revision,
            })
    }
}

#[derive(Args)]
struct Peer {
    /// Invitation file received privately from the owner.
    #[arg(long)]
    invite: PathBuf,
}

impl Peer {
    fn client(&self) -> Result<Client> {
        let invite: Invitation = read_json(&self.invite, 16 * 1024)?;
        Client::new(invite)
    }
}

#[derive(Subcommand)]
enum Command {
    /// Print the local catalog of published packages and profiles.
    List,
    /// Publish an original, manifest-bearing mod ZIP.
    PublishMod {
        zip: PathBuf,
        #[arg(long, default_value = "lethal-company")]
        game: String,
    },
    /// Publish or update a profile from a reviewed JSON draft.
    PublishProfile {
        draft: PathBuf,
        #[command(flatten)]
        edit: Edit,
    },
    /// Read one Gale profile and save its resolved draft. No publication.
    DraftGale {
        #[arg(long)]
        database: PathBuf,
        #[arg(long, default_value = "lethal-company")]
        game: String,
        #[arg(long)]
        profile: String,
        /// Disambiguate rebuilds with the same version. Repeat as needed.
        #[arg(long, value_name = "NAME=VERSION_UUID")]
        pin: Vec<String>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Read a local publication, optionally at a previous revision.
    Show {
        profile: Uuid,
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Share all explicitly published items until Ctrl+C. Creates a fresh private invitation.
    Serve {
        #[arg(long, default_value = "127.0.0.1:0")]
        bind: SocketAddr,
        #[arg(long)]
        invite: PathBuf,
    },
    /// Browse a peer's public catalog over the invited connection.
    Browse {
        #[command(flatten)]
        peer: Peer,
    },
    /// Download a single verified ZIP to the local content store.
    FetchMod {
        #[command(flatten)]
        peer: Peer,
        version: Uuid,
    },
    /// Preview changes and optionally save the exact manifest for pull.
    Preview {
        #[command(flatten)]
        peer: Peer,
        profile: Uuid,
        #[arg(long)]
        save: Option<PathBuf>,
    },
    /// Download missing ZIPs and configs for the reviewed revision without installing them.
    Pull {
        #[command(flatten)]
        peer: Peer,
        #[arg(long)]
        reviewed: PathBuf,
    },
    /// Print the last fully downloaded snapshots. These are private.
    Subscriptions,
}

fn read_json<T: DeserializeOwned>(path: &Path, limit: usize) -> Result<T> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "JSON file exceeds limit");
    Ok(serde_json::from_slice(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )?)
}

fn save_json(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .wrap_err_with(|| format!("choose a new output file: {}", path.display()))?;
    file.write_all(&serde_json::to_vec_pretty(data)?)?;
    file.sync_all()?;
    Ok(())
}

fn show(value: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let repo = Repository::open(cli.root)?;
    match cli.command {
        Command::List => show(&repo.catalog()?),
        Command::PublishMod { zip, game } => show(&repo.publish_zip(&game, zip)?),
        Command::PublishProfile { draft, edit } => {
            let draft: Draft = read_json(&draft, MAX_DOCUMENT)?;
            show(&repo.publish_profile(draft, edit.update())?)
        }
        Command::DraftGale {
            database,
            game,
            profile,
            pin,
            out,
        } => {
            let mut pins = BTreeMap::new();
            for item in pin {
                let (name, id) = item
                    .split_once('=')
                    .ok_or_else(|| eyre!("expected NAME=VERSION_UUID"))?;
                ensure!(
                    pins.insert(name.to_owned(), id.parse()?).is_none(),
                    "duplicate pin"
                );
            }
            let draft = repo.read_gale_profile(&database, game, profile, pins)?;
            save_json(&out, &draft)?;
            show(&draft)
        }
        Command::Show { profile, revision } => show(&repo.profile(profile, revision)?),
        Command::Serve { bind, invite } => {
            let server = Share::start(repo, bind).await?;
            save_json(&invite, server.invitation())?;
            eprintln!(
                "Serving read-only at {}. Keep the invitation private. Ctrl+C to stop.",
                server.invitation().address
            );
            tokio::signal::ctrl_c().await?;
            server.stop().await;
            Ok(())
        }
        Command::Browse { peer } => show(&peer.client()?.catalog().await?),
        Command::FetchMod { peer, version } => {
            let client = peer.client()?;
            let package = client.package(version).await?;
            client.fetch(&repo, &package).await?;
            show(&serde_json::json!({"archive":repo.verified_path(&package)?, "package":package}))
        }
        Command::Preview {
            peer,
            profile,
            save,
        } => {
            let plan = peer.client()?.preview(&repo, profile).await?;
            if let Some(path) = save {
                save_json(&path, &plan.manifest)?;
            }
            show(&plan)
        }
        Command::Pull { peer, reviewed } => {
            let approved: Manifest = read_json(&reviewed, MAX_DOCUMENT)?;
            show(&peer.client()?.pull(&repo, &approved).await?)
        }
        Command::Subscriptions => show(&repo.subscriptions()?),
    }
}
