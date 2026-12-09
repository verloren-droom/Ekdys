//! Shared application state, authorization checks and extension lifecycle.
include!("engine/implementation.rs");

// Standalone library linting does not have the server's test-only trace owner.
#[cfg(all(test, feature = "sqlcipher"))]
struct PublicationPhase;
#[cfg(all(test, feature = "sqlcipher"))]
impl Drop for PublicationPhase {
    fn drop(&mut self) {}
}
#[cfg(all(test, feature = "sqlcipher"))]
fn publication_subphase(_: &'static str) -> PublicationPhase {
    PublicationPhase
}
