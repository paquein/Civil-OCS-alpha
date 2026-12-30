#!/usr/bin/env bash
# Build the plugin and install it into Open CAD Studio's plugin folder.
# Restart Open CAD Studio afterwards to load the new build.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
id="io.github.paquein.civil"
dest="${XDG_CONFIG_HOME:-$HOME/.config}/OpenCADStudio/plugins/$id"

cd "$repo"
cargo build --release --locked -p civil_plugin -p civil_editor

rustc_version="$(rustc --version)"
acadrust_source="$(awk '/^name = "acadrust"$/ { getline; getline; sub(/^source = "/, ""); sub(/"$/, ""); print; exit }' Cargo.lock)"
[ -n "$acadrust_source" ] || { echo "acadrust source not found in Cargo.lock" >&2; exit 1; }

mkdir -p "$dest"
# Never write into the installed files: a running OCS has the .so mmapped, and
# overwriting it in place (same inode) crashes the plugin with SIGSEGV (#247).
# Write to a temp file in the same folder, then rename it over the old one
# (atomic, new inode; the running process keeps the old mapping).
cp target/release/libcivil_plugin.so "$dest/.libcivil_plugin.so.tmp"
mv -f "$dest/.libcivil_plugin.so.tmp" "$dest/libcivil_plugin.so"
sed -e "s|@RUSTC_VERSION@|$rustc_version|" -e "s|@ACADRUST_SOURCE@|$acadrust_source|" \
    crates/civil_plugin/plugin.toml > "$dest/.plugin.toml.tmp"
mv -f "$dest/.plugin.toml.tmp" "$dest/plugin.toml"
# The alignment editor window, beside the plugin: `RD_ALIGNWINDOW` finds it
# there. Written to a temp file and renamed for the same reason as the .so.
cp target/release/civil-editor "$dest/.civil-editor.tmp"
chmod +x "$dest/.civil-editor.tmp"
mv -f "$dest/.civil-editor.tmp" "$dest/civil-editor"

# The other three ribbon tabs used to be one companion plugin each (the
# host gave a plugin one tab until API v31); Civil-OCS shows them itself
# now, so remove any old companion folders, or their tabs would show twice.
for tab in design analyze output; do
    rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/OpenCADStudio/plugins/$id.$tab"
done

# Copy the three files the user's laptop tests with into the folder synced to
# it. A missing folder or a failed copy only warns: the install itself stands.
[ -x "$repo/tools/sync_laptop.sh" ] && { "$repo/tools/sync_laptop.sh" "$dest" "$HOME/Projects/Laptop Plugin" || true; }

echo "Installed to $dest"
echo "  rustc:    $rustc_version"
echo "  acadrust: $acadrust_source"
echo 'Restart Open CAD Studio to load it.'
