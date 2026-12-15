#!/usr/bin/env bash
# Cross-build the complete Windows x64/MSVC installer from Linux using cargo-xwin.
# Usage: bash scripts/build-windows.sh
set -Eeuo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="x86_64-pc-windows-msvc"

# Re-enter a temporary Nix environment when the cross-build tools are not on PATH.
if ! command -v cargo-xwin >/dev/null 2>&1 || ! command -v llvm-rc >/dev/null 2>&1 || ! command -v cc >/dev/null 2>&1 || ! command -v clang-cl >/dev/null 2>&1; then
    if [[ "${WINRUST_NIX_BUILD:-}" == 1 ]]; then
        echo "error: cargo-xwin, llvm-rc, cc or clang-cl is still missing inside the Nix shell" >&2
        exit 1
    fi
    if ! command -v nix >/dev/null 2>&1; then
        cat >&2 <<'EOF'
error: missing cross-build tools. Install cargo-xwin, LLVM (llvm-rc) and a C compiler,
or run this script on NixOS with nix available.
EOF
        exit 1
    fi
    exec nix shell nixpkgs#cargo-xwin nixpkgs#llvm nixpkgs#gcc nixpkgs#llvmPackages.clang-unwrapped \
        --command env WINRUST_NIX_BUILD=1 bash "$ROOT/scripts/build-windows.sh" "$@"
fi

for tool in cargo rustc sha256sum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' is not on PATH" >&2
        exit 1
    fi
done

export PATH="$(dirname "$(command -v llvm-rc)"):$PATH"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER="$(command -v clang-cl)"

# This host's rustup toolchain has an lld wrapper pointing at a stale Nix store
# path. Use bfd only for host build scripts/proc-macros; leave MSVC target links
# untouched. The temporary wrapper is removed when this script exits.
export WINRUST_REAL_RUSTC="$(command -v rustc)"
RUSTC_WRAPPER_DIR="$(mktemp -d)"
trap 'rm -rf -- "$RUSTC_WRAPPER_DIR"' EXIT
cat > "$RUSTC_WRAPPER_DIR/rustc-host-linker" <<'EOF'
#!/usr/bin/env bash
set -e
previous=""
if [[ "${1:-}" == "$WINRUST_REAL_RUSTC" ]]; then
    shift
fi
for arg in "$@"; do
    case "$arg" in
        -V|--version|-vV|--print|--print=*)
            exec "$WINRUST_REAL_RUSTC" "$@"
            ;;
        --target=*)
            [[ "$arg" == --target=x86_64-pc-windows-msvc ]] && exec "$WINRUST_REAL_RUSTC" "$@"
            ;;
        x86_64-pc-windows-msvc)
            [[ "$previous" == --target ]] && exec "$WINRUST_REAL_RUSTC" "$@"
            ;;
    esac
    previous="$arg"
done
exec "$WINRUST_REAL_RUSTC" "$@" -C link-arg=-fuse-ld=bfd
EOF
chmod +x "$RUSTC_WRAPPER_DIR/rustc-host-linker"
export RUSTC="$RUSTC_WRAPPER_DIR/rustc-host-linker"

cd "$ROOT"

echo "Building workspace (excluding launcher) for $TARGET..."
cargo-xwin build --release --target "$TARGET" --workspace --exclude plugin-launcher

echo "Building standalone rust-search crate for $TARGET..."
cargo-xwin build --manifest-path plugins/rust-search/Cargo.toml --release --target "$TARGET"

mkdir -p payload
while IFS= read -r line || [[ -n "$line" ]]; do
    line="${line%%#*}"
    [[ "$line" =~ ^[[:space:]]*$ ]] && continue
    if [[ "$line" != *=* ]]; then
        echo "error: invalid entry in payload.txt: $line" >&2
        exit 1
    fi
    name="${line%%=*}"
    source="${line#*=}"
    name="$(echo "$name" | xargs)"
    source="$(echo "$source" | xargs)"
    case "$source" in
        plugins/rust-search/target/release/*)
            source="plugins/rust-search/target/$TARGET/release/${source##*/}"
            ;;
        target/release/*)
            source="target/$TARGET/release/${source##*/}"
            ;;
        *)
            echo "error: unexpected payload source path '$source' in payload.txt" >&2
            exit 1
            ;;
    esac
    if [[ ! -f "$source" ]]; then
        echo "error: built payload is missing: $source" >&2
        exit 1
    fi
    cp -- "$source" "payload/$name"
done < payload.txt

echo "Building self-contained installer..."
cargo-xwin build --release --target "$TARGET" -p plugin-launcher

installer="target/$TARGET/release/plugin-launcher.exe"
if [[ ! -f "$installer" ]]; then
    echo "error: installer build did not produce $installer" >&2
    exit 1
fi
# Windows PE executables start with the DOS MZ signature.
if [[ "$(od -An -tx1 -N2 "$installer" | tr -d ' \n')" != "4d5a" ]]; then
    echo "error: output is not a valid Windows PE executable (missing MZ header)" >&2
    exit 1
fi

cp -- "$installer" target/WinRust.exe
cp -- "$installer" target/WinRust-Setup.exe

echo "Build complete:"
ls -lh target/WinRust.exe target/WinRust-Setup.exe
sha256sum target/WinRust.exe
