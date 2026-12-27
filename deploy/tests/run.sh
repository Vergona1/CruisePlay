#!/bin/bash
# Checks of the install scripts that need neither root nor a Pi:
#   bash deploy/tests/run.sh
# Runs the text edits against sample files, then the whole installer and
# uninstaller against an empty directory tree (FPL_DESTDIR). When shellcheck,
# dtc, visudo, xmllint or systemd-analyze exist they are used too.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
. lib/text.sh

fails=0
check() { # <name> <expected> <actual>
    if [ "$2" = "$3" ]; then echo "ok    $1"; else
        echo "FAIL  $1"; diff <(printf '%s\n' "$2") <(printf '%s\n' "$3") || true; fails=$((fails + 1))
    fi
}
check_ok() { local n=$1; shift; if "$@"; then echo "ok    $n"; else echo "FAIL  $n"; fails=$((fails + 1)); fi; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for f in install.sh uninstall.sh waydroid-setup.sh lib/*.sh bin/* tests/run.sh release/*.sh wifi/firstrun.sh; do
    check_ok "bash -n $f" bash -n "$f"
done
for f in $(git ls-files -co --exclude-standard . 2>/dev/null | grep -vE '\.ps1$|^carlink.example.toml$'); do
    if [ -f "$f" ] && grep -q $'\r' "$f"; then check "no CR in $f" none CR; fi
done

config='# stock
dtparam=audio=on
dtoverlay=vc4-kms-v3d
dtoverlay=dwc2,dr_mode=peripheral
[cm5]
dtoverlay=dwc2,dr_mode=host
[all]
dtoverlay=dwc2
dtoverlay=dwc2x'
once=$(config_txt_apply $'dtoverlay=carlink-dwc2\narm_freq=1500' <<<"$config")
check "config.txt twice = once" "$once" "$(config_txt_apply $'dtoverlay=carlink-dwc2\narm_freq=1500' <<<"$once")"
check "config.txt strip restores" "$config" "$(config_txt_strip <<<"$once")"
check "config.txt [cm5] line kept" 1 "$(grep -c '^dtoverlay=dwc2,dr_mode=host' <<<"$once")"
check "config.txt own dwc2 lines off" 2 "$(grep -c '^#fordpilink-off# dtoverlay=dwc2' <<<"$once")"
check "config.txt HDMI line kept" 1 "$(grep -c '^dtoverlay=vc4-kms-v3d$' <<<"$once")"
check "config.txt block is in [all]" "[all]" "$(grep -A1 '^# BEGIN fordpilink' <<<"$once" | tail -1)"
hdmi=$(config_txt_apply 'dtoverlay=vc4-kms-v3d,nohdmi' <<<"$config")
check "config.txt HDMI swapped" 1 "$(grep -c '^dtoverlay=vc4-kms-v3d' <<<"$hdmi")"

line='console=serial0,115200 console=tty1 root=PARTUUID=x-02 rootwait splash plymouth.ignore-serial-consoles cfg80211.ieee80211_regdom=GB'
want='console=tty1 root=PARTUUID=x-02 rootwait plymouth.ignore-serial-consoles quiet cfg80211.ieee80211_regdom=US'
got=$(cmdline_edit -console=serial0,115200 -splash +quiet +cfg80211.ieee80211_regdom=US <<<"$line")
check "cmdline edit" "$want" "$got"
check "cmdline twice = once" "$want" "$(cmdline_edit -console=serial0,115200 -splash +quiet +cfg80211.ieee80211_regdom=US <<<"$got")"

check "cmdline with an empty first line" "$want" "$(cmdline_edit -console=serial0,115200 -splash +quiet +cfg80211.ieee80211_regdom=US <<<$'\n'"$line")"
check "cmdline refuses an empty file" refused "$(cmdline_edit +quiet <<<'' >/dev/null && echo accepted || echo refused)"

# What the location command says for these answers of Android.
app_says() { # answer time time-before
    (
        # shellcheck source=../lib/common.sh
        . lib/common.sh
        answer=$1 time=$2
        # shellcheck disable=SC2329
        waydroid() {
            case $* in
                *"pm path"*) echo "$answer" ;;
                *) printf '    versionCode=1\n    %s\n    %s\n' "$time" "$time" ;;
            esac
        }
        if wait_for_app a.b "$3" 0; then echo there; fi
    ) | grep -oE '^there$|does not answer|not have the app yet|as it was before' || true
}
check "a new app is seen" there "$(app_says package:x lastUpdateTime=2 '')"
check "an updated app is seen" there "$(app_says package:x lastUpdateTime=2 lastUpdateTime=1)"
check "an update that waits is told" "as it was before" "$(app_says package:x lastUpdateTime=1 lastUpdateTime=1)"
check "an app that waits is told" "not have the app yet" "$(app_says package:x '' '')"
check "no answer is not a missing app" "does not answer" "$(app_says '' '' '')"

ini=$'[General]\n#Class = 0x000100\n# Class comment\nName=x\n\n[Policy]\n#AutoEnable=true'
want=$'[General]\nClass=0x200408\n# Class comment\nName=x\n\n[Policy]\n#AutoEnable=true'
got=$(ini_set General Class 0x200408 <<<"$ini")
check "ini replaces a commented default" "$want" "$got"
check "ini twice = once" "$want" "$(ini_set General Class 0x200408 <<<"$got")"
check "ini adds a key before the next section" $'[a]\nx=1\nnew=2\n[b]' "$(ini_set a new 2 <<<$'[a]\nx=1\n[b]')"
cfg=$'[waydroid]\narch = arm64\n\n[properties]\nro.sf.lcd_density = 270'
film() { # <options of configure>: the properties it writes
    (
        eval "$(sed -n '/^waydroid_props() {/,/^}/p' waydroid-setup.sh)"
        eval "$(sed -n '/^        props=() film=1$/,/^        props+=/p' waydroid-setup.sh)"
        waydroid_props "${props[@]}" <<<"$cfg" | sed -n '/^\[properties\]/,$p'
    )
}
check "Android starts without its film" $'[properties]\nro.sf.lcd_density=270\ndebug.sf.nobootanimation=1' "$(film)"
check "the film can come back" $'[properties]\nro.sf.lcd_density=200\ndebug.sf.nobootanimation=0' "$(film --density 200 --boot-film)"
check "ini adds a section" $'[a]\n[b]\nk=v' "$(ini_set b k v <<<'[a]')"

toml=$'[usb]\nncm = "kernel" # note\n[shell]\nspawn = false # x'
check "toml string" kernel "$(toml_get usb ncm <<<"$toml")"
check "toml bool" false "$(toml_get shell spawn <<<"$toml")"
check "toml missing" "" "$(toml_get shell ncm <<<"$toml")"

# --- fast start: nothing slow in front of the daemon ---
after=$(sed -n 's/^After=//p' systemd/carlinkd.service)
check "carlinkd waits for modules and configfs only" "systemd-modules-load.service sys-kernel-config.mount" "$after"

# --- nothing stays dead: every unit comes back, and a hung daemon is noticed ---
for u in carlinkd carlink-compositor carlink-shell; do
    check "$u starts again without a limit" 2 "$(grep -cxE 'Restart=always|StartLimitIntervalSec=0' systemd/$u.service)"
done
for f in systemd/keep-running/*.conf; do
    check "$f restarts without a limit" 2 "$(grep -cxE 'Restart=always|StartLimitIntervalSec=0' "$f")"
done
check "carlinkd has a watchdog" $'WatchdogSec=30\nNotifyAccess=main' "$(grep -xE 'WatchdogSec=.*|NotifyAccess=.*' systemd/carlinkd.service)"

# --- the checks after a power cut can hold up nothing for long, and stop nothing ---
check "the first check ends in time" "TimeoutStartSec=4" "$(grep '^TimeoutStartSec' systemd/carlink-mend.service)"
check "a check that hangs is killed soon" 2 "$(grep -l '^TimeoutStopSec=1$' systemd/carlink-mend.service systemd/carlink-mend-later.service | wc -l | tr -d ' ')"
check "nothing requires the checks" "" "$(grep -rlE '^(Requires|BindsTo|Requisite|Wants)=.*carlink-mend' systemd || true)"
check "the second check holds up nobody" "" "$(grep '^Before=' systemd/carlink-mend-later.service || true)"

# --- the compositor starts with and without the GPU ---
renderer() { # <drm directory>
    printf '#!/bin/sh\necho "$WLR_RENDERER ${WLR_RENDER_DRM_DEVICE:-none}"\n' >"$work/fake/labwc"
    chmod +x "$work/fake/labwc"
    PATH="$work/fake:$PATH" SYS_DRM=$1 GPU_TRIES=2 sh bin/compositor 2>/dev/null | tail -1
}
mkdir -p "$work/fake" "$work/drm" "$work/nodrm"
check "compositor without a GPU draws in software" "pixman none" "$(renderer "$work/nodrm")"

# --- a path like /sys/x/*/y inside a comment ends the comment ---
check "overlay comments close once" "$(grep -o '/\*' overlays/carlink-dwc2.dts | wc -l)" "$(grep -o '\*/' overlays/carlink-dwc2.dts | wc -l)"

# --- "cruiseplay boot" looks for lines that the programs really log ---
steps=$(sed -n "s/.*grep -E '\([^']*\)'.*/\1/p" bin/cruiseplay)
logged=$(grep -rh 'tracing::info!' ../crates --include='*.rs')
while read -r text; do
    case $text in Started | Starting) continue ;; esac   # from systemd
    check_ok "logged: $text" grep -qF "$text" <<<"$logged"
