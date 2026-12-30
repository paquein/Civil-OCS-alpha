#!/usr/bin/env bash
# Run every headless smoke (tools/smoke_*.py) against one Open CAD Studio
# AppImage and print a pass/fail line each, then the count.
#
#   tools/run_smokes.sh [AppImage] [work dir] [jobs]
#
# Defaults: ~/Applications/OpenCADStudio.AppImage, ~/.cache/civil-smokes, 4.
# Build first: cargo build --release -p civil_plugin -p civil_editor.
# Each smoke gets its own isolated config under the work dir and its log in
# <work dir>/logs/<name>.log. The windows some smokes open go to the test
# display (tools/testenv.py), never the user's screen. Exits non-zero when a
# smoke failed.
set -uo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
app="${1:-$HOME/Applications/OpenCADStudio.AppImage}"
work="${2:-$HOME/.cache/civil-smokes}"
jobs="${3:-4}"
so="$repo/target/release/libcivil_plugin.so"
toml="$repo/crates/civil_plugin/plugin.toml"

[ -f "$so" ] || { echo "no $so: build the plugin first" >&2; exit 2; }
[ -f "$app" ] || { echo "no AppImage at $app" >&2; exit 2; }
mkdir -p "$work/logs"
rm -f "$work"/logs/*.result

one() {
    name="$(basename "$1" .py)"; name="${name#smoke_}"
    timeout 600 python -I "$1" "$2" "$3/$name" "$4" "$5" > "$3/logs/$name.log" 2>&1
    echo "$?" > "$3/logs/$name.result"
}
export -f one

# Two smokes take files a driven composer run makes (see their Usage lines)
# and are run by hand: check2_rehearsal and corridor_composer.
printf '%s\0' "$repo"/tools/smoke_*.py |
    grep -zv 'smoke_check2_rehearsal\.py$\|smoke_corridor_composer\.py$' |
    xargs -0 -P "$jobs" -I{} bash -c 'one "$@"' _ {} "$app" "$work" "$so" "$toml"

pass=0; fail=0
for r in "$work"/logs/*.result; do
    name="$(basename "$r" .result)"
    if [ "$(cat "$r")" = 0 ]; then
        pass=$((pass + 1))
    else
        fail=$((fail + 1))
        echo "FAIL $name (exit $(cat "$r"); $work/logs/$name.log)"
    fi
done
echo "$pass/$((pass + fail)) smokes pass"
[ "$fail" = 0 ]
