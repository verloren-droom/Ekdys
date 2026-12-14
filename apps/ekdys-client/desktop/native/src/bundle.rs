use ekdys_core::encoding::encode_hex;
use ring::digest::{Context, SHA256};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

pub fn verified_cli(directory: &Path) -> Option<String> {
    let receipt = directory.join("data/flutter_assets/assets/build-info.json");
    let mut metadata = Vec::new();
    if !fs::symlink_metadata(&receipt).ok()?.is_file() {
        return None;
    }
    File::open(receipt)
        .ok()?
        .take(4097)
        .read_to_end(&mut metadata)
        .ok()?;
    if metadata.len() > 4096 {
        return None;
    }
    let info: Value = serde_json::from_slice(&metadata).ok()?;
    let cli = &info["cli"];
    if cli["version"] != env!("CARGO_PKG_VERSION")
        || cli["target"] != info["client"]["target"]
        || cli["target"] != ekdys_update::TARGET
        || info["client"]["version"] != cli["version"]
    {
        return None;
    }
    let path = directory.join(format!("ekdys-cli{}", std::env::consts::EXE_SUFFIX));
    let file = fs::symlink_metadata(&path).ok()?;
    if !file.is_file() || !(1..=32 * 1024 * 1024).contains(&file.len()) {
        return None;
    }
    let mut input = File::open(&path).ok()?.take(file.len() + 1);
    let mut digest = Context::new(&SHA256);
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = input.read(&mut buffer).ok()?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    if input.limit() != 1 || cli["sha256"]["ekdys-cli"] != encode_hex(digest.finish().as_ref()) {
        return None;
    }
    path.into_os_string().into_string().ok()
}