done < <(tr '|' '\n' <<<"$steps")

# --- cloud-init reports a harmless warning with status 2 ---
cloud_init() { # <text> <status>
    (
        . lib/common.sh
        eval "cloud-init() { echo 'status: $1'; return $2; }"
        if cloud_init_done; then echo done; else echo waiting; fi
    )
}
check "cloud-init with a warning is done" done "$(cloud_init done 2)"
check "cloud-init that runs is not done" waiting "$(cloud_init running 0)"

# --- an update says that the old version still runs ---
old_runs() { # <START> <REBOOT_NEEDED> <status of systemctl>
    (
        . lib/common.sh
        # shellcheck disable=SC2034 # read by old_version_runs
        DEST="" DRY_RUN=0 START=$1 REBOOT_NEEDED=$2
        eval "systemctl() { return $3; }"
        if old_version_runs; then echo yes; else echo no; fi
    )
}
check "update without a restart" yes "$(old_runs 0 0 0)"
check "update with --start" no "$(old_runs 1 0 0)"
check "update that needs a reboot" no "$(old_runs 0 1 0)"
check "first install or probe mode" no "$(old_runs 0 0 3)"

# --- a BlueZ that competes with PipeWire for calls is told ---
bluez_says() { # <version>
    (
        . lib/common.sh
        eval "$(sed -n '/^check_bluez() {/,/^}/p' install.sh)"
        check_bluez "$1" 2>&1
    ) | cut -d' ' -f1-3
}
for v in 5.82 5.82-1.1+rpt1 5.9 4.101; do check "BlueZ $v is fine" "" "$(bluez_says "$v")"; done
for v in 5.86 5.86-1 5.100 5.100-2 6.0 1:5.86-1; do
    want=${v#1:}
    check "BlueZ $v is told" "warning: BlueZ ${want%%-*}" "$(bluez_says "$v")"
done
for v in "" unknown 5 5.x 5.99999999999999999999; do
    check "BlueZ '$v' cannot be read" "the version of" "$(bluez_says "$v")"
done

# --- the Wi-Fi without carlinkd ---
mkdir "$work/nm"
cat >"$work/nm/nmcli" <<'EOF'
#!/bin/sh
shift 2
case $* in
    *DEVICE*) printf 'wlan0:wifi\nlo:loopback\neth0:ethernet\np2p-dev-wlan0:wifi-p2p\n' ;;
    *) echo "$*" >>"$NM_LOG" ;;
