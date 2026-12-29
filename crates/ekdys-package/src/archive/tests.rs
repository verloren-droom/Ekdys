use super::*;
use crate::package_sha256;
use flate2::{Compression, write::GzEncoder};
use ring::digest::digest;
use std::{
    cell::Cell,
    fs,
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const MANIFEST: &str = include_str!("../../../../tests/fixtures/plugins/probe-js/plugin.json");
const SOURCE: &str = include_str!("../../../../tests/fixtures/plugins/probe-js/plugin.js");

fn load_bytes(
    bytes: Vec<u8>,
    expected: Option<&str>,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(Package, [u8; 32]), &'static str> {
    let mut input = bytes.as_slice();
    let payload = HashedPayload::receive(input.len(), |chunk| {
        check()?;
        input.read_exact(chunk).map_err(|_| INVALID)
    })?;
    Package::load_archive_payload(payload, expected, check)
}

struct Input(PathBuf);
impl Input {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "ekdys-archive-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn load(
        &self,
        bytes: &[u8],
        check: &dyn Fn() -> Result<(), &'static str>,
    ) -> Result<Package, &'static str> {
        fs::write(self.0.join("input.tar.gz"), bytes).unwrap();
        Package::load_archive(&self.0.join("input.tar.gz"), &hash(bytes), check)
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn hash(bytes: &[u8]) -> String {
    ekdys_core::encoding::encode_hex(digest(&SHA256, bytes).as_ref())
}
fn tar(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, kind, data) in entries {
        let mut header = tar::Header::new_ustar();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(*kind);
        header.set_size(data.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        builder.append(&header, *data).unwrap();
    }
    builder.into_inner().unwrap()
}
fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}
fn valid() -> Vec<u8> {
    compress(&tar(&[
        ("plugin.json", tar::EntryType::Regular, MANIFEST.as_bytes()),
        ("plugin.js", tar::EntryType::Regular, SOURCE.as_bytes()),
    ]))
}

#[test]
fn archive_binds_the_single_script_filename_to_the_manifest_in_either_order() {
    let manifest = MANIFEST.replace("plugin.js", "plugin.lua");
    let text = b"-- package fixture";
    let script = ("plugin.lua", tar::EntryType::Regular, text.as_slice());
    let js = ("plugin.js", tar::EntryType::Regular, text.as_slice());
    let declared = ("plugin.json", tar::EntryType::Regular, manifest.as_bytes());
    for entries in [[declared, script], [script, declared]] {
        let bytes = compress(&tar(&entries));
        let (package, _) = load_bytes(bytes, None, &|| Ok(())).unwrap();
        assert_eq!(package.program().main, ekdys_core::PluginEntry::Lua);
        assert_eq!(package.source().as_bytes(), text);
    }
    for entries in [
        &[declared, js][..],
        &[js, script, declared],
        &[declared, script, js],
    ] {
        assert_eq!(
            load_bytes(compress(&tar(entries)), None, &|| Ok(())).unwrap_err(),
            INVALID
        );
    }
}

#[test]
fn downloaded_bytes_share_archive_authentication_bounds_and_recovery() {
    let valid = valid();
    let expected = hash(&valid);
    for (bytes, reference, error) in [
        (
            valid.clone(),
            "bad".to_owned(),
            "package_archive_reference_invalid",
        ),
        (
            b"not gzip".to_vec(),
            "0".repeat(64),
            "package_archive_reference_mismatch",
        ),
    ] {
        assert_eq!(
            load_bytes(bytes, Some(&reference), &|| Ok(())).unwrap_err(),
            error
        );
        assert_eq!(
            load_bytes(valid.clone(), Some(&expected), &|| Ok(()))
                .unwrap()
                .0
                .source(),
            SOURCE
        );
    }
    assert_eq!(
        load_bytes(valid.clone(), Some(&expected), &|| Err("package_cancelled")).unwrap_err(),
        "package_cancelled"
    );
    let (package, observed) = load_bytes(valid, None, &|| Ok(())).unwrap();
    assert_eq!(package.source(), SOURCE);
    assert_eq!(ekdys_core::encoding::encode_hex(&observed), expected);
}

