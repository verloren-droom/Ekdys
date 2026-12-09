//! Package-specific adaptation of the single CLI HTTPS implementation.
use super::Control;
use crate::https;
use rustls::ClientConfig;
#[cfg(any(unix, windows))]
use std::path::Path;
use std::{net::Ipv4Addr, sync::Arc};
impl https::Control for Control<'_> {
    fn deadline(&self) -> std::time::Instant {
        self.deadline
    }
    fn body_progress(&self, received: usize, total: usize) -> Result<(), &'static str> {
        if let (Some(file), Some(report)) = (self.file, self.progress) {
            report(file, Some((received, total)))?;
        }
        Ok(())
    }
    fn check(&self) -> Result<(), &'static str> {
        self.check()
    }
}
pub(super) fn error(error: &'static str) -> &'static str {
    match error {
        "https_roots_invalid" => "package_roots_invalid",
        "https_tls_failed" | "https_certificate_mismatch" => "package_tls_failed",
        "https_connect_failed" => "package_connect_failed",
        "https_download_failed" => "package_download_failed",
        "https_deadline_exceeded" => "package_deadline_exceeded",
        "https_http_invalid" | "https_request_invalid" => "package_http_invalid",
        "https_http_rejected" => "package_http_rejected",
        "https_encoding_rejected" => "package_encoding_rejected",
        "https_download_too_large" => "package_download_too_large",
        other => other,
    }
}
#[cfg(any(unix, windows))]
pub(super) fn configuration(path: &Path) -> Result<Arc<ClientConfig>, &'static str> {
    let bytes =
        ekdys_private::files::read(path, 65536, false).map_err(|_| "package_roots_invalid")?;
    https::configuration(&bytes, None).map_err(error)
}
pub(super) fn get(
    host: &str,
    address: Ipv4Addr,
    port: u16,
    config: &Arc<ClientConfig>,
    path: &str,
    max: usize,
    control: &Control<'_>,
) -> Result<Vec<u8>, &'static str> {
    https::get(
        https::Request {
            host,
            authority: host,
            address,
            port,
            path,
            max,
            expected: None,
        },
        config,
        control,
    )
    .map_err(error)
}
#[cfg(all(test, unix))]
pub(super) fn response_for_test(
    bytes: &[u8],
    max: usize,
    control: &Control<'_>,
) -> Result<Vec<u8>, &'static str> {
    https::response_for_test(bytes, max, control).map_err(error)
}
