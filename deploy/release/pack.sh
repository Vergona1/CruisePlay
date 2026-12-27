#!/bin/bash
# Packs finished programs, the installer and the licences into one file for the Pi:
#   pack.sh <version> <folder with the programs> <file with the licences> <output folder>
# The programs must be built with carlink-media/openh264-library: with the encoder inside
# they are only for your own Pi. Refuses programs that hold a path of somebody's own PC.
set -euo pipefail
[ $# = 4 ] || { sed -n '2,5s/^# //p' "$0"; exit 2; }
[[ $1 =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[a-z0-9.]+)?$ ]] || { echo "error: the version must look like v0.1.0" >&2; exit 1; }
repo=$(cd "$(dirname "$0")/../.." && pwd)
bins=$(cd "$2" && pwd) out=$(mkdir -p "$4" && cd "$4" && pwd)
[ -s "$3" ] || { echo "error: no licences in $3" >&2; exit 1; }
[ -z "$(git -C "$repo" status --porcelain)" ] || { echo "error: there are changes that are not committed" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
top=$tmp/cruiseplay-$1
mkdir -p "$top/bin"
git -C "$repo" archive HEAD deploy android/location-helper crates/carlinkd/Cargo.toml LICENSE.md | tar -xf - -C "$top"
rm -rf "$top/deploy/tests" "$top/deploy/release"
cp "$repo/deploy/release/setup.sh" "$top/"
{
    cat "$3"
    printf '\n%078d\n' 0 | tr 0 =
    printf 'OpenH264 Video Codec provided by Cisco Systems, Inc.\n'
    printf 'It is not in this file: the installer fetches it from Cisco. The line "encoder" under [media]\n'
    printf 'in /etc/carlink/carlink.toml, switches it off ("external") and on again ("auto").\n\n'
    cat "$repo/deploy/release/openh264-binary-license.txt"
} >"$top/THIRD-PARTY-LICENSES.txt"
for b in carlinkd carlink-shell carlink-probe carlink-intent; do
    # Homes of people on Windows, macOS and Linux. The build in a container has /root.
    if grep -aqE '[A-Za-z]:[\\/]+(Users|Documents)[\\/]|/Users/[A-Za-z0-9._-]+/|/home/[A-Za-z0-9._-]+/\.(cargo|rustup)' "$bins/$b"; then
        echo "error: $b holds a path of the PC that built it. Build it with --remap-path-prefix" >&2
        exit 1
    fi
    if grep -aqF '[OpenH264]' "$bins/$b"; then
        echo "error: $b has the OpenH264 encoder inside" >&2
        exit 1
    fi
    install -m 0755 "$bins/$b" "$top/bin/$b"
done
: >"$top/bin/needs-openh264"
printf '%s (%s)\n' "$1" "$(git -C "$repo" rev-parse --short=12 HEAD)" >"$top/VERSION"
(cd "$top" && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum >SHA256SUMS)
tar -C "$tmp" --owner=0 --group=0 --numeric-owner -czf "$out/cruiseplay-pi5.tar.gz" "cruiseplay-$1"
(cd "$out" && sha256sum cruiseplay-pi5.tar.gz >cruiseplay-pi5.tar.gz.sha256)
ls -l "$out"
