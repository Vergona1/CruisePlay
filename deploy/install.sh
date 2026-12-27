#!/bin/bash
# Installs CruisePlay on a Raspberry Pi 5 with Raspberry Pi OS trixie.
# Can be run again at any time: unchanged files stay, changed ones are replaced,
# files that were there before are kept in /var/lib/fordpilink-install/original.
# It never reboots and never makes the root file system read-only.
# deploy/README.md is the guide.
set -euo pipefail

DEPLOY=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO=$(dirname "$DEPLOY")
# shellcheck source=lib/text.sh
. "$DEPLOY/lib/text.sh"
# shellcheck source=lib/common.sh
. "$DEPLOY/lib/common.sh"

DEFAULT_STEPS="packages user config build modules udev sysctl network bluetooth audio compositor browser sudoers units usb-overlay boot-tuning enable"
OPTIONAL_STEPS="gpsd eeprom"

usage() {
    cat <<EOF
usage: sudo deploy/install.sh [options]

Steps, in order (all run unless --steps is given):
  $DEFAULT_STEPS
Only on request:
  $OPTIONAL_STEPS

  --steps a,b       run only these steps
  --skip a,b        leave these steps out
  --with a,b        run these on-request steps as well
  --prebuilt DIR    install carlinkd, carlink-shell, carlink-probe and
                    carlink-intent from DIR instead of building here
  --build-user NAME user that runs cargo (default: the user who called sudo)
  --jobs N          parallel compiler jobs (default 4)
  --no-librespot    build without the built-in Spotify Connect player
  --dock-width PX   space for the dock beside apps (default 148, for screens 882 high)
  --arm-freq MHZ    cap the CPU clock, for example 1500; "off" removes the cap
  --hdmi on|off     "off" disables both HDMI outputs to save a little power
  --aac on|off      "on" builds the AAC codec for the music of the phone from the
                    source of PipeWire. Read "AAC for the music of the
                    phone" in deploy/README.md first: licence, and what to test
  --wifi-country XX set the Wi-Fi country on the kernel command line
  --start           also start the services now
  --force           skip the check for a Pi 5 with trixie
  --dry-run         show what would happen, change nothing
EOF
}

STEPS=$DEFAULT_STEPS SKIP="" PREBUILT="" BUILD_USER=${SUDO_USER:-} JOBS=4
LIBRESPOT=1 WIFI_COUNTRY="" START=0 FORCE=0 ARM_FREQ="" HDMI="" AAC=""
DOCK_WIDTH=$(option_get DOCK_WIDTH)
# Not a choice of yours: earlier versions stored their default here.
[ "$DOCK_WIDTH" != 116 ] || DOCK_WIDTH=""

need_value() { [ $# -ge 2 ] && [ -n "$2" ] || die "$1 needs a value"; }
while [ $# -gt 0 ]; do
    case $1 in
        --steps) need_value "$@"; STEPS=${2//,/ }; shift ;;
        --skip) need_value "$@"; SKIP="$SKIP ${2//,/ }"; shift ;;
        --with) need_value "$@"; STEPS="$STEPS ${2//,/ }"; shift ;;
        --prebuilt) need_value "$@"; PREBUILT=$2; shift ;;
        --build-user) need_value "$@"; BUILD_USER=$2; shift ;;
        --jobs) need_value "$@"; JOBS=$2; shift ;;
        --no-librespot) LIBRESPOT=0 ;;
        --dock-width) need_value "$@"; DOCK_WIDTH=$2; shift ;;
        --arm-freq) need_value "$@"; ARM_FREQ=$2; shift ;;
        --hdmi) need_value "$@"; HDMI=$2; shift ;;
        --aac) need_value "$@"; AAC=$2; shift ;;
        --wifi-country) need_value "$@"; WIFI_COUNTRY=$2; shift ;;
        --start) START=1 ;;
        --force) FORCE=1 ;;
        --dry-run) DRY_RUN=1 ;;
        -h | --help) usage; exit 0 ;;
        *) usage >&2; die "unknown option: $1" ;;
    esac
    shift
done
DOCK_WIDTH=${DOCK_WIDTH:-148}
# An unpacked release brings its programs, so nothing is built there.
if [ -z "$PREBUILT" ] && [ -f "$REPO/VERSION" ] && [ -f "$REPO/bin/carlinkd" ]; then PREBUILT=$REPO/bin; fi

[[ $JOBS =~ ^[1-9][0-9]?$ ]] || die "--jobs must be 1 to 99"
[[ $DOCK_WIDTH =~ ^[0-9]{1,3}$ ]] || die "--dock-width must be 0 to 999"
[ -z "$ARM_FREQ" ] || [[ $ARM_FREQ =~ ^(off|1[0-9]{3}|2[0-4][0-9]{2})$ ]] || die "--arm-freq must be 1000 to 2499, or off"
[ -z "$HDMI" ] || [[ $HDMI =~ ^(on|off)$ ]] || die "--hdmi must be on or off"
[ -z "$AAC" ] || [[ $AAC =~ ^(on|off)$ ]] || die "--aac must be on or off"
[ -z "$WIFI_COUNTRY" ] || [[ $WIFI_COUNTRY =~ ^[A-Z]{2}$ ]] || die "--wifi-country must be two capital letters"
for s in $STEPS $SKIP; do
    [[ " $DEFAULT_STEPS $OPTIONAL_STEPS " == *" $s "* ]] || die "unknown step: $s"
