#!/usr/bin/env bash
# Removes what install.sh installed. Your config (~/.config/hmtl/) is left alone.
set -euo pipefail

bin_dir="$HOME/.local/bin"
apps_dir="$HOME/.local/share/applications"
icon_dir="$HOME/.local/share/icons/hicolor/scalable/apps"

removed=0
for f in "$bin_dir/hmtl" "$apps_dir/hmtl.desktop" "$icon_dir/hmtl.svg"; do
    if [ -e "$f" ]; then
        rm -f "$f"
        echo "Removed $f"
        removed=1
    fi
done

command -v update-desktop-database >/dev/null 2>&1 &&
    update-desktop-database "$apps_dir" 2>/dev/null || true

if [ "$removed" -eq 0 ]; then
    echo "Nothing installed by install.sh was found."
else
    echo "Done. Your config at ~/.config/hmtl/ was left in place."
fi
