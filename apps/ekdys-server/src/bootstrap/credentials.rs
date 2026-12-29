//! Authenticate bootstrap configuration before installing random-token verifiers.

use crate::{
    authorization::control::{ControlIdentity, valid_administrator_id},
    authorization::policy::AuthorizationPolicy,
    authorization::sealed::AuthorizationKey,
    encoding::{SignatureProof, encode_hex, parse_hex},
};
pub use ekdys_app::subjects::valid_subject_id;
use ekdys_app::subjects::valid_subjects;
use ekdys_core::parse_json;
use ring::{
    digest::{Context, SHA256, digest},
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use subtle::ConstantTimeEq;

const CREDENTIAL_DOMAIN: &[u8] = b"Ekdys bootstrap credential\0";
const BOOTSTRAP_DOMAIN: &[u8] = b"Ekdys bootstrap configuration\0";
pub const MAX_BOOTSTRAP_BYTES: usize = 8192;
pub const MAX_PAYLOAD_BYTES: usize = 4096;

/// A public signing root and current payload digest supplied independently.
#[derive(Clone)]
pub struct BootstrapTrust {
    root: [u8; 32],
    configuration_hash: [u8; 32],
}

impl BootstrapTrust {
    pub fn from_hex(root: &str, expected_configuration_hash: &str) -> Result<Self, &'static str> {
        Ok(Self {
            root: parse_hex(root).ok_or("invalid_bootstrap_key")?,
            configuration_hash: parse_hex(expected_configuration_hash)
                .ok_or("invalid_configuration_hash")?,
        })
    }

    /// Keep the startup root while accepting a new, independently supplied digest.
    pub fn for_configuration(&self, expected_hash: &str) -> Result<Self, &'static str> {
        Ok(Self {
            root: self.root,
            configuration_hash: parse_hex(expected_hash).ok_or("invalid_configuration_hash")?,
        })
    }

    #[cfg(unix)]
    pub(crate) fn root(&self) -> &[u8; 32] {
        &self.root
    }

    #[cfg(unix)]
    pub(crate) fn configuration_hash(&self) -> &[u8; 32] {
        &self.configuration_hash
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedConfiguration {
    payload: String,
    signature: String,
}

/// A verified startup snapshot, split once between its independent owners.
pub struct BootstrapConfiguration {
    credentials: BootstrapCredentials,
    administrator: ControlIdentity,
    authorization: AuthorizationPolicy,
    authorization_binding: [u8; 32],
    authorization_state_id: Option<[u8; 16]>,
}

/// Own explicit startup subjects, their verifiers and process-local revocation.
/// Raw login credentials are borrowed only for the duration of verification.
pub struct BootstrapCredentials {
    subjects: Box<[SubjectCredential]>,
}

struct SubjectCredential {
    id: String,
    hash: Option<[u8; 32]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    administrator: ConfiguredAdministrator,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    subjects: Vec<ConfiguredSubject>,
    authorization: serde_json::Value,
    #[serde(rename = "authorizationState")]
    authorization_state: ConfiguredAuthorizationState,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ConfiguredAuthorizationState {
    Persistent(String),
    Volatile(()),
}

struct ParsedConfiguration {
    credentials: BootstrapCredentials,
    administrator: String,
    administrator_key: [u8; 32],
    authorization: AuthorizationPolicy,
    authorization_state_id: Option<[u8; 16]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfiguredAdministrator {
    id: String,
    public_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfiguredSubject {
    id: String,
    credential_hash: ConfiguredCredentialHash,
}

// A non-Option field keeps omission invalid while accepting explicit JSON null.
#[derive(Deserialize)]
#[serde(untagged)]
enum ConfiguredCredentialHash {
    Active(String),
    Revoked(()),
}

impl BootstrapConfiguration {
    /// Verify exact payload bytes before parsing either control or client identity.
    pub fn from_json(raw: &str, trust: &BootstrapTrust) -> Result<Self, &'static str> {
        let (payload, configuration_hash) = verified_payload(raw, &trust.root)?;
        if configuration_hash != trust.configuration_hash {
            return Err("bootstrap_configuration_mismatch");
        }
        Self::from_verified_payload(&payload, &trust.root, configuration_hash)
    }

    /// Observe one verified file against two retained publication expectations.
    /// This is private to publication recovery, never ordinary startup loading.
    #[cfg(unix)]
    pub(crate) fn from_expectations(
        raw: &str,
        previous: &BootstrapTrust,
        proposed: &BootstrapTrust,
    ) -> Result<(Self, (bool, bool)), &'static str> {
        let (payload, configuration_hash) = verified_payload(raw, &previous.root)?;
        let matches = (
            configuration_hash == previous.configuration_hash,
            configuration_hash == proposed.configuration_hash,
        );
        if !matches.0 && !matches.1 {
            return Err("bootstrap_configuration_mismatch");
        }
        let configuration =
            Self::from_verified_payload(&payload, &previous.root, configuration_hash)?;
        Ok((configuration, matches))
    }

    fn from_verified_payload(
        payload: &str,
        root: &[u8; 32],
        configuration_hash: [u8; 32],
    ) -> Result<Self, &'static str> {
        let ParsedConfiguration {
            credentials,
            administrator,
            administrator_key,
            authorization,
            authorization_state_id,
        } = parse_configuration(payload, root)?;
        let authorization_binding =
            authorization_binding(root, &administrator, &administrator_key, &credentials);
        Ok(Self {
            credentials,
            administrator: ControlIdentity::from_configuration(
                administrator,
                administrator_key,
                configuration_hash,
            ),
            authorization,
            authorization_binding,
            authorization_state_id,
        })
    }

    /// Identity authenticated by the signed configuration. Protected startup
    /// material must name this same store before its key or state is adopted.
    pub fn authorization_state_id(&self) -> Option<[u8; 16]> {
        self.authorization_state_id
    }

    /// A signed choice of persistent authority cannot be omitted at startup.
    /// The lock covers this host across package updates, never individual grants.
    pub fn authorization_state_binding(&self) -> Option<[u8; 32]> {
        self.authorization_state_id.map(|id| {
            let mut context = Context::new(&SHA256);
            context.update(b"Ekdys persistent authorization state context\0");
            context.update(&self.authorization_binding);
            context.update(&id);
            let mut binding = [0; 32];
            binding.copy_from_slice(context.finish().as_ref());
            binding
        })
    }

    /// A sealed policy cannot enter the Host until the trusted owner supplies
    /// its independent key. There is no empty-policy fallback on failure.
    pub fn requires_authorization_key(&self) -> bool {
        self.authorization.is_sealed()
    }

    pub fn unlock_authorization(mut self, key: &AuthorizationKey) -> Result<Self, &'static str> {
        self.authorization = self
            .authorization
            .unlock(key, &self.authorization_binding)?;
        Ok(self)
    }

    /// Prepare ciphertext only. The caller must separately sign and publish it
    /// with an independently retained current payload expectation.
    pub fn seal_authorization(
        &self,
        key: &AuthorizationKey,
        revision: u64,
    ) -> Result<String, &'static str> {
        key.seal(&self.authorization, &self.authorization_binding, revision)
    }

    pub fn into_parts(self) -> (BootstrapCredentials, ControlIdentity, AuthorizationPolicy) {
        (self.credentials, self.administrator, self.authorization)
    }

    /// Keep the authenticated administrator while consuming a verified update.
    pub fn into_credential_update(
        self,
        current: &ControlIdentity,
    ) -> Result<BootstrapCredentials, &'static str> {
        self.require_administrator(current)?;
        Ok(self.credentials)
    }

    /// Keep administrator and stable subjects bound while transferring only
    /// deployment policy to the actor. This does not update login credentials.
    pub fn into_authorization_update(
        self,
        current: &ControlIdentity,
        subjects: &[String],
    ) -> Result<AuthorizationPolicy, &'static str> {
        self.require_administrator(current)?;
        self.credentials
            .ordered_subjects(subjects.iter().map(String::as_str))?;
        Ok(self.authorization)
    }

    fn require_administrator(&self, current: &ControlIdentity) -> Result<(), &'static str> {
        if self.administrator.same_administrator(current) {
            Ok(())
        } else {
            Err("credential_administrator_changed")
        }
    }
}