esac
EOF
printf '#!/bin/sh\nshift\nexec "$@"\n' >"$work/nm/timeout"
chmod +x "$work/nm/nmcli" "$work/nm/timeout"
for what in switch choice; do NM_LOG=$work/nm.log PATH="$work/nm:$PATH" sh bin/wifi-back $what; done
check "the switch, and the choice for the Wi-Fi only" $'radio wifi on\ndevice set wlan0 autoconnect yes' "$(cat "$work/nm.log")"

# --- probe guard ---
echo 2 >"$work/left"
runs=0
while bash bin/probe-guard "$work/left" >/dev/null; do runs=$((runs + 1)); [ $runs -lt 9 ] || break; done
check "probe guard allows exactly the runs given" 2 "$runs"

# --- stale Wayland sockets are gone before wait-wayland can take them for ready ---
mkdir "$work/run"
touch "$work/run/wayland-0" "$work/run/wayland-0.lock" "$work/run/wayland-carlink" "$work/run/wayland-carlink.lock"
pre=$(sed -n 's/^ExecStartPre=//p' systemd/carlink-compositor.service)
read -ra pre_words <<<"${pre//\/run\/user\/@UID@/$work/run}"
check_ok "compositor unit cleans up before it starts" "${pre_words[@]}"
check "no stale Wayland socket is left" "" "$(ls "$work/run")"

# --- the screen gets 30 pictures a second, whatever is known of its size ---
mkdir "$work/randr-bin"
cat >"$work/randr-bin/wlr-randr" <<'EOF'
#!/bin/sh
echo "$4" >>"$RANDR_LOG"
case $4 in *Hz) [ "$RANDR_UNIT" = yes ] ;; esac
EOF
printf '#!/bin/sh\nshift\nexec "$@"\n' >"$work/randr-bin/timeout"
chmod +x "$work/randr-bin/wlr-randr" "$work/randr-bin/timeout"
# Only the function: there is no socket here.
sed -n '/^fit() {/,/^}/p' bin/wait-wayland >"$work/fit"
modes() { # <content of last_screen> <yes|no: takes a unit> [line of the settings]
    : >"$work/randr"
    printf '%s' "$1" >"$work/last_screen"
    printf '[media]\n%s\n' "${3:-}" >"$work/settings.toml"
    RANDR_LOG=$work/randr RANDR_UNIT=$2 LAST_SCREEN=$work/last_screen \
        CARLINK_TOML=$work/settings.toml PATH=$work/randr-bin:$PATH \
        sh -euc '. "$1"; fit' sh "$work/fit"
    tr '\n' ' ' <"$work/randr"
}
check "the screen of the last car at 30 Hz" "1334x882@30Hz " "$(modes 1334x882 yes)"
check "a wlr-randr that wants no unit" "1334x882@30Hz 1334x882@30 " "$(modes 1334x882 no)"
check "a screen that is not known yet" "1280x720@30Hz " "$(modes '' yes)"
check "a rate in the settings" "1334x882@60Hz " "$(modes 1334x882 yes 'output_hz = 60')"
check "no rate in the settings" "1334x882@30Hz " "$(modes 1334x882 yes 'output_hz = 0')"
check "a damaged size" "1280x720@30Hz " "$(modes '13;4x' yes)"

# --- the units of the screen ---
check "the compositor does not wait for the user manager" "" "$(grep -E '^(Wants|Requires|After)=.*user@@UID@' systemd/carlink-compositor.service || true)"
check "it waits for the runtime directory" 2 "$(grep -cE '^(Requires|After)=user-runtime-dir@@UID@\.service' systemd/carlink-compositor.service)"
for u in compositor shell; do
    check "$u outlives the apps when memory runs out" 1 "$(grep -c '^OOMScoreAdjust=-500$' "systemd/carlink-$u.service")"
done
# carlinkd would hand it on to the browser and to Android.
check "carlinkd does not" 0 "$(grep -c '^OOMScoreAdjust=' systemd/carlinkd.service || true)"

# --- units left over from tests ---
status_with() { # <unit that is enabled> <unit that runs>
    (
        systemctl() {
            case "$1 $2" in
                "list-unit-files fpl-*") [ -z "$enabled" ] || echo "$enabled enabled enabled" ;;
                "list-units fpl-*") [ -z "$running" ] || echo "$running loaded active running a test" ;;
            esac
        }
        # shellcheck disable=SC2034 # read by the function above
        enabled=$1 running=$2
        eval "$(sed -n '/^status() {/,/^}/p' bin/cruiseplay)"
        status 2>/dev/null
    ) | grep '^WARNING' || true
}
check "status is quiet without test units" "" "$(status_with '' '')"
check "status names them" 1 "$(status_with fpl-a.service fpl-b.service | grep -c 'fpl-a.service fpl-b.service')"

# --- root and the directories of the carlink user ---
check "probe unit reads nothing of the carlink user" "" "$(grep -E '^(ExecCondition|EnvironmentFile)=.*/var/lib/carlink/' systemd/carlink-probe.service || true)"
check "cruiseplay writes nothing there as root" "" "$(grep -nE '(>|chown|install -d|mktemp|rm -f).*(/var/lib/carlink|/etc/carlink/secrets)/' bin/cruiseplay || true)"
# With a fake runuser that only records who does what.
(
    . lib/common.sh
    DEST="" CARLINK_HOME=$work/home STATE=$work/state MANIFEST=$work/state/manifest
    runuser() { echo "$2: $4 $5" >>"$work/runuser"; }
    echo x >"$work/src"
    put_ready 0644 carlink:carlink "$work/src" "$work/home/.config/a.conf"
    unput "$work/home/.config/a.conf"
) >/dev/null
check "installer handles files there as carlink" $'carlink: sh -euc\ncarlink: rm -f' "$(cat "$work/runuser" 2>/dev/null || true)"

