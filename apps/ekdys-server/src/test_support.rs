use crate::{
    ServerError,
    authorization::policy::AuthorizationPolicy,
    engine::{Engine, Evaluation},
};
use ekdys_package::Package;
use std::{sync::Arc, time::Duration};
#[cfg(unix)]
pub(crate) mod current;
#[cfg(unix)]
#[path = "../../../tests/support/peer_pki.rs"]
pub(crate) mod peer_pki;

/// Explicit identities for fixtures that are not exercising custom subject binding.
pub(crate) fn subject_ids() -> [String; crate::bootstrap::credentials::SUBJECT_COUNT] {
    ["subject:1".to_owned(), "subject:2".to_owned()]
}

/// Explicitly trust just this synthetic fixture; production has no auto-trust path.
pub(crate) fn package(manifest: &str, source: &str) -> Package {
    Package::from_parts(manifest, source.to_owned()).unwrap()
}

/// Explicitly bind the permissions of these synthetic, already admitted bytes.
pub(crate) fn authorization_policy(
    app: &Package,
    extension: Option<&Package>,
) -> AuthorizationPolicy {
    let entries = std::iter::once(app).chain(extension).map(|package| {
        serde_json::json!({
            "id":package.manifest().name,
            "packageHash":crate::encoding::encode_hex(package.sha256()),
            "capabilities":package.manifest().permissions.iter().map(|p|p.capability).collect::<Vec<_>>(),
        })
    }).collect::<Vec<_>>();
    AuthorizationPolicy::from_value(serde_json::json!(entries)).unwrap()
}

/// Existing unrelated journeys explicitly permit this exact synthetic snapshot.
/// Production callers must supply their independently verified deployment policy.
pub(crate) fn engine(
    app: Package,
    extension: Option<Package>,
    ttl: Duration,
    evaluate: Arc<Evaluation>,
    subjects: [String; crate::bootstrap::credentials::SUBJECT_COUNT],
) -> Result<Engine, ServerError> {
    let policy = authorization_policy(&app, extension.as_ref());
    Engine::new(
        app,
        extension,
        ttl,
        evaluate,
        subjects,
        policy,
        crate::engine::StartupAuthorization::Approved,
    )
}

#[cfg(all(feature = "sqlcipher", unix))]
#[path = "../../../plugins/chat-ts/test/rust/engine.rs"]
pub(crate) mod chat;