#[test]
fn admitted_archive_publishes_exact_bytes_and_still_requires_authorization() {
    let input = Input::new();
    let bytes = valid();
    let package = input.load(&bytes, &|| Ok(())).unwrap();
    let expected = package_sha256(MANIFEST, SOURCE).unwrap();
    package.require_sha256(&expected).unwrap();
    assert_eq!(package.source(), SOURCE);
    #[cfg(unix)]
    {
        use crate::source::Origin;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&input.0, fs::Permissions::from_mode(0o700)).unwrap();
        let target = input.0.join("installed");
        package
            .publish_new(
                &target,
                &Origin::Archive {
                    sha256: hash(&bytes),
                },
                &expected,
                &|| Ok(()),
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(target.join("plugin.json")).unwrap(),
            MANIFEST
        );
        assert_eq!(Package::read(&target).unwrap().sha256(), package.sha256());
        assert_eq!(
            package.publish_new(&target, &Origin::Local, &expected, &|| Ok(())),
            Err("package_destination_exists")
        );
    }
    let mut host = ekdys_core::Host::new().unwrap();
    host.install(package.manifest().clone()).unwrap();
    assert!(
        host.begin_call(&package.manifest().name, ekdys_core::Capability::Echo)
            .is_err()
    );
    let reversed = compress(&tar(&[
        ("plugin.js", tar::EntryType::Regular, SOURCE.as_bytes()),
        ("plugin.json", tar::EntryType::Regular, MANIFEST.as_bytes()),
    ]));
    assert_eq!(
        input.load(&reversed, &|| Ok(())).unwrap().sha256(),
        package.sha256()
    );
}

#[test]
fn independent_reference_precedes_decode_and_unsafe_files_fail_then_recover() {
    let input = Input::new();
    let path = input.0.join("input.tar.gz");
    assert_eq!(
        Package::load_archive(&path, "bad", &|| panic!("invalid reference before I/O"))
            .unwrap_err(),
        "package_archive_reference_invalid"
    );
    fs::write(&path, b"not gzip").unwrap();
    assert_eq!(
        Package::load_archive(&path, &"0".repeat(64), &|| Ok(())).unwrap_err(),
        "package_archive_reference_mismatch"
    );
    assert_eq!(input.load(b"not gzip", &|| Ok(())).unwrap_err(), INVALID);
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let linked = input.0.join("link");
        symlink(&path, &linked).unwrap();
        assert_eq!(
            Package::load_archive(&linked, &"0".repeat(64), &|| Ok(())).unwrap_err(),
            "package_archive_rejected"
        );
        let fifo = input.0.join("fifo");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRUSR).unwrap();
        assert_eq!(
            Package::load_archive(&fifo, &"0".repeat(64), &|| Ok(())).unwrap_err(),
            "package_archive_rejected"
        );
    }
    assert!(input.load(&valid(), &|| Ok(())).is_ok());
}

#[test]
fn archive_structure_and_expansion_refusals_preserve_later_recovery() {
    let input = Input::new();
    let regular = tar::EntryType::Regular;
    for kind in [
        tar::EntryType::Symlink,
        tar::EntryType::Link,
        tar::EntryType::Directory,
        tar::EntryType::Fifo,
        tar::EntryType::Char,
        tar::EntryType::GNUSparse,
        tar::EntryType::GNULongName,
        tar::EntryType::XHeader,
    ] {
        assert_eq!(
            input
                .load(
                    &compress(&tar(&[("plugin.json", kind, MANIFEST.as_bytes())])),
                    &|| Ok(())
                )
                .unwrap_err(),
            INVALID
        );
    }
    for name in [
        "../plugin.json",
        "/plugin.json",
        "./plugin.json",
        "a/plugin.json",
        "a\\plugin.json",
        "plugin.json\0hidden",
        "source.json",
        "manifest.json",
    ] {
        assert_eq!(
            input
                .load(
                    &compress(&tar(&[
                        (name, regular, MANIFEST.as_bytes()),
                        ("plugin.js", regular, SOURCE.as_bytes())
                    ])),
                    &|| Ok(())
                )
                .unwrap_err(),
            INVALID,
            "{name:?}"
        );
    }
    for entries in [
        vec![("plugin.json", regular, MANIFEST.as_bytes())],
        vec![
            ("plugin.json", regular, MANIFEST.as_bytes()),
            ("plugin.json", regular, MANIFEST.as_bytes()),
        ],
        vec![
            ("plugin.json", regular, MANIFEST.as_bytes()),
            ("plugin.js", regular, SOURCE.as_bytes()),
            ("extra", regular, b"".as_slice()),
        ],
    ] {
        assert_eq!(
            input
                .load(&compress(&tar(&entries)), &|| Ok(()))
                .unwrap_err(),
            INVALID
        );
    }
    for (manifest, source, error) in [
        (b"{}".as_slice(), SOURCE.as_bytes(), "invalid_manifest"),
        (MANIFEST.as_bytes(), &[255], "package_encoding"),
    ] {
        assert_eq!(
            input
                .load(
                    &compress(&tar(&[
                        ("plugin.json", regular, manifest),
                        ("plugin.js", regular, source)
                    ])),
                    &|| Ok(())
                )
                .unwrap_err(),
            error
        );
    }
    let bytes = valid();
    let mut bad_crc = bytes.clone();
    let n = bad_crc.len();
    bad_crc[n - 8] ^= 1;
    for bad in [
        bytes[..n - 1].to_vec(),
        bad_crc,
        [bytes.as_slice(), b"trailing"].concat(),
        [bytes.as_slice(), bytes.as_slice()].concat(),
    ] {
        assert_eq!(input.load(&bad, &|| Ok(())).unwrap_err(), INVALID);
    }
    let plain = tar(&[
        ("plugin.json", regular, MANIFEST.as_bytes()),
        ("plugin.js", regular, SOURCE.as_bytes()),
    ]);
    let mut hidden = plain.clone();
    hidden.extend_from_slice(b"hidden");
    let mut broken = plain.clone();
    broken[10] ^= 1;
    for bad in [plain[..plain.len() - 512].to_vec(), hidden, broken] {
        assert_eq!(
            input.load(&compress(&bad), &|| Ok(())).unwrap_err(),
            INVALID
        );
    }
    assert_eq!(
        input
            .load(
                &compress(&[plain.as_slice(), &vec![0; MAX_PADDING as usize + 1]].concat()),
                &|| Ok(())
            )
            .unwrap_err(),
        TOO_LARGE
    );
    // Padding and expansion ratio are independent limits.
    assert_eq!(
        load_bytes(
            compress(&[plain.as_slice(), &vec![0; 64 * 1024]].concat()),
            None,
            &|| Ok(())
        )
        .unwrap_err(),
        TOO_LARGE
    );
    assert!(input.load(&valid(), &|| Ok(())).is_ok());
}

