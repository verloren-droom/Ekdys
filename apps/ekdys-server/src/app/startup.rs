//! Startup assembles one explicit source of trust and hands each owner its
//! authenticated credentials. Protected snapshots never become fallback defaults.

use super::protected_credentials::{ProtectedInput, read_key};
use super::*;
use ekdys_package::Package;
use ekdys_server::{
    authorization::state::AuthorizationStateStore,
    bootstrap::credentials::BootstrapConfiguration,
    bootstrap::provider::{StartupKeyPurpose, StartupKeyRequest, StartupProviderTrust},
    bootstrap::snapshot::{self, StartupCredentialsPlan, StartupExpectations, StorageUnlock},
};
use std::ffi::{OsStr, OsString};

const STARTUP_USAGE: &str = concat!(
    "usage: ekdys-server MODE [--startup-provider PUBLIC_KEY]\n",
    "C=CONFIG CHECKPOINT\n",
    "--seal-startup-credentials OUT ID ROOT CONFIG_HASH STATE_ID STATE_HASH [--storage REF_HASH]\n",
    "--update-startup-expectations SRC HASH ID DST CONFIG_HASH STATE_HASH\n",
    "--update-startup-storage SRC HASH ID DST SRC_REF DST_REF DST_HASH PLUGIN\n",
    "--publish-startup-storage CURRENT OLD CAND NEW ID STATE C\n",
    "(--rewrap-startup-credentials|--rewrap-startup-recovery|--prepare-startup-recovery|--recover-startup-credentials) SRC HASH ID DST\n",
    "--verify-startup-recovery SRC HASH ID\n",
    "--recover-authorization-state --startup-credentials FILE HASH ID STATE C OLD_HASH\n",
    "PUBLIC_KEY:Ed25519,64lowerhex\n",
    "stdout:startup_provider_request HEX\n",
    "pipe:provider192=EKDYSKEY,purpose,status,zero6,ID16,pin32,key32,nonce32,signature64\n",
    "purposes:startup1/storage2/state3/maintenance4/recovery5;status:ready1/locked2/missing3/unavailable4\n",
    "seal:wrap32+data32[+storage32];update/publish/verify:provider192\n",
    "storage update/rewrap/prepare/recover:provider192+new32;state:provider192+2144hex;EOF\n",
);

enum TrustInput<'a> {
    Selected(&'a BootstrapTrust),
    Supplied {
        root: &'a OsStr,
        hash: &'a OsStr,
        state: Option<StateArguments<'a>>,
    },
    Protected {
        startup_credentials: &'a Path,
        hash: &'a OsStr,
        deployment: &'a OsStr,
        state: &'a Path,
    },
}

#[cfg(all(feature = "sqlcipher", unix))]
enum StorageInput<'a> {
    Supplied { path: &'a Path, hash: &'a str },
    Protected { path: &'a Path },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PackagePaths<'a> {
    pub(super) application: &'a Path,
    pub(super) extension: Option<&'a Path>,
}

impl<'a> PackagePaths<'a> {
    pub(super) fn from_paths(application: &'a OsString, extension: Option<&'a OsString>) -> Self {
        Self {
            application: Path::new(application),
            extension: extension.map(Path::new),
        }
    }

    pub(super) fn load(self) -> Result<(Package, Option<Package>), &'static str> {
        let app = Package::read(self.application)?;
        let extension = self.extension.map(Package::read).transpose()?;
        Ok((app, extension))
    }

    pub fn prepare(self, policy: AuthorizationPolicy) -> Result<PreparedPlugins, &'static str> {
        let (app, extension) = self.load()?;
        PreparedPlugins::new(app, extension, policy)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation<'a> {
    Check(Option<PackagePaths<'a>>),
    Serve {
        worker: &'a Path,
        packages: PackagePaths<'a>,
    },
}

pub(super) struct Arguments<'a> {
    pub certificate: &'a Path,
    pub private_key: &'a Path,
    pub configuration: &'a Path,
    pub checkpoint: &'a Path,
    pub operation: Operation<'a>,
    #[cfg(all(feature = "sqlcipher", unix))]
    storage: Option<StorageInput<'a>>,
    #[cfg(all(feature = "sqlcipher", unix))]
    storage_copy: Option<(&'a Path, &'a str)>,
    protected_storage: bool,
    provider: Option<StartupProviderTrust>,
    trust: TrustInput<'a>,
}

