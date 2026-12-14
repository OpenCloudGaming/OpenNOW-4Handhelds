#!/usr/bin/env bash
# Builds OpenNOW for a handheld target (defaults to R36S / RK3326, dArkOS).
# Usage: ./build.sh [r36s|trimui|--device <r36s|trimui>]
# The result is OpenNOW.sh plus opennow/.
#
# Requires rustup, cargo-zigbuild, and Zig:
#   rustup target add aarch64-unknown-linux-gnu
#   brew install zig  (or: python3 -m pip install --user ziglang)
#   cargo install cargo-zigbuild --locked

set -euo pipefail

case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
        echo "On Windows, run: build.bat" >&2
        exit 1
        ;;
esac

if [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi

device="r36s"
while [[ $# -gt 0 ]]; do
    case "$1" in
        r36s|trimui)
            device="$1"
            shift
            ;;
        --device)
            if [[ $# -lt 2 ]]; then
                echo "Missing value for --device (expected r36s or trimui)" >&2
                exit 1
            fi
            device="$2"
            shift 2
            ;;
        --device=*)
            device="${1#--device=}"
            shift
            ;;
        -h|--help)
            echo "Usage: $0 [r36s|trimui|--device <r36s|trimui>]"
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            echo "Usage: $0 [r36s|trimui|--device <r36s|trimui>]" >&2
            exit 1
            ;;
    esac
done

root="$(cd "$(dirname "$0")" && pwd)"
target="aarch64-unknown-linux-gnu"

case "$device" in
    r36s)
        glibc="${OPENNOW_GLIBC:-2.36}"
        dist="${OPENNOW_BUILD_ROOT:-$root/build}"
        stream_config="$root/opennow-handheld/stream.json"
        ;;
    trimui)
        glibc="${OPENNOW_GLIBC:-2.31}"
        dist="${OPENNOW_BUILD_ROOT:-$root/build-trimui}"
        stream_config="$root/opennow-handheld/stream.trimui.json"
        ;;
    *)
        echo "Unsupported device: $device (expected r36s or trimui)" >&2
        exit 1
        ;;
esac

out="$dist/opennow"
cache="${OPENNOW_CACHE_ROOT:-$root/.cache/OpenNOW-4Handhelds}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$cache/target}"

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo is not installed. Install rustup, then: rustup target add $target" >&2
    exit 1
fi

zig_target="$target"
if command -v cargo-zigbuild >/dev/null 2>&1; then
    zig_target="${target}.${glibc}"
    build_cmd=(cargo zigbuild)
    if [[ "$(uname -s)" == "Darwin" ]]; then
        export PKG_CONFIG_LIBDIR="${PKG_CONFIG_LIBDIR:-/nonexistent}"
        export PKG_CONFIG_PATH=""
        if [[ -z "${SDL2_TOOLCHAIN:-}" ]]; then
            mkdir -p "$cache/cmake"
            sdl2_toolchain="$cache/cmake/sdl2-aarch64-linux.cmake"
            cat > "$sdl2_toolchain" <<'EOF'
if(DEFINED ENV{CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_gnu})
  include("$ENV{CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_gnu}")
endif()
set(CMAKE_FIND_ROOT_PATH "/nonexistent")
set(CMAKE_IGNORE_PREFIX_PATH "/opt/homebrew;/usr/local;/opt/X11")
set(CMAKE_C_STANDARD 99)
EOF
            export SDL2_TOOLCHAIN="$sdl2_toolchain"
        fi
    fi
else
    machine="$(uname -m)"
    if [[ "$(uname -s)" != "Linux" ]] || [[ "$machine" != "aarch64" && "$machine" != "arm64" ]]; then
        echo "cargo-zigbuild is required to cross-compile for $device." >&2
        echo "  cargo install cargo-zigbuild --locked" >&2
        echo "  python3 -m pip install --user ziglang" >&2
        exit 1
    fi
    build_cmd=(cargo build)
fi

build_one() {
    local manifest="$1"
    shift
    "${build_cmd[@]}" --release --manifest-path "$manifest" --target "$zig_target" "$@"
}

# Handheld targets have no desktop keyring; sessions persist in the core's private session file.
build_one "$root/opennow-core/Cargo.toml" --no-default-features --bin opennow-core
build_one "$root/opennow-streamer/Cargo.toml" -p opennow-streamer-ffi
build_one "$root/opennow-handheld/Cargo.toml"

release="$CARGO_TARGET_DIR/$target/release"
mkdir -p "$out/libraries"
cp -f "$release/opennow-handheld" "$release/opennow-core" "$out/"
cp -f "$release/libopennow_streamer_ffi.so" "$out/libraries/"
find "$out" -maxdepth 1 -type f -name '*.so*' -delete

license_args=(--root "$root" --out "$out/licenses")
if [[ "$device" == "r36s" ]]; then
    for lib in librockchip_mpp.so.0 librockchip_mpp.so.1 librockchip_vpu.so.0 librockchip_vpu.so.1; do
        cp -f "$root/third_party/$lib" "$out/libraries/"
    done
else
    rm -f "$out/libraries"/librockchip_*.so*
    license_args+=(--no-bundled-licenses)
fi

sed 's/\r$//' "$root/opennow-handheld/OpenNOW.sh" > "$dist/OpenNOW.sh"
chmod +x "$dist/OpenNOW.sh" "$out/opennow-handheld" "$out/opennow-core"
if [[ ! -f "$out/stream.json" ]]; then
    cp "$stream_config" "$out/stream.json"
fi
python3 "$root/scripts/collect_licenses.py" "${license_args[@]}"
echo "$device ports folder ($zig_target): $dist"