// Only the offline publication adapter accepts replacement deployments.
#[cfg(unix)]
impl BootstrapConfiguration {
    pub(crate) fn verify_authorization_key(
        &self,
        key: &AuthorizationKey,
    ) -> Result<(), &'static str> {
        if self.requires_authorization_key() {
            key.open(&self.authorization, &self.authorization_binding)?;
        }
        Ok(())
    }

    pub(crate) fn require_restriction_of(&self, previous: &Self) -> Result<(), &'static str> {
        self.require_same_state(previous)?;
        self.authorization
            .require_restriction_of(&previous.authorization)
    }

    pub(crate) fn require_restriction_with_key(
        &self,
        previous: &Self,
        key: &AuthorizationKey,
    ) -> Result<(), &'static str> {
        self.require_same_state(previous)?;
        if self.authorization_binding != previous.authorization_binding {
            return Err("authorization_context_changed");
        }
        self.authorization.require_restriction_with_key(
            &previous.authorization,
            key,
            &self.authorization_binding,
        )
    }

    /// Cold publication preserves the authority and all existing credential
    /// revocations even when the exact package or capability ceiling changes.
    pub(crate) fn require_package_transition(
        &self,
        previous: &Self,
        key: &AuthorizationKey,
    ) -> Result<(), &'static str> {
        self.require_same_state(previous)?;
        self.require_administrator(&previous.administrator)?;
        if self.authorization_binding != previous.authorization_binding {
            return Err("authorization_context_changed");
        }
        previous.credentials.restriction_flags(&self.credentials)?;
        self.authorization.require_package_transition(
            &previous.authorization,
            key,
            &self.authorization_binding,
        )
    }

    fn require_same_state(&self, previous: &Self) -> Result<(), &'static str> {
        if self.authorization_state_id == previous.authorization_state_id {
            Ok(())
        } else {
            Err("authorization_state_changed")
        }
    }
}

