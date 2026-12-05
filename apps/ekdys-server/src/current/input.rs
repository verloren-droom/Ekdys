//! Explicit protected-deployment prefix, before any original command consumes secrets.
use super::files::Files;
use ekdys_core::encoding::{encode_hex, parse_hex};
use ekdys_executor::local_channel::LocalChannel;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::fd::AsFd,
    time::{Duration, Instant},
};

pub const FLAG: &str = "--current-files";
pub fn arguments(args: &[OsString]) -> Result<Option<&[OsString]>, &'static str> {
    if args.first().is_none_or(|arg| arg != FLAG) {
        return Ok(None);
    }
    let [_, deployment, revision, hash, seconds, rest @ ..] = args else {
        return Err("current_files_arguments");
    };
    let revision = revision.to_str().ok_or("current_files_arguments")?;
    let seconds = seconds.to_str().ok_or("current_files_arguments")?;
    if parse_hex::<32>(deployment.to_str().ok_or("current_files_arguments")?)
        .is_none_or(|v| v == [0; 32])
        || parse_hex::<32>(hash.to_str().ok_or("current_files_arguments")?)
            .is_none_or(|v| v == [0; 32])
        || revision
            .parse::<u64>()
            .ok()
            .is_none_or(|v| v == 0 || v.to_string() != revision)
        || seconds
            .parse::<u16>()
            .ok()
            .is_none_or(|v| !(1..=900).contains(&v) || v.to_string() != seconds)
        || rest.is_empty()
    {
        return Err("current_files_arguments");
    }
    Ok(Some(rest))
}
pub fn run<T>(
    args: &[OsString],
    operation: impl FnOnce(&[OsString]) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let Some(rest) = arguments(args)? else {
        return operation(args);
    };
    // Public help consumes no manifest, activation, keys or other resources.
    if rest.len() == 1
        && rest[0]
            .to_str()
            .is_some_and(|arg| arg.starts_with("--help"))
    {
        return operation(rest);
    }
    let input = io::stdin();
    let output = io::stdout();
    let mut channel = LocalChannel::with_output(input.as_fd(), output.as_fd())?;
    let deadline = channel.started
        + Duration::from_secs(
            args[4]
                .to_str()
                .ok_or("current_files_arguments")?
                .parse()
                .map_err(|_| "current_files_arguments")?,
        );
    let mut length = [0; 4];
    channel
        .read_exact(&mut length)
        .map_err(|_| "current_files_input")?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > super::files::MAX_MANIFEST_BYTES {
        return Err("current_files_input");
    }
    let mut manifest = zeroize::Zeroizing::new(vec![0; length]);
    channel
        .read_exact(&mut manifest)
        .map_err(|_| "current_files_input")?;
    let files = Files::prepare(
        args[1].to_str().ok_or("current_files_arguments")?,
        args[2]
            .to_str()
            .ok_or("current_files_arguments")?
            .parse()
            .map_err(|_| "current_files_arguments")?,
        args[3].to_str().ok_or("current_files_arguments")?,
        &manifest,
        deadline,
    )?;
    let selected = files.selection()?;
    let receipt = serde_json::json!({"state":"activation-required","owner":"control-files","deployment":encode_hex(&selected.deployment),"instance":encode_hex(&selected.instance),"revision":selected.revision,"currentHash":encode_hex(&selected.hash)});
    write_json(&mut channel, &receipt)?;
    files.bind(ekdys_peer::current::Client::read_local(&mut channel)?)?;
    let result = files.run(|| operation(rest))?;
    // A failed original transaction stays failed/unknown; never adopt its output.
    let result = result?;
    let receipt = files
        .receipt()
        .map_err(|_| "current_files_delivery_unknown")?;
    channel.deadline = (Instant::now() + Duration::from_secs(15)).min(deadline);
    write_json(&mut channel, &receipt).map_err(|_| "current_files_delivery_unknown")?;
    Ok(result)
}
fn write_json(output: &mut impl Write, value: &serde_json::Value) -> Result<(), &'static str> {
    serde_json::to_writer(&mut *output, value).map_err(|_| "current_files_io")?;
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .map_err(|_| "current_files_io")
}
