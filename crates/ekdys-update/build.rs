fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-env=EKDYS_UPDATE_TARGET={}",
        std::env::var("TARGET").expect("Cargo target")
    );
}
