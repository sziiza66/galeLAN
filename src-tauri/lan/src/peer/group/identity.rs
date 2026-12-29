//! Device keys are generated once. Only certificates and public signing keys
//! appear in membership snapshots. The desktop implements Vault with the OS keyring.
use super::super::TLS_NAME;
use super::{MAX_MEMBERS, VERSION};
use base64::{Engine, prelude::BASE64_STANDARD as BASE64};
use eyre::{Result, ensure, eyre};
use ring::{
    rand::SystemRandom,
    signature::{self, Ed25519KeyPair, KeyPair},
};
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;
use zeroize::Zeroizing;

pub trait Vault: Send + Sync {
    fn save(&self, id: Uuid, secret: &[u8]) -> Result<()>;
    fn load(&self, id: Uuid) -> Result<Vec<u8>>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Card {
    pub id: Uuid,
    pub name: String,
    pub cert: String,
    pub verify: String,
}

pub(super) fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.trim() == name
            && name.len() <= 96
            && !name
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "invalid display name"
    );
    Ok(())
}

impl Card {
    pub fn certificate(&self) -> Result<CertificateDer<'static>> {
        ensure!(self.cert.len() <= 2048, "invalid device certificate");
        Ok(CertificateDer::from(BASE64.decode(&self.cert)?))
    }
    pub fn validate(&self) -> Result<()> {
        check_name(&self.name)?;
        ensure!(
            !self.id.is_nil()
                && self.verify.len() == 44
                && BASE64.decode(&self.verify)?.len() == 32,
            "invalid device"
        );
        RootCertStore::empty().add(self.certificate()?)?;
        Ok(())
    }
    pub fn matches_cert(&self, certificate: Option<&CertificateDer<'_>>) -> bool {
        certificate.is_some_and(|cert| {
            self.certificate()
                .is_ok_and(|v| v.as_ref() == cert.as_ref())
        })
    }
    pub fn verify(&self, bytes: &[u8], sig: &str) -> Result<()> {
        ensure!(sig.len() == 88, "invalid signature length");
        signature::UnparsedPublicKey::new(&signature::ED25519, BASE64.decode(&self.verify)?)
            .verify(bytes, &BASE64.decode(sig)?)
            .map_err(|_| eyre!("invalid owner signature"))
    }
}

pub(super) struct Device {
    pub card: Card,
    signing: Ed25519KeyPair,
    tls: PrivateKeyDer<'static>,
}

impl Device {
    pub fn new(name: &str, vault: &dyn Vault) -> Result<Self> {
        check_name(name)?;
        let key = rcgen::generate_simple_self_signed(vec![TLS_NAME.to_owned()])?;
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| eyre!("could not generate signing key"))?;
        let signing =
            Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| eyre!("invalid signing key"))?;
        let id = Uuid::new_v4();
        let card = Card {
            id,
            name: name.into(),
            cert: BASE64.encode(key.cert.der()),
            verify: BASE64.encode(signing.public_key().as_ref()),
        };
        let mut bytes = Zeroizing::new(Vec::new());
        bytes.extend_from_slice(&(pkcs8.as_ref().len() as u16).to_be_bytes());
        bytes.extend_from_slice(pkcs8.as_ref());
        bytes.extend_from_slice(key.signing_key.serialized_der());
        vault.save(id, &bytes)?;
        Self::open(card, vault)
    }
    pub fn open(card: Card, vault: &dyn Vault) -> Result<Self> {
        card.validate()?;
        let secret = Zeroizing::new(vault.load(card.id)?);
        ensure!(secret.len() > 2, "empty device secret");
        let size = u16::from_be_bytes([secret[0], secret[1]]) as usize;
        ensure!(size + 2 < secret.len(), "invalid key record");
        let signing = Ed25519KeyPair::from_pkcs8(&secret[2..size + 2])
            .map_err(|_| eyre!("invalid signing key"))?;
        ensure!(
            BASE64.encode(signing.public_key().as_ref()) == card.verify,
            "device key mismatch"
        );
        let tls: PrivateKeyDer = PrivatePkcs8KeyDer::from(secret[size + 2..].to_vec()).into();
        let signer = rustls::crypto::ring::sign::any_supported_type(&tls)?;
        let key = rustls::sign::CertifiedKey::new(vec![card.certificate()?], signer);
        key.keys_match()?;
        Ok(Self { card, signing, tls })
    }
    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        self.tls.clone_key()
    }
    pub fn sign(&self, bytes: &[u8]) -> String {
        BASE64.encode(self.signing.sign(bytes).as_ref())
    }
}