# --- the rights of carlinkd ---
# A power cut between two lines must never leave the name on a file without them.
(
    . lib/common.sh
    DEST="" STATE=$work/state MANIFEST=$work/state/manifest
    chown() { echo "chown ${2##*/}"; }
    setcap() { echo "setcap $1 ${2##*/}"; }
    sync() { echo "sync ${1##*/}"; }
    mv() { echo "mv ${2##*/}"; command mv "$@"; }
    say() { :; }
    echo x >"$work/src"
    put_ready 0750 root:carlink "$work/src" "$work/bin/carlinkd" cap_x=ep
) >"$work/caps" 2>&1 || true
check "carlinkd has its rights before its name" \
    $'chown carlinkd.fpl-new\nsetcap cap_x=ep carlinkd.fpl-new\nsync carlinkd.fpl-new\nmv carlinkd.fpl-new' "$(grep -v manifest <"$work/caps" || true)"
mkdir "$work/ready"
for b in carlinkd carlink-shell carlink-probe carlink-intent; do
    printf '\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\xb7\0' >"$work/ready/$b"
done
(
    . lib/common.sh
    # shellcheck disable=SC2034 # read by the function below
    PREBUILT=$work/ready REPO=$work
    pretend() { false; }
    put_ready() { echo "${4##*/}${5:+ $5}"; }
    setcap() { echo "setcap: too late"; }
    eval "$(sed -n -e '/^OPENH264=/p' -e '/^step_build() {/,/^}/p' install.sh)"
    step_build
) >"$work/build" 2>&1 || true
check "it is the last of the programs and comes with its rights" \
    "carlink-shell carlink-probe carlink-intent carlinkd cap_sys_admin,cap_dac_override,cap_net_admin,cap_net_raw,cap_sys_time,cap_sys_rawio=ep " "$(tr '\n' ' ' <"$work/build")"

# --- programs that are passed on have no encoder inside: it comes from Cisco ---
cisco() { # <sha256sum of the installed file: 0 or 1> <curl: 0 or 1> <of the fetched file: 0 or 1>
    (
        . lib/common.sh
        # shellcheck disable=SC2034 # read by the functions below
        PREBUILT=$work/ready REPO=$work old=$1 net=$2 new=$3
        pretend() { false; }
        put_ready() { echo "put ${4##*/}"; }
        curl() { return "$net"; }
        bunzip2() { :; }
        sha256sum() { case $(cat) in *" /usr/"*) return "$old" ;; *) return "$new" ;; esac; }
        eval "$(sed -n -e '/^OPENH264=/p' -e '/^cisco_openh264() {/,/^}/p' -e '/^step_build() {/,/^}/p' install.sh)"
        step_build
    ) 2>&1 | grep -cE '^put (libopenh264.so|carlinkd)$|^warning' || true
}
: >"$work/ready/needs-openh264"
check "the encoder of Cisco comes with the programs" 2 "$(cisco 1 0 0)"
check "it is not fetched again" 1 "$(cisco 0 1 1)"
check "without internet the programs come, with a warning" 2 "$(cisco 1 1 1)"
check "a changed library is not installed" 2 "$(cisco 1 0 1)"