pub(super) struct Prepared {
    pub trust: BootstrapTrust,
    pub bootstrap: BootstrapConfiguration,
    pub key: Option<AuthorizationKey>,
    pub state: Option<AuthorizationStateStore>,
    pub confidential: bool,
    pub storage_unlock: Option<StorageUnlock>,
}

impl<'a> Arguments<'a> {
    pub(super) fn has_persistent_authorization(&self) -> bool {
        match &self.trust {
            TrustInput::Protected { .. } => true,
            TrustInput::Supplied { state, .. } => state.is_some(),
            TrustInput::Selected(_) => false,
        }
    }

    pub(super) fn from_selection(
        paths: &'a ekdys_server::startup_config::Paths,
        trust: &'a BootstrapTrust,
    ) -> Result<Self, &'static str> {
        #[cfg(not(feature = "sqlcipher"))]
        if paths.storage.is_some() {
            return Err("storage_feature_required");
        }
        Ok(Self {
            certificate: &paths.certificate,
            private_key: &paths.private_key,
            configuration: &paths.configuration,
            checkpoint: &paths.checkpoint,
            operation: Operation::Serve {
                worker: &paths.worker,
                packages: PackagePaths {
                    application: &paths.application,
                    extension: paths.extension.as_deref(),
                },
            },
            #[cfg(feature = "sqlcipher")]
            storage: paths
                .storage
                .as_ref()
                .map(|storage| StorageInput::Supplied {
                    path: &storage.path,
                    hash: &storage.sha256,
                }),
            #[cfg(feature = "sqlcipher")]
            storage_copy: None,
            protected_storage: false,
            provider: None,
            trust: TrustInput::Selected(trust),
        })
    }

    pub fn parse(
        mode: &OsStr,
        parameters: &'a [OsString],
        provider: Option<StartupProviderTrust>,
    ) -> Result<Self, &'static str> {
        let (storage, parameters) = match parameters {
            [flag, reference, hash, remaining @ ..] if flag == "--storage" => {
                if !cfg!(all(feature = "sqlcipher", unix)) {
                    return Err("storage_feature_required");
                }
                if mode != "--serve" {
                    return Err(USAGE);
                }
                (
                    Some((
                        Path::new(reference),
                        Some(hash.to_str().ok_or("invalid_storage_reference_hash")?),
                    )),
                    remaining,
                )
            }
            [flag, reference, remaining @ ..] if flag == "--storage-credentials" => {
                if !cfg!(all(feature = "sqlcipher", unix)) {
                    return Err("storage_feature_required");
                }
                if mode != "--serve" {
                    return Err(USAGE);
                }
                (Some((Path::new(reference), None)), remaining)
            }
            _ => (None, parameters),
        };
        let (storage_copy, parameters) = match parameters {
            [flag, reference, hash, remaining @ ..] if flag == "--storage-copy" => {
                if !cfg!(all(feature = "sqlcipher", unix)) {
                    return Err("storage_feature_required");
                }
                if storage.is_none() {
                    return Err("storage_reference_required");
                }
                (
                    Some((
                        Path::new(reference),
                        hash.to_str().ok_or("invalid_storage_reference_hash")?,
                    )),
                    remaining,
                )
            }
            _ => (None, parameters),
        };
        #[cfg(not(all(feature = "sqlcipher", unix)))]
        let _ = (storage, storage_copy);
        let (protected, state, parameters) = match parameters {
            [
                flag,
                startup_credentials,
                hash,
                deployment,
                state,
                remaining @ ..,
            ] if flag == "--startup-credentials" => (
                Some((
                    Path::new(startup_credentials),
                    hash.as_os_str(),
                    deployment.as_os_str(),
                    Path::new(state),
                )),
                None,
                remaining,
            ),
            _ => {
                let (state, parameters) = StateArguments::parse(parameters)?;
                (None, state, parameters)
            }
        };
        let [
            certificate,
            private_key,
            configuration,
            checkpoint,
            remaining @ ..,
        ] = parameters
        else {
            return Err(USAGE);
        };
        let (trust, remaining) =
            if let Some((startup_credentials, hash, deployment, state)) = protected {
                (
                    TrustInput::Protected {
                        startup_credentials,
                        hash,
                        deployment,
                        state,
                    },
                    remaining,
                )
            } else {
                let [root, hash, remaining @ ..] = remaining else {
                    return Err(USAGE);
                };
                (TrustInput::Supplied { root, hash, state }, remaining)
            };
        let operation = match remaining {
            [] if mode == "--check-config" => Operation::Check(None),
            [flag, app, extension @ ..]
                if mode == "--check-config" && flag == "--packages" && extension.len() <= 1 =>
            {
                Operation::Check(Some(PackagePaths::from_paths(app, extension.first())))
            }
            [worker, app, extension @ ..] if mode == "--serve" && extension.len() <= 1 => {
                Operation::Serve {
                    worker: Path::new(worker),
                    packages: PackagePaths::from_paths(app, extension.first()),
                }
            }
            _ => return Err(USAGE),
        };
        let protected_storage = storage.is_some_and(|(_, hash)| hash.is_none());
        if provider.is_some() && matches!(trust, TrustInput::Supplied { .. }) {
            return Err("startup_provider_unexpected");
        }
        if protected_storage && !matches!(trust, TrustInput::Protected { .. }) {
            return Err("startup_credentials_storage_required");
        }
        Ok(Self {
            certificate: Path::new(certificate),
            private_key: Path::new(private_key),
            configuration: Path::new(configuration),
            checkpoint: Path::new(checkpoint),
            operation,
            #[cfg(all(feature = "sqlcipher", unix))]
            storage: storage.map(|(path, hash)| match hash {
                Some(hash) => StorageInput::Supplied { path, hash },
                None => StorageInput::Protected { path },
            }),
            #[cfg(all(feature = "sqlcipher", unix))]
            storage_copy,
            protected_storage,
            provider,
            trust,
        })
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    pub fn prepare_storage(
        &self,
        app: &Manifest,
        unlock: Option<StorageUnlock>,
    ) -> Result<storage::References, &'static str> {
        let Some(source) = self.storage.as_ref() else {
            return Ok(storage::References::default());
        };
        let selected;
        let (path, hash) = match source {
            StorageInput::Supplied { path, hash } => (*path, *hash),
            StorageInput::Protected { path } => {
                selected = unlock
                    .as_ref()
                    .ok_or("startup_credentials_storage_required")?
                    .reference_hash();
                (*path, selected.as_str())
            }
        };
        if !app.permissions.iter().any(|permission| {
            matches!(
                permission.capability,
                Capability::StorageRead | Capability::StorageWrite
            )
        }) {
            return Err("permission_undeclared");
        }
        let reference =
            ekdys_server::bootstrap::storage::StorageReference::load(path, hash, &app.name)?;
        self.check_storage_reference(&reference)?;
        let copy = if let Some((path, hash)) = self.storage_copy {
            reference.require_separate_from(path)?;
            let copy =
                ekdys_server::bootstrap::storage::StorageReference::load(path, hash, &app.name)?;
            reference.require_separate_from(copy.database_path())?;
            self.check_storage_reference(&copy)?;
            if copy.context() != reference.context() {
                return Err("storage_key_context_failed");
            }
            Some(copy)
        } else {
            None
        };
        Ok(storage::References {
            source: Some(reference),
            copy,
            unlock,
            provider: self.provider,
        })
    }

    #[cfg(all(feature = "sqlcipher", unix))]
    fn check_storage_reference(
        &self,
        reference: &ekdys_server::bootstrap::storage::StorageReference,
    ) -> Result<(), &'static str> {
        reference.require_separate_from(self.configuration)?;
        reference.require_separate_from(self.checkpoint)?;
        match &self.trust {
            TrustInput::Supplied {
                state: Some(state), ..
            } => reference.require_separate_from(state.path)?,
            TrustInput::Protected {
                startup_credentials,
                state,
                ..
            } => {
                reference.require_separate_from(startup_credentials)?;
                reference.require_separate_from(state)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn prepare(&self) -> Result<Prepared, &'static str> {
        let (trust, expected_state, mut key, protected_id, storage_unlock) = match &self.trust {
            TrustInput::Selected(trust) => ((*trust).clone(), None, None, None, None),
            TrustInput::Supplied { root, hash, state } => (
                BootstrapTrust::from_hex(
                    root.to_str().ok_or("invalid_bootstrap_key")?,
                    hash.to_str().ok_or("invalid_configuration_hash")?,
                )?,
                state
                    .as_ref()
                    .map(|state| (state.path, state.hash.to_owned())),
                None,
                None,
                None,
            ),
            TrustInput::Protected {
                startup_credentials,
                hash,
                deployment,
                state,
            } => {
                let source = ProtectedInput::parse(
                    startup_credentials,
                    hash,
                    deployment,
                    StartupKeyPurpose::Startup,
                    self.provider,
                )?;
                let startup_credentials = source.load(
                    self.configuration,
                    self.checkpoint,
                    state,
                    matches!(self.operation, Operation::Check(_)),
                    true,
                )?;
                let (trust, id, state_hash, key, storage_unlock) = startup_credentials.into_parts();
                (
                    trust,
                    Some((*state, state_hash)),
                    Some(key),
                    Some(id),
                    storage_unlock,
                )
            }
        };
        match (self.protected_storage, storage_unlock.is_some()) {
            (true, false) => return Err("startup_credentials_storage_required"),
            (false, true) => return Err("unexpected_startup_credentials_storage"),
            _ => {}
        }
        let mut bootstrap = load_configuration(self.configuration, self.checkpoint, &trust)?;
        if let Some(id) = protected_id
            && bootstrap.authorization_state_id() != Some(id)
        {
            return Err("startup_credentials_state_mismatch");
        }
        let binding = bootstrap.authorization_state_binding();
        match (binding, &expected_state) {
            (Some(_), None) => return Err("authorization_state_required"),
            (None, Some(_)) => return Err("unexpected_authorization_state"),
            _ => {}
        }
        if protected_id.is_none()
            && let Some((state, _)) = expected_state.as_ref()
        {
            ekdys_server::authorization::state::validate_location(
                state,
                self.configuration,
                self.checkpoint,
            )?;
        }
        let confidential = bootstrap.requires_authorization_key();
        if confidential || binding.is_some() {
            if key.is_none() {
                write_stdout(format_args!("authorization_key_required\n"))?;
                key = Some(read_authorization_key(matches!(
                    self.operation,
                    Operation::Check(_)
                ))?);
            }
            bootstrap = bootstrap
                .unlock_authorization(key.as_ref().ok_or("authorization_key_required")?)?;
        }
        let state = expected_state
            .zip(binding)
            .map(|((path, hash), binding)| {
                AuthorizationStateStore::load(
                    path,
                    &hash,
                    key.as_ref().ok_or("authorization_key_required")?,
                    &binding,
                )
            })
            .transpose()?;
        Ok(Prepared {
            trust,
            bootstrap,
            key,
            state,
            confidential,
            storage_unlock,
        })
    }
}