done

wants() { [[ " $STEPS " == *" $1 "* && " $SKIP " != *" $1 "* ]]; }

preflight() {
    pretend && return 0
    [ "$FORCE" = 1 ] && return 0
    [ "$(uname -m)" = aarch64 ] || die "this is not a 64-bit Raspberry Pi (use --dry-run to look around)"
    grep -q '^VERSION_CODENAME=trixie' /etc/os-release || die "Raspberry Pi OS trixie is needed (--force to try anyway)"
    tr -d '\0' </proc/device-tree/model 2>/dev/null | grep -q 'Raspberry Pi 5' || die "this is not a Raspberry Pi 5 (--force to try anyway)"
}

# Also answers the question of dpkg about system files that we have changed: keep them.
APT_YES=(-y --no-remove --no-install-recommends -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold)

step_packages() {
    local pkgs=(
        # screen
        labwc wlr-randr chromium ffmpeg fonts-dejavu-core fonts-inter
        fonts-noto-color-emoji grim wlrctl
        libegl1 libgles2 libgl1-mesa-dri libwayland-client0 libwayland-egl1
        libwayland-cursor0 libxkbcommon0 libxkbcommon-x11-0
        # sound and phone; dbus-user-session gives the carlink user a session bus
        pipewire pipewire-pulse pipewire-bin wireplumber libspa-0.2-bluetooth
        rtkit bluez bluez-obexd dbus-user-session
        # system
        network-manager avahi-daemon sudo kmod libcap2-bin device-tree-compiler
        raspi-utils rpi-eeprom ca-certificates
    )
    if [ -z "$PREBUILT" ]; then pkgs+=(build-essential pkg-config cmake clang); else pkgs+=(curl bzip2); fi
    # A power cut may have stopped an earlier run: apt refuses everything until this is done.
    run env DEBIAN_FRONTEND=noninteractive dpkg --force-confdef --force-confold --configure -a
    run apt-get update
    # --no-remove: stop instead of taking something of yours away.
    run env DEBIAN_FRONTEND=noninteractive apt-get install "${APT_YES[@]}" "${pkgs[@]}"
}

step_user() {
    if pretend || ! id -u "$CARLINK_USER" >/dev/null 2>&1; then
        run useradd --system --user-group --home-dir /var/lib/carlink --no-create-home \
            --shell /usr/sbin/nologin --comment "CruisePlay services" "$CARLINK_USER"
    fi
    local g
    for g in video render input dialout bluetooth pipewire; do
        if pretend || getent group "$g" >/dev/null; then run usermod -aG "$g" "$CARLINK_USER"; fi
    done
    run install -d -m 0750 -o carlink -g carlink /var/lib/carlink
    # Made by carlink, not by root: "install -d -o" would hand over whatever a
    # symbolic link in there points to.
    run runuser -u "$CARLINK_USER" -- mkdir -p -m 0750 /var/lib/carlink/log
    run install -d -m 0755 -o root -g root /etc/carlink
    run install -d -m 0700 -o carlink -g carlink /etc/carlink/secrets
    # Starts the user manager (PipeWire, session bus) at boot without a login.
    run loginctl enable-linger "$CARLINK_USER"
}

step_config() {
    local conf=/etc/carlink/carlink.toml tmp
    put 0644 root:root "$DEPLOY/carlink.example.toml" /usr/share/doc/cruiseplay/carlink.example.toml
    if [ -e "$DEST$conf" ]; then
        say "kept: $conf"
        if [ -n "$PREBUILT" ] && [ -f "$PREBUILT/needs-openh264" ]; then
            say "OpenH264 Video Codec provided by Cisco Systems, Inc. To switch it off: encoder = \"external\" under [media] in that file"
        fi
        [ "$(toml_get shell spawn <"$DEST$conf")" = false ] ||
            warn "$conf: set spawn = false under [shell]; carlink-shell.service starts the UI"
        case $(toml_get general log_level <"$DEST$conf") in
            *debug* | *trace*) warn "$conf: log_level under [general] writes very much; use \"info\" for driving" ;;
        esac
        return 0
    fi
    tmp=$(mktemp)
    cat >"$tmp" <<EOF
# CruisePlay settings. Only what differs from the defaults. The keys are listed
# in /usr/share/doc/cruiseplay/carlink.example.toml, those without a default
# value (such as nav.home) in docs/ARCHITECTURE.md section 8. No API keys or
# passwords here: use "sudo cruiseplay key openai".

[shell]
# carlink-shell.service starts the UI.
spawn = false

[http]
# Address for "send to car" from the phone: http://<hostname>.local:8787
hostname = "$(hostname)"