# --- a release: packed, checked and unpacked ---
rel=$work/rel
mkdir -p "$rel/repo/deploy/release" "$rel/repo/crates/carlinkd" "$rel/repo/android/location-helper" "$rel/bins"
cp release/*.sh release/*.txt "$rel/repo/deploy/release/"
cp install.sh "$rel/repo/deploy/"
echo licence | tee "$rel/repo/LICENSE.md" "$rel/repo/android/location-helper/README.md" "$rel/repo/crates/carlinkd/Cargo.toml" >"$rel/others.txt"
(cd "$rel/repo" && git init -q . && git -c core.autocrlf=false add . 2>/dev/null &&
    git -c user.name=t -c user.email=t@example.invalid commit -qm t)
for b in carlinkd carlink-shell carlink-probe carlink-intent; do echo program >"$rel/bins/$b"; done
pack() { bash "$rel/repo/deploy/release/pack.sh" "$1" "$rel/bins" "$rel/others.txt" "$rel/out" 2>&1; }
check "a version has the usual form" "error: the version must look like v0.1.0" "$(pack 0.1)"
check_ok "a release is packed" eval 'pack v0.1.0 >/dev/null'
(cd "$rel/out" && tar -xzf cruiseplay-pi5.tar.gz)
check_ok "with its licences, its installer and the mark for the encoder" eval \
    '(cd "$rel/out/cruiseplay-v0.1.0" && test -s THIRD-PARTY-LICENSES.txt -a -s LICENSE.md -a -s deploy/install.sh -a -f bin/needs-openh264 -a -f android/location-helper/README.md)'
check_ok "its checksum fits" eval '(cd "$rel/out" && sha256sum -c --quiet cruiseplay-pi5.tar.gz.sha256)'
echo damaged >>"$rel/out/cruiseplay-v0.1.0/bin/carlinkd"
check "a damaged copy is not installed" "error: this copy is damaged. Copy or download it again" \
    "$(bash "$rel/out/cruiseplay-v0.1.0/setup.sh" 2>&1 | tail -1)"
echo 'C:\Users\somebody\.cargo' >>"$rel/bins/carlinkd"
check "a path of somebody's PC is refused" "error: carlinkd holds a path of the PC that built it. Build it with --remap-path-prefix" "$(pack v0.1.0)"
echo '[OpenH264]' >"$rel/bins/carlinkd"
check "an encoder inside is refused" "error: carlinkd has the OpenH264 encoder inside" "$(pack v0.1.0)"

# --- services that need no restart ---
restarts() { # <step> <active or not>: the services that it restarts
    (
        . lib/text.sh
        . lib/common.sh
        # shellcheck disable=SC2034 # read by the functions below
        DEST=$work/quiet STATE=$work/quiet/state MANIFEST=$work/quiet/state/manifest DEPLOY=$PWD
        pretend() { false; }
        dpkg-query() { :; }
        systemctl() {
            case $1 in
                is-active) [ "$running" = active ] ;;
                restart) echo "restart $2" >&3 ;;
            esac
        }
        running=$2
        eval "$(sed -n -e '/^check_bluez() {/,/^}/p' -e '/^bluetooth_conf() {/,/^}/p' -e "/^step_$1() {/,/^}/p" install.sh)"
        "step_$1"
    ) 3>&1 >/dev/null 2>&1 || true
}
mkdir -p "$work"/quiet/etc/{bluetooth,avahi}
printf '[General]\n' >"$work/quiet/etc/bluetooth/main.conf"
printf '[server]\n' >"$work/quiet/etc/avahi/avahi-daemon.conf"
for s in bluetooth network; do
    d=bluetooth; [ "$s" = bluetooth ] || d=avahi-daemon
    check "$d is restarted for new files" "restart $d" "$(restarts $s active)"
    check "$d goes on when nothing is new" "" "$(restarts $s active)"
    check "$d that does not run is started" "restart $d" "$(restarts $s dead)"
done

# --- the AAC codec comes only when it fits, and leaves nothing behind when it does not ---
aac() { # <version of PipeWire> <sha256sum: 0 or 1> <plugin loads: 0 or 1> <on|off> [get_throttled]
    (
        . lib/common.sh
        # shellcheck disable=SC2034 # read by the functions below
        DEST=$work/aac STATE=$work/aac/state MANIFEST=$work/aac/state/manifest OPTIONS=$work/aac/state/options
        # shellcheck disable=SC2034
        DEPLOY=$PWD PREBUILT="" AAC=$4 pipewire=$1 sum=$2 loads=$3 throttled=${5-throttled=0x0}
        pretend() { false; }
        dpkg-query() { echo "$pipewire"; }
        vcgencmd() { echo "$throttled"; }
        env() { :; }
        curl() { echo "fetched" >&3; }
        sha256sum() { return "$sum"; }
        tar() { :; }
        gcc() { while [ "$1" != -o ]; do shift; done; echo plugin >"$2"; }
        eval "$(sed -n -e '/^A[AP][CT]_[A-Z]*=/p' -e '/^pipewire_sha() {/,/^}/p' -e '/^aac_packages() {/,/^}/p' -e '/^aac_build() {/,/^}/p' -e '/^aac_codec() {/,/^}/p' install.sh)"
        aac_loads() { [ -f "$1" ] && return "$loads"; }
        aac_codec
    ) 3>&1 >/dev/null 2>&1
    (cd "$work/aac" && find etc usr -type f 2>/dev/null | sort) || true
}
mkdir "$work/aac"
there=$'etc/systemd/user/wireplumber.service.d/60-carlink-aac.conf\nusr/local/lib/carlink/spa-0.2/bluez5/libspa-codec-bluez5-aac.so'
check "AAC is built for a known PipeWire" $'fetched\n'"$there" "$(aac 1.4.2 0 0 on)"
check "and not again while nothing changed" "$there" "$(aac 1.4.2 0 0 '')"
check "another PipeWire takes it away" "" "$(aac 1.6.9 0 0 '')"
check "it comes back with a known one" $'fetched\n'"$there" "$(aac 1.4.2 0 0 '')"
check "off takes it away" "" "$(aac 1.4.2 0 0 off)"
check "and it stays away" "" "$(aac 1.4.2 0 0 '')"
check "a source that is not the one of Debian is not built" fetched "$(aac 1.4.2 1 0 on)"
check "a plugin that does not load is not installed" fetched "$(aac 1.4.2 0 1 on)"
check "nothing is built while the voltage is too low" "" "$(aac 1.4.2 0 0 on throttled=0x50005)"
check "a low voltage of before does not count" $'fetched\n'"$there" "$(aac 1.4.2 0 0 on throttled=0x50000)"
aac 1.4.2 0 0 off >/dev/null
check "nor does an answer that is none" $'fetched\n'"$there" "$(aac 1.4.2 0 0 on '')"

# --- the signing key of the location app ---
helper=$work/new/android/location-helper old=$work/pi/FordPiLink/android/location-helper/signing
mkdir -p "$helper" "$old" "$work/tools"
cp ../android/location-helper/build.sh "$helper/"
printf 'echo "went on"\nexit 9\n' >"$helper/test.sh"
for t in aapt apksigner curl dpkg-deb javac keytool sha256sum unzip zip zipalign; do
    printf '#!/bin/sh\n' >"$work/tools/$t"
    chmod +x "$work/tools/$t"
done
build_helper() { HOME=$work/pi PATH=$work/tools:$PATH sh "$helper/build.sh" 2>&1 | head -1 || true; }
check "without an old key the location app is built" "went on" "$(build_helper)"
: >"$old/release.keystore"
check "a key in the old project folder is not replaced by a new one" 1 "$(build_helper | grep -c 'signing key is still in the old')"

# --- whole installer in a scratch tree ---
export FPL_DESTDIR=$work/root
root=$FPL_DESTDIR
mkdir -p "$root"/{boot/firmware/overlays,etc/avahi,etc/bluetooth,etc/sysctl.d}
printf '%s\n' "$config" >"$root/boot/firmware/config.txt"
printf '%s\n' "$line" >"$root/boot/firmware/cmdline.txt"
printf '[server]\n#allow-interfaces=eth0\n' >"$root/etc/avahi/avahi-daemon.conf"
printf '%s\n' "$ini" >"$root/etc/bluetooth/main.conf"
echo "owner's file" >"$root/etc/sysctl.d/90-carlink.conf"
snapshot() { (cd "$root" && find . -type f ! -path './var/lib/fordpilink-install*' ! -name '*.fordpilink-orig' -exec cksum {} + | sort -k3); }
before=$(snapshot)

bash install.sh --arm-freq 1500 --hdmi off --dock-width 120 >"$work/log1" 2>&1 ||
    { cat "$work/log1"; fails=$((fails + 1)); }
first=$(snapshot)
bash install.sh >"$work/log2" 2>&1 || { cat "$work/log2"; fails=$((fails + 1)); }
check "second install changes nothing (stored options stay)" "$first" "$(snapshot)"
check "second install is quiet" "" "$(grep -E '^(installed|changed|backup):' "$work/log2" || true)"
check "emoji have a font" 1 "$(grep -c 'would run: .*apt-get install .* fonts-noto-color-emoji ' "$work/log1")"
check "arm_freq reached config.txt" 1 "$(grep -c '^arm_freq=1500$' "$root/boot/firmware/config.txt")"
check "one display overlay is active" 1 "$(grep -c '^dtoverlay=vc4-kms-v3d' "$root/boot/firmware/config.txt")"
check "boot file copy for a PC" "$config" "$(cat "$root/boot/firmware/config.txt.fordpilink-orig")"
check "no splash screen" 0 "$(grep -cw splash "$root/boot/firmware/cmdline.txt" || true)"
order=$(grep -oE 'disable --now cups\.(socket|path|service)' "$work/log1" | sed 's/.*cups\.//' | tr '\n' ' ')
check "cups.service goes last, so all three are remembered" "socket path service " "$order"
check "dock width" 1 "$(grep -c 'margin left="120"' "$root/etc/carlink/labwc/rc.xml")"
android_x() { grep -o 'MoveTo" x="[-0-9]*" y="0"' "$root/etc/carlink/labwc/rc.xml" | cut -d'"' -f3 | tr '\n' ' '; }
check "places of Android's window: two keys, the shell, a new window" "60 -233 0 60 " "$(android_x)"
check "no placeholder left" "" "$(grep -rlE '@[A-Z_]+@' "$root/etc" || true)"
for u in carlink-mend carlink-mend-later; do
    check_ok "$u is installed" test -f "$root/etc/systemd/system/$u.service"
done
check "the checks run at each start" 1 "$(grep -c '^would run: systemctl enable carlink-mend carlink-mend-later$' "$work/log1")"
for s in system user; do
    check "$s.slice goes before Android" $'[Slice]\nCPUWeight=400\nIOWeight=400' "$(grep -v '^#' "$root/etc/systemd/system/$s.slice.d/50-carlink.conf")"
done
check "sound and picture may go before the apps" 1 "$(grep -c '^LimitNICE=-11$' "$root/etc/systemd/system/carlinkd.service")"
check "dock width that differs from the settings is told" 1 "$(grep -c 'dock_px under .* is 148, but the dock is 120 wide' "$work/log1")"
check "sudoers has one rule" 'carlink ALL=(root) NOPASSWD: /usr/libexec/carlink-intent' "$(grep NOPASSWD "$root/etc/sudoers.d/carlink-intent")"
nm=$root/etc/NetworkManager/conf.d/90-carlink.conf
check "NetworkManager alone goes on to the next Wi-Fi" "" "$(grep '^autoconnect-retries-default' "$nm" || true)"
check "the Wi-Fi comes back on without carlinkd" "ExecStart=/usr/libexec/carlink/wifi-back switch" \
    "$(grep '^ExecStart=' "$root/etc/systemd/system/carlink-wifi-on.service")"
check "and that is on at every start, in probe mode too" 1 "$(sed -n '/^== enable$/,$p' "$work/log1" | grep -c '^would run: systemctl enable carlink-wifi-on$')"
check "carlinkd gives the choice of the Wi-Fi back" "-+/usr/libexec/carlink/wifi-back choice" \
    "$(sed -n 's/^ExecStopPost=//p' "$root/etc/systemd/system/carlinkd.service")"
check_ok "with a program that is there" test -x "$root/usr/libexec/carlink/wifi-back"
check "the Wi-Fi saves no power" $'[connection-carlink]\nwifi.powersave=2' "$(grep -A9 '^\[connection-carlink\]' "$nm" | grep -v '^#')"
polkit=$root/etc/polkit-1/rules.d/50-carlink-wifi.rules
check "carlink may do three things with the network, not read passwords" "enable-disable-wifi network-control wifi.scan " \
    "$(sed -n 's/.*case "org\.freedesktop\.NetworkManager\.\(.*\)":.*/\1/p' "$polkit" | sort | tr '\n' ' ')"