#[test]
fn exact_expanded_budget_includes_verified_padding_and_gzip_trailer() {
    let mut plain = tar(&[
        ("plugin.json", tar::EntryType::Regular, MANIFEST.as_bytes()),
        ("plugin.js", tar::EntryType::Regular, SOURCE.as_bytes()),
    ]);
    plain.resize(plain.len() - 1024 + MAX_PADDING as usize, 0);
    for expected in [Ok(()), Err(TOO_LARGE)] {
        // Stored DEFLATE blocks keep the independent ratio budget out of this case.
        let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
        encoder.write_all(&plain).unwrap();
        let compressed = encoder.finish().unwrap();
        assert_eq!(
            load_bytes(compressed, None, &|| Ok(())).map(|_| ()),
            expected
        );
        plain.push(0);
    }
}

#[test]
fn byte_boundaries_and_cancellation_remain_bounded_then_recover() {
    let input = Input::new();
    let mut manifest = MANIFEST.to_owned();
    manifest.extend(std::iter::repeat_n(
        ' ',
        MAX_MANIFEST_BYTES - manifest.len(),
    ));
    // Use deterministic varying bytes so this boundary tests file size rather
    // than accidentally exceeding the independent expansion ratio.
    let mut source = SOURCE.to_owned();
    let mut state = 7_u32;
    while source.len() < MAX_SOURCE_BYTES {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        source.push(char::from(b' ' + (state % 95) as u8));
    }
    let expected = package_sha256(&manifest, &source).unwrap();
    let bytes = compress(&tar(&[
        ("plugin.json", tar::EntryType::Regular, manifest.as_bytes()),
        ("plugin.js", tar::EntryType::Regular, source.as_bytes()),
    ]));
    let path = input.0.join("boundary");
    fs::write(&path, &bytes).unwrap();
    Package::load_archive(&path, &hash(&bytes), &|| Ok(()))
        .unwrap()
        .require_sha256(&expected)
        .unwrap();
    for (name, size) in [
        ("plugin.json", MAX_MANIFEST_BYTES + 1),
        ("plugin.js", MAX_SOURCE_BYTES + 1),
    ] {
        let oversized = tar(&[(name, tar::EntryType::Regular, &vec![b'x'; size])]);
        assert_eq!(
            load_bytes(compress(&oversized), None, &|| Ok(())).unwrap_err(),
            TOO_LARGE
        );
    }
    let checks = Cell::new(0);
    let valid = valid();
    input
        .load(&valid, &|| {
            checks.set(checks.get() + 1);
            Ok(())
        })
        .unwrap();
    for stop in 0..checks.get() {
        let at = Cell::new(0);
        assert_eq!(
            input
                .load(&valid, &|| {
                    let now = at.get();
                    at.set(now + 1);
                    if now == stop {
                        Err("package_cancelled")
                    } else {
                        Ok(())
                    }
                })
                .unwrap_err(),
            "package_cancelled"
        );
    }
    assert!(input.load(&valid, &|| Ok(())).is_ok());
}

