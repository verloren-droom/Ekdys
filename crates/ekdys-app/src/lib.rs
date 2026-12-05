//! Shared application Host and state owner, independent of CLI, server and UI.
pub mod engine;
mod error;
pub mod limits;
pub mod subjects;
pub mod timing;
pub(crate) use ekdys_core::encoding;
pub use error::CallError;

/// Trusted deployment ceiling only. This interface creates no grants; startup
/// and all execution continue to use the original Host's explicit consent.
pub trait Policy {
    fn allowed_capabilities<'a>(
        &'a self,
        package: &ekdys_package::Package,
    ) -> Result<&'a [ekdys_core::Capability], &'static str>;
}
