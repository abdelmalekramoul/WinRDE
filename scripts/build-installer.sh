#!/usr/bin/env bash
# Cross-build the self-contained Windows x64/MSVC installer from Linux.
# Usage: bash scripts/build-installer.sh [--help]
set -Eeuo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="x86_64-pc-windows-msvc"

usage() {
    cat <<'EOF'
Build the self-contained WinRust installer for Windows x64/MSVC.

Usage: bash scripts/build-installer.sh [--help]

Outputs:
  target/WinRust-Setup.exe
  target/WinRust.exe

On NixOS, missing cross-build tools are supplied temporarily through nix shell.
EOF
}

if [[ "${1:-}" == --help || "${1:-}" == -h ]]; then
    usage
    exit 0
elif [[ $# -gt 0 ]]; then
    echo "error: unknown argument '$1'" >&2
    usage >&2
    exit 2
fi

# Re-enter a temporary Nix environment when cross-build tools are not on PATH.
if ! command -v cargo-xwin >/dev/null 2>&1 || ! command -v llvm-rc >/dev/null 2>&1 || ! command -v cc >/dev/null 2>&1 || ! command -v clang-cl >/dev/null 2>&1; then
    if [[ "${WINRUST_NIX_BUILD:-}" == 1 ]]; then
        echo "error: cargo-xwin, llvm-rc, cc or clang-cl is still missing inside the Nix shell" >&2
        exit 1
    fi
    if ! command -v nix >/dev/null 2>&1; then
        echo "error: missing cross-build tools (cargo-xwin, LLVM llvm-rc and a C compiler); install them or run on NixOS with nix" >&2
        exit 1
    fi
    exec nix shell nixpkgs#cargo-xwin nixpkgs#llvm nixpkgs#gcc nixpkgs#llvmPackages.clang-unwrapped \
        --command env WINRUST_NIX_BUILD=1 bash "$ROOT/scripts/build-installer.sh"
fi

for tool in cargo rustc sha256sum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' is not on PATH" >&2
        exit 1
    fi
done

LLVM_RC_DIR="$(dirname "$(command -v llvm-rc)")"
export PATH="$LLVM_RC_DIR:$PATH"
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER="$(command -v clang-cl)"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER

# Keep host build scripts on bfd; some Nix rustc wrappers point to a stale lld path.
WINRUST_REAL_RUSTC="$(command -v rustc)"
export WINRUST_REAL_RUSTC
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

echo "[1/4] Building workspace plugins for $TARGET..."
cargo-xwin build --release --target "$TARGET" --workspace --exclude plugin-launcher

echo "[2/4] Building standalone rust-search crate..."
cargo-xwin build --manifest-path plugins/rust-search/Cargo.toml --release --target "$TARGET"

mkdir -p payload
while IFS= read -r line || [[ -n "$line" ]]; do
    line="${line%%#*}"
    [[ "$line" =~ ^[[:space:]]*$ ]] && continue
    if [[ "$line" != *=* ]]; then
        echo "error: invalid entry in payload.txt: $line" >&2
        exit 1
    fi
    name="$(echo "${line%%=*}" | xargs)"
    source="$(echo "${line#*=}" | xargs)"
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

echo "[3/4] Embedding payload and building installer..."
cargo-xwin build --release --target "$TARGET" -p plugin-launcher

installer="target/$TARGET/release/plugin-launcher.exe"
if [[ ! -f "$installer" ]]; then
    echo "error: installer build did not produce $installer" >&2
    exit 1
fi
if [[ "$(od -An -tx1 -N2 "$installer" | tr -d '[:space:]')" != "4d5a" ]]; then
    echo "error: output is not a Windows PE executable (missing MZ header)" >&2
    exit 1
fi

mkdir -p target
cp -- "$installer" target/WinRust.exe
cp -- "$installer" target/WinRust-Setup.exe

echo "[4/4] Build complete:"
ls -lh target/WinRust.exe target/WinRust-Setup.exe
sha256sum target/WinRust-Setup.exe