[media]
# In the programs of a release: OpenH264 Video Codec provided by Cisco Systems, Inc.
# "external" switches it off, and ffmpeg makes the picture for the car, which needs more
# of the processor. "auto" switches it on again.
encoder = "auto"
EOF
    # Not in the manifest: from now on this file is the owner's.
    run install -D -m 0644 -o root -g root "$tmp" "$conf"
    if [ -n "$DEST" ]; then install -D -m 0644 "$tmp" "$DEST$conf"; fi
    rm -f "$tmp"
}

# As the build user, with its own home and a clean environment.
as_builder() { run runuser -u "$BUILD_USER" -- env HOME="$(getent passwd "$BUILD_USER" | cut -d: -f6)" CARGO_TARGET_DIR="$REPO/target" CARGO_BUILD_JOBS="$JOBS" "$@"; }

find_cargo() {
    local home c v
    home=$(getent passwd "$BUILD_USER" | cut -d: -f6)
    for c in "$home/.cargo/bin/cargo" /usr/bin/cargo; do
        [ -x "$c" ] || continue
        v=$(cd / && runuser -u "$BUILD_USER" -- env HOME="$home" "$c" --version 2>/dev/null | cut -d' ' -f2) || continue
        [ -n "$v" ] || continue
        if [ "$(printf '1.90.0\n%s\n' "$v" | sort -V | head -1)" = 1.90.0 ]; then echo "$c"; return 0; fi
    done
    return 1
}

OPENH264=/usr/local/lib/carlink/libopenh264.so

# The encoder of finished programs: they are passed on without it, because Cisco pays the
# fee for the H.264 patents only for its own library, and only when every device fetches
# that from Cisco. The version is the one whose source the programs would have inside.
cisco_openh264() {
    local file=libopenh264-2.7.0-linux-arm64.8.so dir
    local sum=9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82
    if pretend; then say "would fetch from Cisco: $OPENH264"; return 0; fi
    if echo "$sum  $OPENH264" | sha256sum -c --status 2>/dev/null; then return 0; fi
    dir=$(mktemp -d)
    if curl -fsSL --proto '=https' --retry 3 -m 120 -o "$dir/$file.bz2" "https://ciscobinary.openh264.org/$file.bz2" &&
        bunzip2 "$dir/$file.bz2" && echo "$sum  $dir/$file" | sha256sum -c --status; then
        put_ready 0644 root:root "$dir/$file" "$OPENH264"
        say "OpenH264 Video Codec provided by Cisco Systems, Inc."
    else
        warn "the picture encoder of Cisco did not come: ffmpeg does the work and needs more of the processor. Run the build step again with internet"
    fi
    rm -rf "$dir"
}

step_build() {
    local dir cargo features manifest=$REPO/crates/carlinkd/Cargo.toml b
    if [ -n "$PREBUILT" ]; then
        dir=$PREBUILT
    else
        dir=$REPO/target/release
        # Every binary comes out of one cargo call, so the features below reach the
        # libraries inside carlinkd as well.
        features=carlink-media/openh264
        [ "$LIBRESPOT" = 0 ] || features+=,carlink-apps/librespot
        # ARCHITECTURE section 9: a C-backed TLS provider for the real thing.
        if grep -q '^tls-native *=' "$manifest"; then
            features+=,carlinkd/tls-native
        else
            warn "carlinkd has no tls-native feature yet: this build uses the alpha rustls-rustcrypto TLS"
        fi
        if pretend; then
            cargo=cargo BUILD_USER=${BUILD_USER:-pi}
            as_builder() { run runuser -u "$BUILD_USER" -- "$@"; }
        else
            [ -n "$BUILD_USER" ] && [ "$BUILD_USER" != root ] || die "say who builds: --build-user pi"
            if ! cargo=$(find_cargo); then
                # trixie's own rustc is too old; its rustup package fetches the
                # current stable toolchain into the home directory of that user.
                run apt-get install -y --no-remove rustup
                as_builder rustup toolchain install stable --profile minimal
                as_builder rustup default stable
                cargo=$(find_cargo) || die "no Rust 1.90 or newer after installing rustup"
            fi
        fi
        say "building with $cargo as $BUILD_USER, features $features (this takes a while the first time)"
        as_builder "$cargo" build --release --locked --manifest-path "$REPO/Cargo.toml" \
            -p carlinkd -p carlink-shell -p carlink-usb -p carlink-apps -p carlink-media \
            --features "$features"
    fi
    if pretend; then
        say "would install: carlinkd, carlink-shell, carlink-probe, carlink-intent from $dir"
        [ ! -f "$dir/needs-openh264" ] || cisco_openh264
        return 0
    fi
    for b in carlinkd carlink-shell carlink-probe carlink-intent; do
        [ -f "$dir/$b" ] || die "$dir/$b is missing"
        # ELF header: 64-bit, machine 0xB7 = AArch64.
        [ "$(od -An -tx1 -N20 "$dir/$b" | tr -d ' \n' | sed -E 's/^7f454c4602.{26}(b700)$/\1/')" = b700 ] ||
            die "$dir/$b is not a 64-bit ARM program"
    done
    if [ -f "$dir/needs-openh264" ]; then cisco_openh264; else unput "$OPENH264"; fi
    put_ready 0755 root:root "$dir/carlink-shell" /usr/local/bin/carlink-shell
    put_ready 0755 root:root "$dir/carlink-probe" /usr/local/bin/carlink-probe
    put_ready 0755 root:root "$dir/carlink-intent" /usr/libexec/carlink-intent
    # configfs, FunctionFS mounts and the role switch (rawio: the USB port's
    # registers, crates/carlink-usb/src/dwc2.rs); the TAP and its sysctls;
    # setting the clock from GPS. Not passed on to the programs it starts.
    # 0750: these capabilities are nearly root, so only carlink may run it.
    put_ready 0750 root:carlink "$dir/carlinkd" /usr/local/bin/carlinkd \
        cap_sys_admin,cap_dac_override,cap_net_admin,cap_net_raw,cap_sys_time,cap_sys_rawio=ep
}