check "and nothing else, and nobody else may" "1 1 3" \
    "$(grep -c 'Result\.YES' "$polkit") $(grep -c 'subject.user !== "carlink"' "$polkit") $(grep -c 'case ' "$polkit")"
check "cdc_ncm is blocked in userspace mode" yes "$([ -f "$root/etc/modprobe.d/carlink-cdc-ncm.conf" ] && echo yes)"
for d in system/bluetooth system/avahi-daemon user/pipewire user/pipewire-pulse user/wireplumber; do
    check_ok "$d has the restart drop-in" test -f "$root/etc/systemd/$d.service.d/50-carlink.conf"
done
check "only carlink takes the phone" 1 "$(grep -c 'hardware.bluetooth = disabled' "$root/etc/wireplumber/wireplumber.conf.d/50-carlink.conf")"
check "carlink takes calls and music" 1 "$(grep -c 'hfp_hf a2dp_sink' "$root/var/lib/carlink/.config/wireplumber/wireplumber.conf.d/50-carlink.conf")"
check "nothing reboots" "" "$(grep -E 'would run: .*(reboot|poweroff|overlayfs|overlayroot)' "$work/log1" "$work/log2" || true)"

# The default of earlier versions was stored as if it had been chosen.
cp "$root/var/lib/fordpilink-install/options" "$work/options"
sed -i 's/^DOCK_WIDTH=.*/DOCK_WIDTH=116/' "$root/var/lib/fordpilink-install/options"
bash install.sh --steps compositor >"$work/log4" 2>&1
check "the old default dock width is replaced" "74 -219 0 74 " "$(android_x)"
check "a dock width as in the settings is no warning" "" "$(grep dock_px "$work/log4" || true)"
check "the default dock width is not stored" 0 "$(grep -c '^DOCK_WIDTH=' "$root/var/lib/fordpilink-install/options" || true)"
cp "$work/options" "$root/var/lib/fordpilink-install/options"

