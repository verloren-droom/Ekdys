//! Compile the exact shared Engine with the existing private server journeys.
include!("../../../crates/ekdys-app/src/engine/implementation.rs");
#[cfg(all(feature = "sqlcipher", unix))]
use crate::net::trace::subphase as publication_subphase;
#[path = "engine-tests.rs"]
mod tests;

impl Engine {
    fn dispatch(&mut self, subject: &str, raw: &str) -> Result<DispatchResult, &'static str> {
        self.dispatch_guarded(subject, None, raw, None)
    }
}