step_modules() {
    local f name tmp ncm=""
    [ ! -f "$DEST/etc/carlink/carlink.toml" ] || ncm=$(toml_get usb ncm <"$DEST/etc/carlink/carlink.toml")
    for f in "$DEPLOY"/modules-load.d/*.conf; do
        [ -e "$f" ] || die "no files in deploy/modules-load.d"
        put 0644 root:root "$f" "/etc/modules-load.d/$(basename "$f")"
    done
    tmp=$(mktemp)
    printf '# The virtual touchscreen of carlinkd.\nuinput\n' >"$tmp"
    put_ready 0644 root:root "$tmp" /etc/modules-load.d/carlink-input.conf
    rm -f "$tmp"
    for f in "$DEPLOY"/modprobe.d/*.conf; do
        [ -e "$f" ] || die "no files in deploy/modprobe.d"
        name=/etc/modprobe.d/$(basename "$f")
        if [ "$ncm" = kernel ] && grep -q '^blacklist cdc_ncm' "$f"; then
            unput "$name"
            say "left out: $name (usb.ncm is \"kernel\")"
        else
            put 0644 root:root "$f" "$name"
        fi
    done
    run systemctl restart systemd-modules-load.service || warn "some modules did not load; see: systemctl status systemd-modules-load"
}

step_udev() {
    put 0644 root:root "$DEPLOY/udev/70-carlink.rules" /etc/udev/rules.d/70-carlink.rules
    run udevadm control --reload
    run udevadm trigger --subsystem-match=misc --subsystem-match=tty
}

step_sysctl() {
    put 0644 root:root "$DEPLOY/sysctl/90-carlink.conf" /etc/sysctl.d/90-carlink.conf
    put 0644 root:root "$DEPLOY/journald/50-carlink.conf" /etc/systemd/journald.conf.d/50-carlink.conf
    run sysctl -q -p /etc/sysctl.d/90-carlink.conf || warn "some sysctls were refused"
    run install -d -m 2755 -o root -g systemd-journal /var/log/journal
    run systemctl restart systemd-journald
}

step_network() {
    local CHANGED=0
    put 0644 root:root "$DEPLOY/network/90-carlink.conf" /etc/NetworkManager/conf.d/90-carlink.conf
    # carlinkd chooses the network. Saving and removing one is done by carlink-intent.
    put 0644 root:root "$DEPLOY/polkit/50-carlink-wifi.rules" /etc/polkit-1/rules.d/50-carlink-wifi.rules
    put 0644 root:root "$DEPLOY/network/10-carlink-tap.link" /etc/systemd/network/10-carlink-tap.link
    put 0644 root:root "$DEPLOY/network/10-carlink-ncm.link" /etc/systemd/network/10-carlink-ncm.link
    # carlinkd answers mDNS on the car link itself; a second responder there
    # confuses the car.
    edit_file /etc/avahi/avahi-daemon.conf ini_set server allow-interfaces wlan0,eth0
    put 0644 root:root "$DEPLOY/systemd/keep-running/system.conf" /etc/systemd/system/avahi-daemon.service.d/50-carlink.conf
    run systemctl daemon-reload
    # "reload" keeps the Wi-Fi connection, and with it your SSH session, up.
    run systemctl reload NetworkManager
    restart_if_changed avahi-daemon
}

# From 5.86 on, BlueZ has a hands-free part of its own that competes with the one
# of PipeWire. Only a warning: which version is installed is the owner's choice.
check_bluez() { # <version of the Debian package>
    if [[ ! $1 =~ ^([0-9]+:)?([0-9]{1,4})\.([0-9]{1,4})([^0-9].*)?$ ]]; then
        say "the version of BlueZ could not be read, so it was not checked"
        return 0
    fi
    local major=$((10#${BASH_REMATCH[2]})) minor=$((10#${BASH_REMATCH[3]}))
    if [ "$major" -gt 5 ] || { [ "$major" = 5 ] && [ "$minor" -ge 86 ]; }; then
        warn "BlueZ $major.$minor competes with PipeWire for calls, they may have no sound; see Problems in deploy/README.md"
    fi
}

bluetooth_conf() {
    # 0x200408: audio service, hands-free device. The name comes from carlinkd.
    ini_set General Class 0x200408 | ini_set General FastConnectable true | ini_set Policy AutoEnable true
}
step_bluetooth() {
    local CHANGED=0
    # shellcheck disable=SC2016 # filled in by dpkg-query
    check_bluez "$(dpkg-query -W -f '${Version}' bluez 2>/dev/null || true)"
    edit_file /etc/bluetooth/main.conf bluetooth_conf
    put 0644 root:root "$DEPLOY/systemd/keep-running/system.conf" /etc/systemd/system/bluetooth.service.d/50-carlink.conf
    run systemctl daemon-reload
    run systemctl enable bluetooth
    restart_if_changed bluetooth
}

AAC_PLUGIN=/usr/local/lib/carlink/spa-0.2/bluez5/libspa-codec-bluez5-aac.so
AAC_DROPIN=/etc/systemd/user/wireplumber.service.d/60-carlink-aac.conf

# The SHA-256 that Debian names for the source of this version of PipeWire. Only versions
# whose codec was read and compiled are here; with any other one the phone keeps SBC.
pipewire_sha() { # <upstream version>
    case $1 in
        1.4.2) echo aa9098001e1bc2f7742140727e19bcd57812b686840923afda2be6c227b88bf0 ;;
        *) return 1 ;;
    esac
}

# Loads the plugin once, with everything that it needs, without the sound server.
aac_loads() { python3 -I -c 'import ctypes, sys; ctypes.CDLL(sys.argv[1]).spa_handle_factory_enum' "$1" 2>/dev/null; }

# Fetches everything first, so that a power cut meets the writing only for a moment.
aac_packages() { # <package>...
    run env DEBIAN_FRONTEND=noninteractive apt-get update || true
    run env DEBIAN_FRONTEND=noninteractive apt-get install "${APT_YES[@]}" --download-only "$@" &&
        run env DEBIAN_FRONTEND=noninteractive apt-get install "${APT_YES[@]}" "$@"
}

# Debian leaves this codec out because of the licence of its library, so nothing of it is
# in this repository. Every way out of here with an error leaves the sound as it was.
aac_build() { # <directory> <upstream version>
    local dir=$1 version=$2 sha src power
    # Bit 0: the supply is too low at this moment. Any other text says nothing about it.
    power=$(vcgencmd get_throttled 2>/dev/null) || power=""
    if [[ $power =~ ^throttled=(0x[0-9a-fA-F]+)$ ]] && ((BASH_REMATCH[1] & 1)); then say "AAC: the voltage is too low now, nothing was built"; return 1; fi
    sha=$(pipewire_sha "$version") || { say "AAC: not known for PipeWire ${version:-(not installed)}"; return 1; }
    if [ -n "$PREBUILT" ] && [ "$(cat "$PREBUILT/aac/pipewire-version" 2>/dev/null)" = "$version" ]; then
        aac_packages libfdk-aac2t64 ||
            { say "AAC: no package. Is there internet, and is the non-free part of Debian in the list of sources?"; return 1; }
        cp "$PREBUILT/aac/libspa-codec-bluez5-aac.so" "$dir/plugin.so" || return 1
        return 0
    fi
    aac_packages gcc libc6-dev curl bzip2 libfdk-aac-dev ||
        { say "AAC: no packages. Is there internet, and is the non-free part of Debian in the list of sources?"; return 1; }
    src=pipewire_$version.orig.tar.bz2
    curl -fsSL --proto '=https' -m 300 -o "$dir/$src" "https://deb.debian.org/debian/pool/main/p/pipewire/$src" || return 1
    echo "$sha  $dir/$src" | sha256sum -c --quiet - || { say "AAC: $src is not the file that Debian names"; return 1; }
    tar -xjf "$dir/$src" -C "$dir" "pipewire-$version/spa/include" "pipewire-$version/spa/plugins/bluez5" || return 1
    src=$dir/pipewire-$version/spa
    # What meson does with -Dbluez5-codec-aac=enabled (spa/plugins/bluez5/meson.build).
    gcc -shared -fPIC -O2 -std=gnu11 -fvisibility=hidden -fno-strict-aliasing \
        -D_GNU_SOURCE -DFASTPATH -DCODEC_PLUGIN -I"$src/include" -I"$src/plugins/bluez5" \
        "$src/plugins/bluez5/a2dp-codec-aac.c" "$src/plugins/bluez5/media-codecs.c" \
        -lfdk-aac -Wl,-z,defs -o "$dir/plugin.so" || return 1
}

# The AAC codec as the option says. After an update of PipeWire the next run builds it anew.
aac_codec() {
    local want dir version
    want=$(option_get AAC)
    case $AAC in on) want=1 ;; off) want="" ;; esac
    option_set AAC "$want"
    if [ "$want" != 1 ]; then
        unput "$AAC_DROPIN"
        unput "$AAC_PLUGIN"
        option_set AAC_FOR ""
        return 0
    fi
    if pretend; then
        say "would build: $AAC_PLUGIN"
        put 0644 root:root "$DEPLOY/audio/60-carlink-aac.conf" "$AAC_DROPIN"
        return 0
    fi
    # shellcheck disable=SC2016 # filled in by dpkg-query
    version=$(dpkg-query -W -f '${source:Upstream-Version}' libspa-0.2-bluetooth 2>/dev/null || true)
    if [ "$(option_get AAC_FOR)" != "$version" ] || ! aac_loads "$DEST$AAC_PLUGIN"; then
        dir=$(mktemp -d)
        if aac_build "$dir" "$version" && aac_loads "$dir/plugin.so"; then
            put_ready 0644 root:root "$dir/plugin.so" "$AAC_PLUGIN"
            option_set AAC_FOR "$version"
            say "AAC is ready for PipeWire $version. The phone uses it from the next start of the Pi."
        else
            warn "no AAC: the music of the phone goes on with SBC"
            unput "$AAC_DROPIN"
            unput "$AAC_PLUGIN"
            option_set AAC_FOR ""
            rm -rf "$dir"
            return 0
        fi
        rm -rf "$dir"
    fi
    put 0644 root:root "$DEPLOY/audio/60-carlink-aac.conf" "$AAC_DROPIN"
}

step_audio() {
    local home=/var/lib/carlink/.config u
    put 0644 carlink:carlink "$DEPLOY/audio/50-carlink-wireplumber.conf" $home/wireplumber/wireplumber.conf.d/50-carlink.conf
    put 0644 root:root "$DEPLOY/audio/50-carlink-wireplumber-others.conf" /etc/wireplumber/wireplumber.conf.d/50-carlink.conf
    put 0644 carlink:carlink "$DEPLOY/audio/50-carlink-pipewire.conf" $home/pipewire/pipewire.conf.d/50-carlink.conf
    for u in pipewire pipewire-pulse wireplumber; do
        put 0644 root:root "$DEPLOY/systemd/keep-running/user.conf" "/etc/systemd/user/$u.service.d/50-carlink.conf"
    done
    aac_codec
    # A session that already runs reads them now, the others when they start.
    run systemctl --user -M carlink@ daemon-reload || true
    run systemctl --global enable pipewire.socket pipewire-pulse.socket wireplumber.service
}

step_compositor() {
    if [ "$DOCK_WIDTH" = 148 ]; then option_set DOCK_WIDTH ""; else option_set DOCK_WIDTH "$DOCK_WIDTH"; fi
    local dock
    dock=$(toml_get apps.waydroid dock_px <"$DEST/etc/carlink/carlink.toml" 2>/dev/null || true)
    [ "${dock:-148}" = "$DOCK_WIDTH" ] ||
        warn "/etc/carlink/carlink.toml: dock_px under [apps.waydroid] is ${dock:-148}, but the dock is $DOCK_WIDTH wide; make them equal"
    put 0644 root:root "$DEPLOY/labwc/rc.xml" /etc/carlink/labwc/rc.xml
    put 0755 root:root "$DEPLOY/bin/compositor" /usr/libexec/carlink/compositor
    put 0755 root:root "$DEPLOY/bin/wait-wayland" /usr/libexec/carlink/wait-wayland
}

POLICIES=/etc/chromium/policies/managed

# The browser has the owner's Google account for YouTube. This file keeps its mail, files
# and the like closed in every window (crates/carlink-apps/src/browser_policy.rs). Chromium
# reads the whole folder by itself.
step_browser() {
    local file=$POLICIES/carlink-google.json f other
    if [ "$(toml_get apps google_account <"$DEST/etc/carlink/carlink.toml" 2>/dev/null || true)" = shared ]; then
        unput "$file"
        warn "google_account is \"shared\": everybody in the truck can open the mail and the files of the Google account in the browser"
        return 0
    fi
    if [ -e "$DEST$file" ] && ! in_manifest "$file"; then
        warn "$file is not from here and stays as it is: the mail and the files of the Google account may be open in the browser"
        return 0
    fi
    put 0644 root:root "$DEPLOY/chromium/carlink-google.json" "$file"
    # Chromium does not join lists: of two files with the same policy the last name counts.
    for f in "$DEST$POLICIES"/*; do
        other=${f#"$DEST"}
        if [ -f "$f" ] && [ "$other" != "$file" ] && grep -qE '"URL(Block|Allow)list"' "$f"; then
            warn "$other sets a list of websites too. Chromium takes each list from one file only, the one whose name comes last"
        fi
    done
    # Some builds of Chromium look elsewhere, and then the file does nothing.
    f=/usr/lib/chromium/chromium
    if ! pretend && [ -f "$f" ] && ! grep -aqF /etc/chromium/policies "$f"; then
        warn "this Chromium does not read $POLICIES: the mail and the files of the Google account are open in the browser"
    fi
}

step_sudoers() {
    local tmp
    tmp=$(mktemp)
    sed 's/\r$//' "$DEPLOY/sudoers/carlink-intent" >"$tmp"
    # A broken sudoers file locks everybody out of sudo: check before, and check
    # the whole set after.
    run visudo -c -q -f "$tmp" || { rm -f "$tmp"; die "deploy/sudoers/carlink-intent did not pass visudo, not installed"; }
    put_ready 0440 root:root "$tmp" /etc/sudoers.d/carlink-intent
    rm -f "$tmp"
    run visudo -c -q || { unput /etc/sudoers.d/carlink-intent; die "sudoers does not check out with our file, removed it again"; }
}

step_units() {
    local u
    put 0755 root:root "$DEPLOY/bin/probe-guard" /usr/libexec/carlink/probe-guard
    put 0755 root:root "$DEPLOY/bin/wifi-back" /usr/libexec/carlink/wifi-back
    put 0755 root:root "$DEPLOY/bin/cruiseplay" /usr/local/sbin/cruiseplay
    # The name of this command before the project was called CruisePlay.
    [ ! -e "$DEST/usr/local/sbin/fordpilink" ] ||
        put 0755 root:root "$DEPLOY/bin/cruiseplay" /usr/local/sbin/fordpilink
    for u in carlinkd carlink-compositor carlink-shell carlink-probe carlink-wifi-on carlink-mend carlink-mend-later; do
        put 0644 root:root "$DEPLOY/systemd/$u.service" "/etc/systemd/system/$u.service"
    done
    for u in system user; do
        put 0644 root:root "$DEPLOY/systemd/slices/weight.conf" "/etc/systemd/system/$u.slice.d/50-carlink.conf"
    done
    run systemctl daemon-reload
    for u in carlinkd carlink-compositor carlink-shell carlink-probe carlink-wifi-on carlink-mend carlink-mend-later; do
        run systemd-analyze verify "/etc/systemd/system/$u.service" || warn "systemd reports a problem in $u.service (see above)"
    done
}

step_usb_overlay() {
    local tmp dtb=/boot/firmware/bcm2712-rpi-5-b.dtb
    if pretend; then
        say "would build: /boot/firmware/overlays/carlink-dwc2.dtbo"
    else
        tmp=$(mktemp -d)
        dtc -q -@ -I dts -O dtb -o "$tmp/o.dtbo" "$DEPLOY/overlays/carlink-dwc2.dts" || die "dtc could not build the USB overlay"
        # Proves that the overlay applies to this Pi before the firmware tries.
        if [ -f "$dtb" ] && command -v fdtoverlay >/dev/null; then
            fdtoverlay -i "$dtb" -o "$tmp/merged.dtb" "$tmp/o.dtbo" || die "the USB overlay does not fit $dtb, config.txt not changed"
        fi
        put_ready 0755 root:root "$tmp/o.dtbo" /boot/firmware/overlays/carlink-dwc2.dtbo
        rm -rf "$tmp"
    fi
    # The stock "USB gadget mode" would occupy the USB controller.
    if pretend || systemctl cat rpi-usb-gadget.service >/dev/null 2>&1; then
        disable_unit rpi-usb-gadget.service
    fi
    write_config_txt
}

# Disables a unit and remembers that it was enabled, for uninstall.sh.
disable_unit() {
    if pretend; then run systemctl disable --now "$1"; return 0; fi
    [ "$(systemctl is-enabled "$1" 2>/dev/null || true)" = enabled ] || return 0
    mkdir -p "$STATE"
    grep -qxF "$1" "$STATE/disabled-units" 2>/dev/null || echo "$1" >>"$STATE/disabled-units"
    systemctl disable --now "$1"
    say "disabled: $1"
}

step_boot_tuning() {
    local u target
    option_set TUNING 1
    case $ARM_FREQ in '') ;; off) option_set ARM_FREQ "" ;; *) option_set ARM_FREQ "$ARM_FREQ" ;; esac
    case $HDMI in off) option_set NO_HDMI 1 ;; on) option_set NO_HDMI "" ;; esac
    # Without the overlay step our block would name a file that is not there.
    if [ -e "$DEST/boot/firmware/overlays/carlink-dwc2.dtbo" ] || pretend; then
        write_config_txt
    else
        warn "config.txt not changed: run the usb-overlay step first"
    fi
    # No splash: nobody sees it, and it runs before the services.
    local edits=(-console=serial0,115200 -splash +quiet)
    [ -z "$WIFI_COUNTRY" ] || edits+=("+cfg80211.ieee80211_regdom=$WIFI_COUNTRY")
    edit_file /boot/firmware/cmdline.txt cmdline_edit "${edits[@]}"
    # cups.service comes after its socket and path: disabling it takes them along,
    # and then they would not be remembered for uninstall.sh.
    # Whatever gives access from outside (SSH and so on) is deliberately not in this list.
    # cruiseplay-diag (from wifi/firstrun.sh) writes to the FAT boot partition in the
    # first nine minutes of every start: a power cut in the truck could damage it.
    for u in NetworkManager-wait-online.service apt-daily.timer apt-daily-upgrade.timer \
        man-db.timer ModemManager.service cups.socket cups.path cups.service cups-browsed.service \
        triggerhappy.service fordpilink-diag.service cruiseplay-diag.service; do
        disable_unit "$u"
    done
    if pretend; then
        run systemctl set-default multi-user.target
    else
        target=$(systemctl get-default)
        if [ "$target" != multi-user.target ]; then
            [ -f "$STATE/default-target" ] || echo "$target" >"$STATE/default-target"
            systemctl set-default multi-user.target
            say "the desktop no longer starts at boot (it was $target)"
        fi
        # First-boot provisioning is over; it costs seconds on every boot.
        if command -v cloud-init >/dev/null && [ ! -e /etc/cloud/cloud-init.disabled ]; then
            if cloud_init_done; then
                mkdir -p "$STATE"
                touch /etc/cloud/cloud-init.disabled "$STATE/cloud-init-disabled"
                say "disabled: cloud-init"
            else
                warn "cloud-init has not finished and stays on; see: cloud-init status --long"
            fi
        fi
    fi
}

step_gpsd() {
    run env DEBIAN_FRONTEND=noninteractive apt-get install "${APT_YES[@]}" gpsd
    # USB receivers are added by gpsd's own udev rules. OBD adapters are not:
    # udev/70-carlink.rules takes them out.
    run systemctl enable --now gpsd.socket
    say "to use the receiver, add to /etc/carlink/carlink.toml:"
    say "  [vehicle.gpsd]"
    say "  enabled = true"
}

step_eeprom() {
    local tmp root power
    if pretend; then say "would change the bootloader settings (PSU_MAX_CURRENT and others)"; return 0; fi
    power=$(vcgencmd get_throttled 2>/dev/null) || power=""
    if [[ $power =~ ^throttled=(0x[0-9a-fA-F]+)$ ]] && ((BASH_REMATCH[1] & 1)); then
        warn "the voltage is too low now: the bootloader stays as it is. Run this step again on a good power supply"
        return 0
    fi
    tmp=$(mktemp -d)
    rpi-eeprom-config >"$tmp/old"
    mkdir -p "$STATE/original"
    [ -e "$STATE/original/eeprom.conf" ] || cp "$tmp/old" "$STATE/original/eeprom.conf"
    root=$(findmnt -no SOURCE /)
    eeprom_conf "$root" <"$tmp/old" >"$tmp/new"
    if cmp -s "$tmp/old" "$tmp/new"; then
        say "bootloader settings are already right"
    else
        diff -u "$tmp/old" "$tmp/new" || true
        rpi-eeprom-config --apply "$tmp/new"
        REBOOT_NEEDED=1
        say "the bootloader is updated at the next boot: do that one on a good power supply"
    fi
    rm -rf "$tmp"
}
eeprom_conf() { # <root device>; spec 05 section 7
    local filter=(ini_set all PSU_MAX_CURRENT 3000)
    "${filter[@]}" | ini_set all POWER_OFF_ON_HALT 1 | ini_set all BOOT_UART 0 |
        ini_set all NET_INSTALL_ENABLED 0 | ini_set all NET_INSTALL_AT_POWER_ON 0 | ini_set all WAIT_FOR_POWER_BUTTON 0 |
        case $1 in
            # SD card only, and only when this system really runs from it.
            /dev/mmcblk0*) ini_set all BOOT_ORDER 0xf1 ;;
            *) cat ;;
        esac
}

step_enable() {
    # In probe mode too: it is what brings a Wi-Fi back that was switched off.
    run systemctl enable carlink-wifi-on
    # Not started now: they check what the last power cut has left, before others start.
    run systemctl enable carlink-mend carlink-mend-later
    # In probe mode the daemon stays off until "cruiseplay normal".
    if ! pretend && systemctl is-enabled --quiet carlink-probe 2>/dev/null; then
        warn "probe mode is on: carlinkd stays disabled (sudo cruiseplay normal)"
        run systemctl enable carlink-compositor carlink-shell
        return 0
    fi
    run systemctl enable carlinkd carlink-compositor carlink-shell
    if [ "$START" = 1 ]; then run systemctl restart carlink-compositor carlink-shell carlinkd; fi
}

need_root
preflight
for s in $DEFAULT_STEPS $OPTIONAL_STEPS; do
    wants "$s" || continue
    step "$s"
    "step_${s//-/_}"
done

# The power may go at any time after this.
pretend || sync

echo
if [ "$REBOOT_NEEDED" = 1 ]; then
    say "Boot files changed (originals: /boot/firmware/*.fordpilink-orig). Reboot when it suits you: sudo reboot"
fi
if wants build && old_version_runs; then
    say "The services still run the version they were started with. To use the installed one:"
    say "  sudo systemctl restart carlink-compositor carlink-shell carlinkd"
    say "Not in the truck: it cuts the power of the Pi when carlinkd restarts. There the next start does it."
elif wants enable; then
    if pretend || systemctl is-enabled --quiet carlinkd 2>/dev/null; then
        say "After the restart CruisePlay starts by itself, always."
    fi
    say "Next: sudo cruiseplay key openai, then the truck power test in deploy/README.md."
fi
