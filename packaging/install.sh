#!/usr/bin/env bash
# Installs hmtl (binary + desktop entry + icon) for the current user.
# Run from inside the extracted release archive, next to this script:
#   ./install.sh
# or from a clone of the repo (builds the binary with cargo first):
#   packaging/install.sh
set -euo pipefail

dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bin_dir="$HOME/.local/bin"
apps_dir="$HOME/.local/share/applications"
icon_dir="$HOME/.local/share/icons/hicolor/scalable/apps"

bin="$dir/hmtl"
if [ ! -f "$bin" ]; then
    repo="$(dirname "$dir")"
    if [ -f "$repo/Cargo.toml" ] && command -v cargo >/dev/null 2>&1; then
        echo "Building hmtl (cargo build --release)…"
        (cd "$repo" && cargo build --release --locked)
        bin="$repo/target/release/hmtl"
    else
        echo "error: hmtl binary not found next to this script ($dir)," >&2
        echo "       and no Rust toolchain/repo to build it from." >&2
        exit 1
    fi
fi

mkdir -p "$bin_dir" "$apps_dir" "$icon_dir"

# Copy then rename: overwriting the binary in place fails ("text file busy")
# while the app is running, which is the case when it updates itself.
install -m 755 "$bin" "$bin_dir/.hmtl.new"
mv -f "$bin_dir/.hmtl.new" "$bin_dir/hmtl"
install -m 644 "$dir/hmtl.svg" "$icon_dir/hmtl.svg"

# Launchers don't reliably inherit ~/.local/bin on $PATH, so point the
# installed entry at the absolute binary path.
sed -e "s|^Exec=.*|Exec=$bin_dir/hmtl|" "$dir/hmtl.desktop" > "$apps_dir/hmtl.desktop"
chmod 644 "$apps_dir/hmtl.desktop"

command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database "$apps_dir" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 &&
    gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true

echo "Installed to $bin_dir/hmtl"

case ":$PATH:" in
*":$bin_dir:"*) ;;
*)
    echo "Note: $bin_dir isn't on your \$PATH — add it in your shell's rc file"
    echo "  (e.g. export PATH=\"\$HOME/.local/bin:\$PATH\") to run 'hmtl' directly."
    ;;
esac

echo "Done. Run with: hmtl (or 'How Much Token Left' in your app launcher)"