fn authorization_binding(
    root: &[u8; 32],
    administrator: &str,
    administrator_key: &[u8; 32],
    credentials: &BootstrapCredentials,
) -> [u8; 32] {
    let mut context = Context::new(&SHA256);
    context.update(b"Ekdys sealed authorization context\0");
    context.update(root);
    context.update(administrator_key);
    context.update(&[administrator.len() as u8]);
    context.update(administrator.as_bytes());
    let mut subjects = credentials
        .subjects
        .iter()
        .map(|subject| subject.id.as_bytes())
        .collect::<Vec<_>>();
    subjects.sort_unstable();
    for subject in subjects {
        context.update(&[subject.len() as u8]);
        context.update(subject);
    }
    let mut result = [0; 32];
    result.copy_from_slice(context.finish().as_ref());
    result
}

/// Encrypt an unsigned policy entirely in trusted memory before signing it.
/// Preparation neither authenticates a publisher nor installs current authority.
pub fn seal_authorization_payload(
    root: &str,
    payload: &str,
    key: &AuthorizationKey,
    revision: u64,
) -> Result<String, &'static str> {
    let root = parse_hex(root).ok_or("invalid_bootstrap_key")?;
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err("invalid_bootstrap");
    }
    let ParsedConfiguration {
        credentials,
        administrator,
        administrator_key,
        authorization,
        ..
    } = parse_configuration(payload, &root)?;
    let binding = authorization_binding(&root, &administrator, &administrator_key, &credentials);
    key.seal(&authorization, &binding, revision)
}

fn verified_payload(raw: &str, root: &[u8; 32]) -> Result<(String, [u8; 32]), &'static str> {
    if raw.len() > MAX_BOOTSTRAP_BYTES {
        return Err("invalid_bootstrap");
    }
    let signed: SignedConfiguration =
        serde_json::from_value(parse_json(raw).map_err(|_| "invalid_bootstrap")?)
            .map_err(|_| "invalid_bootstrap")?;
    if signed.payload.len() > MAX_PAYLOAD_BYTES {
        return Err("invalid_bootstrap");
    }
    let signature: [u8; 64] = parse_hex(&signed.signature).ok_or("invalid_bootstrap")?;
    UnparsedPublicKey::new(&ED25519, root.as_slice())
        .verify(&bootstrap_message(&signed.payload), &signature)
        .map_err(|_| "bootstrap_verification_failed")?;
    let mut configuration_hash = [0; 32];
    configuration_hash.copy_from_slice(digest(&SHA256, signed.payload.as_bytes()).as_ref());
    Ok((signed.payload, configuration_hash))
}

impl BootstrapCredentials {
    /// Copy only stable, non-secret routing metadata, not authentication state.
    pub fn subject_ids(&self) -> Vec<String> {
        self.subjects
            .iter()
            .map(|subject| subject.id.clone())
            .collect()
    }

    pub(crate) fn subject_count(&self) -> usize {
        self.subjects.len()
    }

