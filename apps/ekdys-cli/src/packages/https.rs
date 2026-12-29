//! Package-specific adaptation of the single CLI HTTPS implementation.
use super::Control;
use crate::https;
use ekdys_package::HashedPayload;
use rustls::ClientConfig;
use std::sync::Arc;
impl https::Control for Control<'_> {
    fn deadline(&self) -> std::time::Instant {
        self.deadline.get()
    }
    fn body_progress(&self, received: usize, length: Option<usize>) -> Result<(), &'static str> {
        let Some(file) = self.file else {
            return Ok(());
        };
        self.advance()?;
        if let (Some(report), Some(total)) = (&self.progress, file.total.or(length)) {
            // The resource layout and the GitHub asset record already bound
            // the reader to this part before it can report positive reads.
            report.send(
                file.stage,
                Some((file.offset + received, total)),
                std::time::Instant::now(),
            )?;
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
/// GitHub supplies an authenticated asset length, even for chunked replies.
/// Direct HTTPS requires the response's own fixed length.
pub(super) fn artifact(
    request: https::Request<'_>,
    config: &Arc<ClientConfig>,
    control: &Control<'_>,
    github: bool,
    expected_bytes: Option<usize>,
) -> Result<https::Response<HashedPayload>, &'static str> {
    https::download(request, config, control, github, |body| {
        if let (Some(actual), Some(expected)) = (body.length(), expected_bytes)
            && actual != expected
        {
            return Err("package_archive_reference_mismatch");
        }
        let size = body
            .length()
            .or(expected_bytes)
            .ok_or("package_http_invalid")?;
        HashedPayload::receive(size, |chunk| body.read_exact(chunk))
    })
    .map_err(error)
}

pub(super) fn direct(
    request: https::Request<'_>,
    config: &Arc<ClientConfig>,
    control: &Control<'_>,
    expected_bytes: Option<usize>,
) -> Result<HashedPayload, &'static str> {
    match artifact(request, config, control, false, expected_bytes)? {
        https::Response::Body(bytes) => Ok(bytes),
        https::Response::Redirect(_) => Err("package_http_rejected"),
    }
}
#[cfg(all(test, unix))]
pub(super) fn response_for_test(
    bytes: &[u8],
    max: usize,
    control: &Control<'_>,
) -> Result<Vec<u8>, &'static str> {
    https::response_for_test(bytes, max, control).map_err(error)
}