check "the usual log level is no warning" "" "$(grep log_level "$work/log2" || true)"
cp "$root/etc/carlink/carlink.toml" "$work/carlink.toml"
printf '[general]\nlog_level = "info,carlink_usb=trace"\n' >>"$root/etc/carlink/carlink.toml"
check "a log level for tests is told" 1 "$(bash install.sh --steps config 2>&1 | grep -c 'log_level under')"
cp "$work/carlink.toml" "$root/etc/carlink/carlink.toml"

# --- the browser keeps the owner's Google account closed ---
managed=$root/etc/chromium/policies/managed
check "the browser gets its list of websites" "$(cat chromium/carlink-google.json)" "$(cat "$managed/carlink-google.json")"
old=$(snapshot)
cp "$root/etc/carlink/carlink.toml" "$work/carlink.toml"
printf '[apps]\ngoogle_account = "shared"\n' >>"$root/etc/carlink/carlink.toml"
check "a shared account is told" 1 "$(bash install.sh --steps browser 2>&1 | grep -c 'google_account is "shared"')"
check "and has no list" no "$([ -e "$managed/carlink-google.json" ] && echo yes || echo no)"
for value in private share; do
    cp "$work/carlink.toml" "$root/etc/carlink/carlink.toml"
    printf '[apps]\ngoogle_account = "%s"\n' "$value" >>"$root/etc/carlink/carlink.toml"
    bash install.sh --steps browser >/dev/null 2>&1
    check "\"$value\" closes it" yes "$([ -e "$managed/carlink-google.json" ] && echo yes || echo no)"
done
cp "$work/carlink.toml" "$root/etc/carlink/carlink.toml"
check "back to the first state" "$old" "$(snapshot)"
echo '{"HomepageLocation": "https://example.com"}' >"$managed/a.json"
check "another policy file is no warning" "" "$(bash install.sh --steps browser 2>&1 | grep '^warning' || true)"
echo '{"URLBlocklist": ["example.com"]}' >"$managed/z.json"
check "another list of websites is told" 1 "$(bash install.sh --steps browser 2>&1 | grep -c '^warning: .*/z.json sets a list of websites too')"
check "and both files stay" '{"HomepageLocation": "https://example.com"}{"URLBlocklist": ["example.com"]}' "$(tr -d '\n' <"$managed/a.json")$(tr -d '\n' <"$managed/z.json")"
rm "$managed/a.json" "$managed/z.json"
(
    export FPL_DESTDIR=$work/foreign
    mkdir -p "$FPL_DESTDIR/etc/chromium/policies/managed"
    echo '{"of": "somebody else"}' >"$FPL_DESTDIR/etc/chromium/policies/managed/carlink-google.json"
    bash install.sh --steps browser 2>&1 | grep -c 'is not from here and stays'
    bash uninstall.sh >/dev/null 2>&1 || true
    cat "$FPL_DESTDIR/etc/chromium/policies/managed/carlink-google.json"
) >"$work/foreign.txt"
check "a file of somebody else with this name stays, also after uninstall" $'1\n{"of": "somebody else"}' "$(cat "$work/foreign.txt")"

# With a package manager that has a new BlueZ.
mkdir "$work/dpkg"
printf '#!/bin/sh\n[ "$*" = "-W -f \${Version} bluez" ] && echo 5.86-1\n' >"$work/dpkg/dpkg-query"
chmod +x "$work/dpkg/dpkg-query"
old=$(snapshot)
PATH="$work/dpkg:$PATH" bash install.sh --steps bluetooth >"$work/log5" 2>&1
check "the installer warns of a new BlueZ" 1 "$(grep -c '^warning: BlueZ 5\.86 ' "$work/log5" || true)"
check "and changes nothing for it" "$old" "$(snapshot)"
check "nor does it run other commands" "$(sed -n '/^== bluetooth$/,/^$/{/^would run/p}' "$work/log1")" "$(grep '^would run' "$work/log5")"

dropin=$root/etc/systemd/user/wireplumber.service.d/60-carlink-aac.conf
check "no AAC unless it is asked for" no "$([ -f "$dropin" ] && echo yes || echo no)"
bash install.sh --steps audio --aac on >"$work/log6" 2>&1
check "AAC looks in our folder and in the one of the package" \
    "Environment=SPA_PLUGIN_DIR=/usr/local/lib/carlink/spa-0.2:/usr/lib/aarch64-linux-gnu/spa-0.2" "$(grep '^Env' "$dropin")"
bash install.sh --steps audio >/dev/null 2>&1
check "that choice stays" yes "$([ -f "$dropin" ] && echo yes || echo no)"
bash install.sh --steps audio --aac off >/dev/null 2>&1
check "AAC goes away again" "$old" "$(snapshot)"

