#!/bin/sh
set -eu

cd "$SRCROOT/../../.."
if command -v rustup >/dev/null 2>&1; then
    rustup=rustup
else
    rustup="$HOME/.cargo/bin/rustup"
fi
cargo_target_dir="$DERIVED_FILE_DIR/ekdys-rust"
toolchain=$(sed -n 's/^channel = "\([0-9.]*\)"$/\1/p' rust-toolchain.toml)
RUSTC=$("$rustup" which --toolchain "$toolchain" rustc)
export RUSTC
profile=release
profile_dir=release
if [ "$CONFIGURATION" = Debug ]; then
    profile=dev
    profile_dir=debug
fi

set --
for arch in $ARCHS; do
    case "$PLATFORM_NAME:$arch" in
        iphoneos:arm64) target=aarch64-apple-ios ;;
        iphonesimulator:arm64) target=aarch64-apple-ios-sim ;;
        iphonesimulator:x86_64) target=x86_64-apple-ios ;;
        *) echo "Unsupported iOS Rust target: $PLATFORM_NAME/$arch" >&2; exit 1 ;;
    esac
    "$rustup" run "$toolchain" cargo build \
        --locked --package ekdys-ios-bridge --profile "$profile" \
        --target "$target" --target-dir "$cargo_target_dir"
    set -- "$@" "$cargo_target_dir/$target/$profile_dir/libekdys_ios_bridge.a"
done
xcrun lipo -create "$@" -output "$SCRIPT_OUTPUT_FILE_0"
