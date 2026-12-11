use std::{
    process::{Child, Output},
    thread,
    time::{Duration, Instant},
};

/// Fixtures emit less than one pipe buffer. Reap the direct child even on a
/// timeout or an observation error before asserting the outcome.
pub(super) fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    let error = loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().unwrap(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => break "child timed out".into(),
            Err(error) => break error.to_string(),
        }
    };
    let _ = child.kill();
    child.wait().unwrap();
    panic!("{error}");
}