printf '[usb]\nncm = "kernel"\n' >>"$root/etc/carlink/carlink.toml"
bash install.sh --steps modules >/dev/null
check "cdc_ncm is free in kernel mode" no "$([ -f "$root/etc/modprobe.d/carlink-cdc-ncm.conf" ] && echo yes || echo no)"
check "carlink.toml is the owner's" 1 "$(grep -c 'ncm = "kernel"' "$root/etc/carlink/carlink.toml")"

bash waydroid-setup.sh kernel >/dev/null
check "4 KiB kernel" 1 "$(grep -c '^kernel=kernel8.img$' "$root/boot/firmware/config.txt")"
check "PSI on" 1 "$(grep -cw 'psi=1' "$root/boot/firmware/cmdline.txt")"
bash waydroid-setup.sh configure --density 200 >"$work/android" 2>&1 || { cat "$work/android"; fails=$((fails + 1)); }
check "Android opens apps without a zoom" $'window_animation_scale 0\ntransition_animation_scale 0' \
    "$(sed -n 's/^would run: waydroid shell -- settings put global \(.*anim.*\)/\1/p' "$work/android")"
check "Android's window is as wide as the wide part of the screen" $'width 1920\nheight 882' \
    "$(sed -n 's/.*waydroid prop set persist.waydroid.\(width\|height\) /\1 /p' "$work/android")"
check "movement inside the apps is left alone" "" "$(grep animator "$work/android" || true)"
check "this comes before the session ends" 1 "$(sed -n '/ transition_animation_scale/,$p' "$work/android" | grep -c 'waydroid session stop')"
check "Android begins dark, as the car screen does" 'cmd uimode night yes' \
    "$(sed -n 's/^would run: waydroid shell -- \(cmd uimode .*\)/\1/p' "$work/android")"
check "location app is installed as carlink" 1 "$(bash waydroid-setup.sh location x.apk | grep -c 'runuser -u carlink .*waydroid app install .*cruiseplay-location.apk')"
check "certify names the Google Play tile" 1 "$(bash waydroid-setup.sh certify | grep -c 'extra_apps = .*com.android.vending')"
check "clock cap kept" 1 "$(grep -c '^arm_freq=1500$' "$root/boot/firmware/config.txt")"

bash uninstall.sh >"$work/log3" 2>&1 || { cat "$work/log3"; fails=$((fails + 1)); }
rm -f "$root/etc/carlink/carlink.toml"
# In the scratch tree edited system files are only "would run: cp".
cp "$root/var/lib/fordpilink-install/original/etc/avahi/avahi-daemon.conf" "$root/etc/avahi/"
cp "$root/var/lib/fordpilink-install/original/etc/bluetooth/main.conf" "$root/etc/bluetooth/"
# Word order of cmdline.txt does not matter to the kernel, and only it may differ.
check "cmdline.txt words restored" "$(tr ' ' '\n' <<<"$line" | sort)" "$(tr ' ' '\n' <"$root/boot/firmware/cmdline.txt" | sort)"
printf '%s\n' "$line" >"$root/boot/firmware/cmdline.txt"
check "uninstall restores everything else" "$before" "$(snapshot)"
check "and the browser has no list any more" no "$([ -e "$managed/carlink-google.json" ] && echo yes || echo no)"
unset FPL_DESTDIR

for bad in '--steps nope' '--arm-freq 9000' '--dock-width x' '--wifi-country usa' '--hdmi maybe' '--aac maybe' '--steps'; do
    # shellcheck disable=SC2086
    if bash install.sh --dry-run $bad >/dev/null 2>&1; then check "refuses $bad" refused accepted; else echo "ok    refuses $bad"; fi
done

# --- real tools, when they are here ---
have() { if command -v "$1" >/dev/null; then return 0; fi; echo "skip  $1 is not installed"; return 1; }
if have shellcheck; then check_ok shellcheck shellcheck -x install.sh uninstall.sh waydroid-setup.sh lib/*.sh bin/* tests/run.sh; fi
if have dtc; then check_ok "dtc overlay" dtc -q -@ -I dts -O dtb -o "$work/o.dtbo" overlays/carlink-dwc2.dts; fi
if have visudo; then check_ok "visudo" visudo -c -q -f sudoers/carlink-intent; fi
if have node; then
    # The rule itself, with a stand-in for polkit.
    check "polkit rule" "yes yes - yes - - -" "$(node -e '
        let rule;
        const polkit = { Result: { YES: "yes", NOT_HANDLED: "-" }, addRule: (f) => { rule = f; } };
        new Function("polkit", require("fs").readFileSync("polkit/50-carlink-wifi.rules", "utf8"))(polkit);
        const nm = "org.freedesktop.NetworkManager.";
        const ask = (user, id) => rule({ id }, { user });
        console.log([
            ask("carlink", nm + "wifi.scan"), ask("carlink", nm + "network-control"),
            ask("carlink", nm + "settings.modify.system"), ask("carlink", nm + "enable-disable-wifi"),
            ask("carlink", nm + "settings.modify.hostname"), ask("carlink", "org.freedesktop.login1.reboot"),
            ask("somebody", nm + "wifi.scan"),
        ].join(" "));')"
fi
if have xmllint; then check_ok "rc.xml is well-formed" xmllint --noout labwc/rc.xml; fi
if have systemd-analyze; then
    # Programs and the user do not exist here, so only syntax complaints count.
    mkdir "$work/units"
    for u in systemd/*.service; do sed 's/@UID@/990/g' "$u" >"$work/units/$(basename "$u")"; done
    check "units have no unknown keys" "" "$(systemd-analyze verify "$work"/units/*.service 2>&1 | grep -iE 'unknown|failed to parse|invalid' || true)"
fi

echo
if [ $fails = 0 ]; then echo "all passed"; else echo "$fails failed"; exit 1; fi
