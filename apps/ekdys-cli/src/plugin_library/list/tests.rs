use super::*;
use crate::{
    gui_frames,
    packages::Control,
    plugin_library::{catalog_budget, tests::TestDirectory},
};
use ekdys_package::{Package, source::Origin};
use std::fs;

fn catalog(count: usize) -> Catalog {
    Catalog {
        version: 1,
        packages: (0..count).map(|index| format!("{index:064x}")).collect(),
    }
}

fn package(index: usize) -> Package {
    let label = "语言\"".repeat(16);
    let manifest = json!({
        "formatVersion": 1, "name": format!("dev.example.plugin-{index}"), "version": "0.1.1",
        "apiVersion": 1, "target": "client", "main": "plugin.js", "permissions": [],
        "contributions": [{"type": "ui.navigation", "label": label,
            "labels": {"en": label, "zh": label, "fr": label}}],
    });
    Package::from_parts(
        &manifest.to_string(),
        "globalThis.handle = () => null;".into(),
    )
    .unwrap()
}

fn cursor(page: &Value) -> ListCursor {
    ListCursor {
        snapshot: page["snapshot"].as_str().unwrap().to_owned(),
        offset: page["offset"].as_u64().unwrap() as usize
            + page["plugins"].as_array().unwrap().len(),
    }
}

#[test]
fn installed_packages_cross_the_old_count_limit_and_stale_cursors_are_rejected() {
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let mut selected = catalog(0);
    for index in 0..64 {
        let package = package(index);
        package
            .publish_in_library(&library.packages, &library.records, &Origin::Local, &|| {
                Ok(())
            })
            .unwrap();
        selected.packages.push(encode_hex(package.sha256()));
    }
    library.select(&selected, &|| Ok(())).unwrap();
    let next = package(64);
    library
        .install(&next, &Origin::Local, None, &Control::new(&|| false))
        .unwrap();

    let first = library.list(1, None).unwrap();
    assert_eq!(first["total"], 65);
    let offset = cursor(&first).offset;
    assert!((1..65).contains(&offset));
    let second = library.list(2, Some(cursor(&first))).unwrap();
    assert_eq!(second["snapshot"], first["snapshot"]);
    assert_eq!(second["offset"], offset);
    assert_eq!(cursor(&second).offset, 65);
    assert_eq!(
        second["plugins"].as_array().unwrap().last().unwrap()["sha256"],
        encode_hex(next.sha256())
    );
    assert_eq!(library.list(3, Some(cursor(&first))), Err(INVALID));

    let first = library.list(4, None).unwrap();
    let mut skipped = cursor(&first);
    skipped.offset += 1;
    assert_eq!(library.list(5, Some(skipped)), Err(INVALID));
    let first = library.list(6, None).unwrap();
    let mut mismatched = cursor(&first);
    mismatched.snapshot.clear();
    assert_eq!(library.list(7, Some(mismatched)), Err(INVALID));

    let first = library.list(8, None).unwrap();
    library
        .uninstall(&encode_hex(next.sha256()), || Ok(()))
        .unwrap();
    assert_eq!(library.list(9, Some(cursor(&first))), Err(INVALID));
    let updated = library.list(10, None).unwrap();
    assert_ne!(updated["snapshot"], first["snapshot"]);
    assert_eq!(updated["total"], 64);
}

#[test]
fn large_indexes_are_bounded_by_real_package_directories() {
    let root = TestDirectory::new();
    let library = Library::open(&root.0).unwrap();
    let catalog = catalog(ekdys_core::MAX_JSON_BYTES / 67 + 1);
    let encoded = serde_json::to_vec(&catalog).unwrap();
    assert!(encoded.len() > ekdys_core::MAX_JSON_BYTES);
    library
        .selection
        .replace_checked(&encoded, &|| Ok(()))
        .unwrap();
    assert_eq!(library.catalog().err(), Some(INVALID));

    for digest in &catalog.packages[1..] {
        fs::create_dir(library.packages.join(digest)).unwrap();
    }
    let first = library.packages.join(&catalog.packages[0]);
    fs::write(&first, b"not a directory").unwrap();
    fs::create_dir(library.packages.join("unrelated")).unwrap();
    assert_eq!(library.catalog().err(), Some(INVALID));
    fs::remove_file(&first).unwrap();
    fs::create_dir(first).unwrap();
    assert_eq!(catalog_budget(&library.packages).unwrap(), encoded.len());
    assert_eq!(library.catalog().unwrap().packages, catalog.packages);
}

#[test]
fn pages_preserve_order_and_read_every_manifest_once_including_the_lookahead() {
    let catalog = catalog(370);
    let expected = catalog.packages.clone();
    let mut listing = Listing::start(catalog, true);
    let template = package(0).manifest().clone();
    let mut reads = 0;
    let mut offset = 0;
    let mut sequence = ekdys_core::MAX_SAFE_INTEGER;
    while offset < expected.len() {
        let page = listing
            .page(sequence, |digest| {
                assert_eq!(digest, expected[reads]);
                let mut manifest = template.clone();
                manifest.name = format!("dev.example.plugin-{reads}");
                reads += 1;
                Ok(manifest)
            })
            .unwrap();
        assert_eq!(page["offset"], offset);
        assert_eq!(page["sequence"], sequence);
        assert_eq!(page["cleanupPending"], true);
        let rows = page["plugins"].as_array().unwrap();
        assert!(!rows.is_empty());
        assert!(gui_frames::encode(&page).unwrap().len() <= MAX_CATALOG_RESPONSE + 4);
        for row in rows {
            assert_eq!(row["sha256"], expected[offset]);
            offset += 1;
        }
        if let Some(row) = &listing.next {
            assert_eq!(reads, offset + 1);
            let mut oversized = page;
            oversized["plugins"]
                .as_array_mut()
                .unwrap()
                .push(row.clone());
            assert_eq!(gui_frames::encode(&oversized), Err("gui_output_too_large"));
        }
        sequence -= 1;
    }
    assert_eq!(reads, expected.len());
}

#[test]
fn exact_frame_boundary_counts_the_sequence_and_cleanup_status() {
    let mut manifest = package(0).manifest().clone();
    let run = |manifest: &Manifest| {
        Listing::start(catalog(1), true)
            .page(ekdys_core::MAX_SAFE_INTEGER, |_| Ok(manifest.clone()))
    };
    let base = gui_frames::encode(&run(&manifest).unwrap()).unwrap().len() - 4;
    manifest
        .name
        .push_str(&"a".repeat(MAX_CATALOG_RESPONSE - base));
    assert_eq!(
        gui_frames::encode(&run(&manifest).unwrap()).unwrap().len(),
        MAX_CATALOG_RESPONSE + 4
    );
    manifest.name.push('x');
    assert_eq!(run(&manifest), Err("gui_output_too_large"));
}

#[test]
fn duplicate_plugin_names_are_rejected_across_pages() {
    let mut listing = Listing::start(catalog(130), false);
    let mut manifest = package(0).manifest().clone();
    let first = listing
        .page(1, |digest| {
            manifest.name = format!("dev.example.plugin-{digest}");
            Ok(manifest.clone())
        })
        .unwrap();
    assert!(listing.next.is_some());
    manifest.name = first["plugins"][0]["name"].as_str().unwrap().to_owned();
    assert_eq!(listing.page(2, |_| Ok(manifest.clone())), Err(INVALID));
}