    /// Match the entire signed set to the current slot order. Consuming each
    /// match once also rejects repeated IDs supplied by the policy owner.
    fn ordered_subjects<'a>(
        &self,
        ids: impl ExactSizeIterator<Item = &'a str>,
    ) -> Result<Vec<&SubjectCredential>, &'static str> {
        if ids.len() != self.subject_count() {
            return Err("credential_subjects_changed");
        }
        let mut by_id = self
            .subjects
            .iter()
            .map(|subject| (subject.id.as_str(), subject))
            .collect::<HashMap<_, _>>();
        ids.map(|id| by_id.remove(id).ok_or("credential_subjects_changed"))
            .collect()
    }

    /// Revocation removes the verifier, never the identity or its slot binding.
    pub(crate) fn index_for_id(&self, id: &str) -> Option<usize> {
        self.subjects.iter().position(|subject| subject.id == id)
    }

    pub(crate) fn subject_index(&self, credential: &str) -> Option<usize> {
        if !token_shape(credential) {
            return None;
        }
        let candidate = credential_hash(credential);
        self.subjects.iter().position(|subject| {
            subject
                .hash
                .as_ref()
                .is_some_and(|value| bool::from(value.ct_eq(&candidate)))
        })
    }

    pub(crate) fn revoke(&mut self, index: usize) {
        self.subjects[index].hash = None;
    }

    /// Validate the whole candidate before changing any authentication state.
    /// Returned flags use the existing slots, regardless of candidate order.
    pub(crate) fn apply_restrictions(
        &mut self,
        candidate: Self,
    ) -> Result<Vec<bool>, &'static str> {
        let revoked = self.restriction_flags(&candidate)?;
        for (index, revoke) in revoked.iter().enumerate() {
            if *revoke {
                self.revoke(index);
            }
        }
        Ok(revoked)
    }

    fn restriction_flags(&self, candidate: &Self) -> Result<Vec<bool>, &'static str> {
        let ordered = candidate.ordered_subjects(self.subjects.iter().map(|s| s.id.as_str()))?;
        let mut revoked = Vec::with_capacity(self.subject_count());
        for (subject, proposed) in self.subjects.iter().zip(ordered) {
            if proposed.hash.is_some() && proposed.hash != subject.hash {
                return Err("credential_update_not_restrictive");
            }
            revoked.push(proposed.hash.is_none());
        }
        Ok(revoked)
    }
}

/// Sign only a valid, bounded bootstrap payload using an externally owned seed.
/// This does not install a trust root or authenticate an online administrator.
pub fn sign_bootstrap(seed: &[u8; 32], payload: &str) -> Result<SignatureProof, &'static str> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err("invalid_bootstrap");
    }
    let pair = Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| "bootstrap_signing_failed")?;
    parse_configuration(payload, pair.public_key().as_ref())?;
    let signature = pair.sign(&bootstrap_message(payload));
    Ok(SignatureProof {
        public_key: encode_hex(pair.public_key().as_ref()),
        signature: encode_hex(signature.as_ref()),
    })
}

fn bootstrap_message(payload: &str) -> Vec<u8> {
    let mut message = Vec::with_capacity(BOOTSTRAP_DOMAIN.len() + payload.len());
    message.extend_from_slice(BOOTSTRAP_DOMAIN);
    message.extend_from_slice(payload.as_bytes());
    message
}

fn parse_configuration(raw: &str, root: &[u8]) -> Result<ParsedConfiguration, &'static str> {
    let configuration: Configuration =
        serde_json::from_value(parse_json(raw).map_err(|_| "invalid_credentials")?)
            .map_err(|_| "invalid_credentials")?;
    if !valid_administrator_id(&configuration.administrator.id) {
        return Err("invalid_credentials");
    }
    let administrator_key: [u8; 32] =
        parse_hex(&configuration.administrator.public_key).ok_or("invalid_credentials")?;
    if administrator_key.as_slice() == root {
        return Err("invalid_credentials");
    }
    if !valid_subjects(configuration.subjects.iter().map(|s| s.id.as_str())) {
        return Err("invalid_credentials");
    }
    let mut subjects = Vec::with_capacity(configuration.subjects.len());
    for subject in configuration.subjects {
        let hash = match subject.credential_hash {
            ConfiguredCredentialHash::Active(value) => {
                Some(parse_hex(&value).ok_or("invalid_credentials")?)
            }
            ConfiguredCredentialHash::Revoked(()) => None,
        };
        subjects.push(SubjectCredential {
            id: subject.id,
            hash,
        });
    }
    let mut active_hashes = HashSet::new();
    for hash in subjects.iter().filter_map(|subject| subject.hash.as_ref()) {
        if !active_hashes.insert(hash) {
            return Err("invalid_credentials");
        }
    }
    let authorization = AuthorizationPolicy::from_value(configuration.authorization)?;
    let authorization_state_id = match configuration.authorization_state {
        ConfiguredAuthorizationState::Persistent(id) => {
            let id = parse_hex::<16>(&id).ok_or("invalid_authorization_state_id")?;
            if id == [0; 16] {
                return Err("invalid_authorization_state_id");
            }
            Some(id)
        }
        ConfiguredAuthorizationState::Volatile(()) => None,
    };
    Ok(ParsedConfiguration {
        credentials: BootstrapCredentials {
            subjects: subjects.into_boxed_slice(),
        },
        administrator: configuration.administrator.id,
        administrator_key,
        authorization,
        authorization_state_id,
    })
}

pub(crate) fn token_shape(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn credential_hash(credential: &str) -> [u8; 32] {
    let mut context = Context::new(&SHA256);
    context.update(CREDENTIAL_DOMAIN);
    context.update(credential.as_bytes());
    let mut value = [0; 32];
    value.copy_from_slice(context.finish().as_ref());
    value
}

#[cfg(test)]
pub(crate) mod tests;
