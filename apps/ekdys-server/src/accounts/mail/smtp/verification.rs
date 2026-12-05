//! The active registration service binds the selected relay and independent CA file for administrator verification.
use super::*;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::accounts) struct SenderVerification {
    endpoint: SmtpConfiguration,
    roots: PathBuf,
    roots_hash: [u8; 32],
}

impl SenderVerification {
    pub(in crate::accounts) fn same_relay(&self, other: &Self) -> bool {
        self.endpoint == other.endpoint && self.roots_hash == other.roots_hash
    }

    pub(in crate::accounts) fn verify(
        &self,
        credentials: &SmtpCredentials,
        current: &dyn Fn() -> Result<(), &'static str>,
    ) -> bool {
        // The public relay adapter cannot authenticate a reserved test endpoint.
        if self.endpoint.host.ends_with(".invalid") {
            return false;
        }
        let Ok(roots) = ekdys_private::files::read(&self.roots, 65536, false) else {
            return false;
        };
        if ring::digest::digest(&ring::digest::SHA256, &roots).as_ref() != self.roots_hash {
            return false;
        }
        let Ok(plan) = SmtpPlan::new(self.endpoint.clone(), &roots) else {
            return false;
        };
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let control = MailControl::new(Instant::now() + Duration::from_secs(8), &cancelled);
        plan.exchange(None, &control, credentials, current).is_ok()
    }
}

impl SmtpPlan {
    pub(in crate::accounts) fn verification(&self, roots: &Path) -> (SmtpMode, SenderVerification) {
        (
            self.endpoint.mode,
            SenderVerification {
                endpoint: self.endpoint.clone(),
                roots: roots.to_owned(),
                roots_hash: self.roots_hash,
            },
        )
    }
}
