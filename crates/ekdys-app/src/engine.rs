//! Shared application state, authorization checks and extension lifecycle.
include!("engine/implementation.rs");

// Standalone library linting does not have the server's test-only trace owner.
#[cfg(all(test, feature = "sqlcipher", unix))]
struct PublicationPhase;
#[cfg(all(test, feature = "sqlcipher", unix))]
impl Drop for PublicationPhase {
    fn drop(&mut self) {}
}
#[cfg(all(test, feature = "sqlcipher", unix))]
fn publication_subphase(_: &'static str) -> PublicationPhase {
    PublicationPhase
}