pub(super) fn offline_command(
    arguments: &[OsString],
    provider: Option<StartupProviderTrust>,
) -> Option<Result<(), &'static str>> {
    if matches!(arguments, [mode] if mode == "--help-startup") {
        return Some(write_stdout(format_args!("{STARTUP_USAGE}\n")));
    }
    if arguments
        .first()
        .is_some_and(|mode| mode == "--verify-startup-recovery")
    {
        let [_, recovery, hash, deployment] = arguments else {
            return Some(Err(USAGE));
        };
        return Some((|| {
            let hash = hash.to_str().ok_or("invalid_startup_credentials_hash")?;
            let deployment = deployment
                .to_str()
                .ok_or("invalid_startup_credentials_deployment")?;
            let request = StartupKeyRequest::from_hex(
                StartupKeyPurpose::Recovery,
                hash,
                deployment,
                provider.ok_or("startup_provider_trust_required")?,
            )?;
            let recovery_root = read_key(request, true)?;
            snapshot::verify_recovery(Path::new(recovery), hash, deployment, &recovery_root)?;
            write_stdout(format_args!("startup_recovery_verified {hash}\n"))
                .map_err(|_| "startup_credentials_unknown")
        })());
    }
    if let [
        mode,
        source,
        hash,
        deployment,
        destination,
        configuration_hash,
        state_hash,
    ] = arguments
        && mode == "--update-startup-expectations"
    {
        return Some((|| {
            let hash = hash.to_str().ok_or("invalid_startup_credentials_hash")?;
            let deployment = deployment
                .to_str()
                .ok_or("invalid_startup_credentials_deployment")?;
            let request = StartupKeyRequest::from_hex(
                StartupKeyPurpose::Maintenance,
                hash,
                deployment,
                provider.ok_or("startup_provider_trust_required")?,
            )?;
            let expectations = StartupExpectations::from_hex(
                configuration_hash
                    .to_str()
                    .ok_or("invalid_configuration_hash")?,
                state_hash
                    .to_str()
                    .ok_or("invalid_authorization_state_hash")?,
            )?;
            let wrapping_key = read_key(request, true)?;
            let hash = snapshot::update_expectations(
                Path::new(source),
                hash,
                deployment,
                Path::new(destination),
                expectations,
                &wrapping_key,
            )?;
            write_stdout(format_args!("startup_credentials_updated {hash}\n"))
                .map_err(|_| "startup_credentials_unknown")
        })());
    }
    if let [mode, source, hash, deployment, destination] = arguments {
        type CredentialTransfer = fn(
            &Path,
            &str,
            &str,
            &Path,
            &AuthorizationKey,
            Zeroizing<[u8; 32]>,
        ) -> Result<String, &'static str>;
        let operation: Option<(CredentialTransfer, &str, StartupKeyPurpose)> = match mode.to_str() {
            Some("--rewrap-startup-credentials") => Some((
                snapshot::rewrap,
                "startup_credentials_rewrapped",
                StartupKeyPurpose::Maintenance,
            )),
            Some("--rewrap-startup-recovery") => Some((
                snapshot::rewrap_recovery,
                "startup_recovery_rewrapped",
                StartupKeyPurpose::Recovery,
            )),
            Some("--prepare-startup-recovery") => Some((
                snapshot::prepare_recovery,
                "startup_recovery_prepared",
                StartupKeyPurpose::Maintenance,
            )),
            Some("--recover-startup-credentials") => Some((
                snapshot::recover,
                "startup_credentials_recovered",
                StartupKeyPurpose::Recovery,
            )),
            _ => None,
        };
        let (transfer, response, purpose) = operation?;
        return Some((|| {
            let hash = hash.to_str().ok_or("invalid_startup_credentials_hash")?;
            let deployment = deployment
                .to_str()
                .ok_or("invalid_startup_credentials_deployment")?;
            let request = StartupKeyRequest::from_hex(
                purpose,
                hash,
                deployment,
                provider.ok_or("startup_provider_trust_required")?,
            )?;
            let wrapping_key = read_key(request, false)?;
            let replacement_key = read_authorization_key_bytes(true)?;
            let hash = transfer(
                Path::new(source),
                hash,
                deployment,
                Path::new(destination),
                &wrapping_key,
                replacement_key,
            )?;
            write_stdout(format_args!("{response} {hash}\n"))
                .map_err(|_| "startup_credentials_unknown")
        })());
    }
    let [
        mode,
        output,
        deployment,
        root,
        configuration_hash,
        state_id,
        state_hash,
        storage @ ..,
    ] = arguments
    else {
        return None;
    };
    if mode != "--seal-startup-credentials" {
        return None;
    }
    let storage_hash = match storage {
        [] => None,
        [flag, hash] if flag == "--storage" => Some(hash),
        _ => return Some(Err(USAGE)),
    };
    Some((|| {
        let mut plan = StartupCredentialsPlan::from_hex(
            root.to_str().ok_or("invalid_bootstrap_key")?,
            configuration_hash
                .to_str()
                .ok_or("invalid_configuration_hash")?,
            state_id
                .to_str()
                .ok_or("invalid_startup_credentials_state")?,
            state_hash
                .to_str()
                .ok_or("invalid_authorization_state_hash")?,
            deployment
                .to_str()
                .ok_or("invalid_startup_credentials_deployment")?,
        )?;
        if let Some(hash) = storage_hash {
            plan = plan.with_storage_reference(
                hash.to_str().ok_or("invalid_startup_credentials_storage")?,
            )?;
        }
        let wrapping_key = read_authorization_key(false)?;
        let data_key = read_authorization_key_bytes(storage_hash.is_none())?;
        let storage_root = storage_hash
            .map(|_| read_authorization_key_bytes(true))
            .transpose()?;
        let hash = plan.store(Path::new(output), &wrapping_key, data_key, storage_root)?;
        write_stdout(format_args!("startup_credentials_sealed {hash}\n"))
            .map_err(|_| "startup_credentials_unknown")
    })())
}