// Each signature covers a typed domain tag and a deterministic, ordered
// representation. Names, device identities, group ID and sequence are all covered.
fn payload<T: Serialize>(tag: &str, data: &T) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&(tag, VERSION, data))?)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Roster {
    pub group: Uuid,
    pub name: String,
    pub owner: Uuid,
    pub revision: u64,
    pub members: Vec<Card>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Signed {
    pub roster: Roster,
    pub signature: String,
}

impl Signed {
    pub fn create(device: &Device, mut roster: Roster) -> Result<Self> {
        ensure!(
            roster.owner == device.card.id,
            "only the group creator can change membership"
        );
        roster.members.sort_by_key(|m| m.id);
        let signature = device.sign(&payload("gale-lan-members", &roster)?);
        let this = Self { roster, signature };
        this.verify(&device.card)?;
        Ok(this)
    }
    pub fn member(&self, id: Uuid) -> Option<&Card> {
        self.roster.members.iter().find(|m| m.id == id)
    }
    pub fn verify(&self, owner: &Card) -> Result<()> {
        let r = &self.roster;
        ensure!(
            !r.group.is_nil() && (1..=i64::MAX as u64).contains(&r.revision),
            "invalid group header"
        );
        check_name(&r.name)?;
        ensure!(
            r.owner == owner.id && self.member(owner.id) == Some(owner),
            "group owner changed"
        );
        ensure!(r.members.len() <= MAX_MEMBERS, "too many members");
        owner.verify(&payload("gale-lan-members", r)?, &self.signature)?;
        let mut ids = HashSet::new();
        let mut certs = HashSet::new();
        let mut keys = HashSet::new();
        for m in &r.members {
            m.validate()?;
            ensure!(
                ids.insert(m.id) && certs.insert(&m.cert) && keys.insert(&m.verify),
                "duplicate group member"
            );
        }
        Ok(())
    }
}

/// A removed device can receive a signed notice without getting the new member list.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Removal {
    pub group: Uuid,
    pub peer: Uuid,
    pub revision: u64,
    pub signature: String,
}
impl Removal {
    pub fn new(owner: &Device, group: Uuid, peer: Uuid, revision: u64) -> Result<Self> {
        let signature = owner.sign(&payload("gale-lan-removal", &(group, peer, revision))?);
        Ok(Self {
            group,
            peer,
            revision,
            signature,
        })
    }
    pub fn verify(&self, owner: &Card) -> Result<()> {
        owner.verify(
            &payload("gale-lan-removal", &(self.group, self.peer, self.revision))?,
            &self.signature,
        )
    }
}

pub(super) fn comparison_code(group: Uuid, owner: &Card, guest: &Card) -> String {
    // Human-readable fingerprint for out-of-band comparison, never a password.
    let digest = Sha256::digest(
        serde_json::to_vec(&(group, owner, guest)).expect("serializable device cards"),
    );
    let full = hex::encode_upper(&digest[..8]);
    format!(
        "{} {} {} {}",
        &full[..4],
        &full[4..8],
        &full[8..12],
        &full[12..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, sync::Mutex};
    #[derive(Default)]
    struct TestKeys(Mutex<HashMap<Uuid, Vec<u8>>>);
    impl Vault for TestKeys {
        fn save(&self, id: Uuid, secret: &[u8]) -> Result<()> {
            self.0.lock().unwrap().insert(id, secret.to_vec());
            Ok(())
        }
        fn load(&self, id: Uuid) -> Result<Vec<u8>> {
            Ok(self.0.lock().unwrap().get(&id).cloned().unwrap())
        }
    }

    #[test]
    fn membership_is_bound_to_owner_group_and_device() {
        let keys = TestKeys::default();
        let owner = Device::new("Owner", &keys).unwrap();
        let friend = Device::new("Friend", &keys).unwrap();
        let group = Uuid::new_v4();
        let roster = Roster {
            group,
            name: "Friends".into(),
            owner: owner.card.id,
            revision: 1,
            members: vec![owner.card.clone(), friend.card.clone()],
        };
        let signed = Signed::create(&owner, roster.clone()).unwrap();
        assert!(signed.verify(&owner.card).is_ok());
        assert!(signed.verify(&friend.card).is_err());
        assert!(Signed::create(&friend, roster).is_err());
        let mut changed = signed.clone();
        changed.roster.revision += 1;
        assert!(changed.verify(&owner.card).is_err());
        let mut changed = signed.clone();
        changed.roster.group = Uuid::new_v4();
        assert!(changed.verify(&owner.card).is_err());
        let mut changed = signed;
        changed.roster.members.retain(|p| p.id != friend.card.id);
        assert!(changed.verify(&owner.card).is_err());
        let mut proof = Removal::new(&owner, group, friend.card.id, 2).unwrap();
        assert!(proof.verify(&owner.card).is_ok());
        proof.peer = Uuid::new_v4();
        assert!(proof.verify(&owner.card).is_err());
    }
}