#[test]
fn archive_requires_exact_pack_names_order_sizes_and_index_commitment() {
    let size = ekdys_core::RESOURCE_BLOCK_BYTES;
    let resource = vec![1; size + 3];
    let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    manifest["resources"] = serde_json::json!([
        {"name": "asset", "bytes":resource.len(), "sha256": hash(&resource)}
    ]);
    crate::tests::packs(&mut manifest, &resource, size);
    let first = (
        "resources-0.bin",
        tar::EntryType::Regular,
        &resource[..size],
    );
    let last = (
        "resources-1.bin",
        tar::EntryType::Regular,
        &resource[size..],
    );
    let file = |manifest: &serde_json::Value, packs: &[(&str, tar::EntryType, &[u8])]| {
        let text = manifest.to_string();
        let mut entries = vec![
            ("plugin.json", tar::EntryType::Regular, text.as_bytes()),
            ("plugin.js", tar::EntryType::Regular, SOURCE.as_bytes()),
        ];
        entries.extend_from_slice(packs);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
        encoder.write_all(&tar(&entries)).unwrap();
        load_bytes(encoder.finish().unwrap(), None, &|| Ok(()))
    };
    for bad in [
        vec![first],
        vec![last, first],
        vec![first, first],
        vec![first, last, last],
        vec![("resources-00.bin", first.1, first.2), last],
        vec![first, ("resources-2.bin", last.1, last.2)],
        vec![first, (last.0, last.1, &resource[..2])],
        vec![first, (last.0, last.1, &resource[..4])],
        vec![first, last, ("resources.idx", last.1, last.2)],
    ] {
        assert_eq!(file(&manifest, &bad).unwrap_err(), INVALID);
    }
    let mut wrong = manifest.clone();
    wrong["resourcePacks"]["indexSha256"] = "0".repeat(64).into();
    assert_eq!(
        file(&wrong, &[first, last]).unwrap_err(),
        "package_resource_mismatch"
    );
    assert!(file(&manifest, &[first, last]).is_ok());
}

#[test]
fn large_bundle_is_verified_published_and_reopened_without_a_package_ceiling() {
    let input = Input::new();
    let resource = vec![37u8; 11 * 1024 * 1024 + 17];
    let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    manifest["resources"] = serde_json::json!([
        {"name": "maps.bin", "bytes": resource.len(), "sha256": hash(&resource)}
    ]);
    let split = 8 * 1024 * 1024;
    crate::tests::packs(&mut manifest, &resource, split);
    let manifest = manifest.to_string();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
    encoder
        .write_all(&tar(&[
            ("plugin.json", tar::EntryType::Regular, manifest.as_bytes()),
            ("plugin.js", tar::EntryType::Regular, SOURCE.as_bytes()),
            (
                "resources-0.bin",
                tar::EntryType::Regular,
                &resource[..split],
            ),
            (
                "resources-1.bin",
                tar::EntryType::Regular,
                &resource[split..],
            ),
        ]))
        .unwrap();
    let bytes = encoder.finish().unwrap();
    assert!(bytes.len() > 10 * 1024 * 1024);
    let package = input.load(&bytes, &|| Ok(())).unwrap();
    assert_eq!(
        package.byte_len(),
        manifest.len() + SOURCE.len() + resource.len()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&input.0, fs::Permissions::from_mode(0o700)).unwrap();
        let installed = input.0.join("installed");
        let expected = package_sha256(&manifest, SOURCE).unwrap();
        let seen = Cell::new(0);
        let interrupted = package.publish_new(
            &installed,
            &crate::source::Origin::Local,
            &expected,
            &|| {
                seen.set(seen.get() + 1);
                if seen.get() == 12 {
                    Err("package_cancelled")
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(interrupted, Err("package_cancelled"));
        assert!(!installed.exists());
        package
            .publish_new(
                &installed,
                &crate::source::Origin::Local,
                &expected,
                &|| Ok(()),
            )
            .unwrap();
        let reopened = Package::read_installed(&installed, &expected).unwrap();
        assert_eq!(reopened.byte_len(), package.byte_len());
        assert_eq!(
            fs::read(installed.join("resources-0.bin")).unwrap(),
            &resource[..split]
        );
        assert_eq!(
            fs::read(installed.join("resources-1.bin")).unwrap(),
            &resource[split..]
        );
        let mut boundary = [0; 4];
        reopened
            .program()
            .reader
            .unwrap()
            .read_exact_at(split - 2, &mut boundary)
            .unwrap();
        assert_eq!(boundary, [37; 4]);
    }
    assert_eq!(
        input
            .load(&bytes[..bytes.len() - 2], &|| Ok(()))
            .unwrap_err(),
        INVALID
    );
}
