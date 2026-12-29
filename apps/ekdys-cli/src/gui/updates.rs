//! One explicitly checked candidate, bound to the currently installed digest.
use super::{Package, library::Library, packages};
use ekdys_core::encoding::encode_hex;
use ekdys_package::source::Origin;
use serde_json::Value;
use std::time::Instant;

pub(super) struct Candidate {
    pub previous: String,
    pub package: Package,
    pub origin: Origin,
    pub(super) expires: Instant,
}

impl Candidate {
    pub(super) fn is_expired(&self) -> bool {
        Instant::now() >= self.expires
    }

    pub(super) fn matches(&self, previous: &str, digest: &str) -> bool {
        self.previous == previous && self.digest() == digest && !self.is_expired()
    }

    fn digest(&self) -> String {
        encode_hex(self.package.sha256())
    }

    pub(super) fn check(
        library: &Library,
        previous: String,
        control: &packages::Control<'_>,
    ) -> Result<(Value, Option<Self>), &'static str> {
        let current = library.selected(&previous)?;
        let origin = library.origin(&previous)?;
        let (response, replacement) = packages::check_update(&current, &origin, control)?;
        let candidate = replacement.map(|(origin, package)| Self {
            previous,
            package,
            origin,
            expires: Instant::now() + super::SELECTION_LIFETIME,
        });
        Ok((response, candidate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::{Connection, Operation, Runtime};
    use ekdys_core::Capability;
    use ring::rand::{SecureRandom, SystemRandom};
    use std::time::Duration;
    use std::{collections::HashMap, path::Path};

    #[test]
    fn running_update_and_reinstall_require_new_consent() {
        let mut nonce = [0; 16];
        SystemRandom::new().fill(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!("ekdys-update-{}", encode_hex(&nonce)));
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/widget-js");
        let load = || Package::read(&fixture).unwrap();
        let old = *load().sha256();
        let previous = encode_hex(&old);
        let manifest = serde_json::to_string(load().manifest()).unwrap();
        let replacement = || {
            Package::from_parts(&manifest, "globalThis.handle = () => null;".to_owned()).unwrap()
        };
        let next = *replacement().sha256();
        let expected = encode_hex(&next);
        let control = packages::Control::new(&|| false);
        let library = Library::open(&root).unwrap();
        library
            .install(&load(), &Origin::Local, Some(&previous), &control)
            .unwrap();
        let worker = Path::new("unused-before-consent");
        let mut active = Runtime::new(load(), worker, 1, true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        active.grant(&[Capability::Echo], deadline).unwrap();
        let candidate = || Candidate {
            previous: previous.clone(),
            package: replacement(),
            origin: Origin::Local,
            expires: deadline,
        };
        let mut connection = Connection {
            windows: Default::default(),
            active: Some(active),
            worker,
            library: Some(library),
            remembered: None,
            approvals: HashMap::from([
                (old, (vec![Capability::Echo], deadline)),
                (next, (vec![Capability::Echo], deadline)),
            ]),
            update: Some(candidate()),
        };
        assert_eq!(connection.release_expired(Instant::now()), Some(deadline));
        connection.update.as_mut().unwrap().expires = Instant::now();
        assert_eq!(connection.release_expired(Instant::now()), Some(deadline));
        assert!(connection.update.is_none());
        connection.update = Some(candidate());
        assert_eq!(
            connection
                .update(&previous, &previous, &control)
                .unwrap_err()
                .code(),
            "plugin_update_stale"
        );
        assert!(connection.active.is_some());
        connection.update = Some(candidate());
        let storage = || Operation::PluginStorage {
            sha256: previous.clone(),
        };
        assert_eq!(
            connection.manage(storage(), 1).unwrap()["cacheBytes"],
            replacement().byte_len()
        );
        assert_eq!(
            connection
                .manage(
                    Operation::PluginClearStorage {
                        sha256: previous.clone(),
                        kind: super::super::library::StorageKind::Cache,
                    },
                    1,
                )
                .unwrap_err()
                .code(),
            "plugin_storage_in_use"
        );
        let workspace = connection.active.take();
        let cleared = connection
            .manage(
                Operation::PluginClearStorage {
                    sha256: previous.clone(),
                    kind: super::super::library::StorageKind::Cache,
                },
                1,
            )
            .unwrap();
        assert_eq!(cleared["cacheBytes"], 0);
        assert!(connection.update.is_none());
        connection.active = workspace;
        connection.update = Some(candidate());
        connection.update(&previous, &expected, &control).unwrap();
        assert!(connection.active.is_none());
        assert!(connection.approvals.is_empty());
        let enable = |connection: &mut Connection<'_, std::convert::Infallible>, sequence| {
            let package = connection.library().unwrap().selected(&expected).unwrap();
            connection.open(sequence, super::super::OpenMode::Installed, || Ok(package))
        };
        assert_eq!(enable(&mut connection, 2).unwrap()["status"], "consent");
        connection
            .approvals
            .insert(next, (vec![Capability::Echo], deadline));
        connection
            .manage(
                Operation::PluginUninstall {
                    sha256: expected.clone(),
                },
                3,
            )
            .unwrap();
        connection
            .library()
            .unwrap()
            .install(&replacement(), &Origin::Local, Some(&expected), &control)
            .unwrap();
        assert_eq!(enable(&mut connection, 4).unwrap()["status"], "consent");
        assert!(connection.approvals.is_empty());
        drop(connection);
        std::fs::remove_dir_all(root).unwrap();
    }
}
