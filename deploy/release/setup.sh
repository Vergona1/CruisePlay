#!/bin/bash
# Installs this release of CruisePlay on a Raspberry Pi 5 with Raspberry Pi OS trixie:
#   sudo bash setup.sh && sudo reboot
# It sets up the programs and all settings of the Pi, also those for the start. Options of
# deploy/install.sh can follow, for example --dry-run or --skip eeprom.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
sha256sum -c --quiet SHA256SUMS || { echo "error: this copy is damaged. Copy or download it again" >&2; exit 1; }
echo "CruisePlay $(cat VERSION)"
exec bash deploy/install.sh --prebuilt "$PWD/bin" --with eeprom "$@"
