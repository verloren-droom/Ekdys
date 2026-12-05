fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // This dedicated executable has no native plugin loader or public C ABI.
        // Keep QuickJS's unused exports and unreferenced dylibs out of its image.
        println!("cargo:rustc-link-arg-bin=ekdys-worker=-Wl,-no_exported_symbols");
        println!("cargo:rustc-link-arg-bin=ekdys-worker=-Wl,-dead_strip_dylibs");
    }
}
