#!/bin/bash
# Fetches the newest release of CruisePlay from GitHub and installs it:
#   curl -fsSL https://raw.githubusercontent.com/Vergona1/CruisePlay/main/deploy/release/get.sh | sudo bash
# Options for the installer come after "sudo bash -s --".
set -euo pipefail

# In a function, so that nothing runs when the download of this script breaks off.
main() {
    local from=https://github.com/Vergona1/CruisePlay/releases/latest/download file=cruiseplay-pi5.tar.gz tmp to=/opt/cruiseplay
    [ "$(id -u)" = 0 ] || { echo "error: run this with sudo" >&2; exit 1; }
    tmp=$(mktemp -d)
    # shellcheck disable=SC2064 # the folder is known now
    trap "rm -rf '$tmp'" EXIT
    echo "Fetching CruisePlay..."
    curl -fL --proto '=https' --retry 3 -o "$tmp/$file" "$from/$file"
    curl -fsSL --proto '=https' --retry 3 -o "$tmp/$file.sha256" "$from/$file.sha256"
    (cd "$tmp" && sha256sum -c --quiet "$file.sha256")
    mkdir "$tmp/new"
    tar -xzf "$tmp/$file" -C "$tmp/new" --strip-components=1 --no-same-owner
    # Stays there for uninstall.sh and for single steps later.
    rm -rf "$to.new"
    cp -r "$tmp/new" "$to.new"
    rm -rf "$to"
    mv "$to.new" "$to"
    bash "$to/setup.sh" "$@" </dev/null
}
main "$@"
