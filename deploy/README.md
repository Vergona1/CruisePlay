# Installing CruisePlay on the Raspberry Pi

For a Raspberry Pi 5 (8 GB) with Raspberry Pi OS trixie, user `pi`, and SSH access.

**Status:** CarPlay sessions run with it in one truck with SYNC 4. What was and was not checked is
listed under [What has been tested](#what-has-been-tested). For the first time from an empty SD card to a
picture, stage by stage, follow [the guide](../docs/SYNC4-GUIDE.md#6-from-an-empty-sd-card-to-a-picture); this
file has the details of the installation.

## 1. Install

Do this at home on a proper 5 V / 5 A supply, with internet. Never build or run `apt` on the
truck's USB port: the load can pull the voltage down.

There are two ways. Both change all settings of the Pi that CruisePlay needs, also so that it starts by
itself with the truck ([what changes](#what-the-installer-changes)).

### The finished programs (nothing is compiled)

Needs a file on the [page of the releases](https://github.com/Vergona1/CruisePlay/releases). While that page is empty, take
the other way. **Not yet tried on a Pi that is new (CODE).** On the Pi:

```sh
curl -fsSL https://raw.githubusercontent.com/Vergona1/CruisePlay/main/deploy/release/get.sh | sudo bash
sudo reboot                               # at home: this start also updates the bootloader
sudo cruiseplay status
```

It fetches the newest release, checks its checksum, puts it into `/opt/cruiseplay` and runs `setup.sh` from there. Whoever
wants to look first downloads `cruiseplay-pi5.tar.gz`, copies it to the Pi, and runs these in place of the first line:

```sh
tar -xzf cruiseplay-pi5.tar.gz && cd cruiseplay-v*/
sudo bash setup.sh --dry-run              # shows what would change
sudo bash setup.sh
```

`setup.sh` runs the installer with the bootloader step (`eeprom`), because the Pi then starts some seconds sooner. All
[options](#options) can follow it, for example `--skip eeprom`. For a newer release do the same again; your settings
and keys stay. Commands on this page that begin with `deploy/` are run in `/opt/cruiseplay`, or in the unpacked folder.

The encoder for the picture is not in the file. The installer fetches it from Cisco, because Cisco pays the fee for the
H.264 patents only when each device does that. Without it `ffmpeg` makes the picture, which needs more of the processor, and
the installer says so. **OpenH264 Video Codec provided by Cisco Systems, Inc.** To switch it off, set `encoder = "external"`
under `[media]` in `/etc/carlink/carlink.toml`.

### Build it on the Pi

Copy the project to the Pi. In PowerShell on the PC, in the project folder (leave out your
`target` folder, it is large and useless there):

```powershell
tar --exclude=./target --exclude=./.git --exclude=./.cargo -cf $env:TEMP\cruiseplay.tar .
scp $env:TEMP\cruiseplay.tar pi@cruiseplay.local:
```

On the Pi:

```sh
mkdir -p ~/CruisePlay && tar -xmf ~/cruiseplay.tar -C ~/CruisePlay && cd ~/CruisePlay
sudo bash deploy/install.sh --dry-run     # shows what would change
sudo bash deploy/install.sh
sudo reboot                               # the installer never reboots by itself
sudo cruiseplay status
```

Keep the `m` in `tar -xmf`: it gives the files the current time. With the times of the PC, cargo can
take a changed file for an old one, and the old program is installed again.

The first build is long. If it stops for lack of memory, use `--jobs 2`. Rust is installed for the
user `pi` from Debian's `rustup` package when there is no Rust 1.90 or newer.

After the reboot `cruiseplay status` must show a USB role knob ending in `-role-switch`. Without
it the Pi cannot do CarPlay; see [Problems](#problems).

You can run `install.sh` again at any time, for example after copying a new version. It replaces
only what changed. The old version keeps running until you reboot; `--start` restarts it at once.
In the truck use neither `--start` nor `systemctl restart carlinkd`: with CarPlay running the truck cut the
power of the Pi each time. Install, and let the next start of the truck do the rest.
`/etc/carlink/carlink.toml` and your keys are never overwritten.

## 2. Add the OpenAI key

```sh
sudo cruiseplay key openai                # paste the key, it is not shown
```

No restart is needed: the assistant uses the key at the next press.

The key goes to `/etc/carlink/secrets/openai_api_key` (mode 0600, folder 0700). It is not on the
command line, in the shell history or in the logs. Never put it in `carlink.toml`.

Before you drive: make a separate OpenAI *project* for the car, create the key there, and set a
monthly limit on that project. The Pi's own daily limit (`assistant.daily_budget_usd`) is only an
estimate. If the Pi is lost or stolen, revoke the key: whoever has the SD card can read it.

Optional: `sudo cruiseplay key google-places` and `sudo cruiseplay key mapbox` give better
address search. Without them the free Photon service is used.

## 3. First in the truck: the power test

Do this before anything else in a vehicle that nobody has tried. In the one truck that was tested, one cable
is enough: the voltage does not drop when the Pi changes from "phone" to "host". Another vehicle may differ.
No keys, no iPhone and no Wi-Fi are needed.

1. Unplug the iPhone and any other phone from the truck.
2. On the Pi at home: `sudo cruiseplay probe`, then `sudo poweroff`.
3. Park, engine on. Plug the Pi into the truck's **CarPlay data** port. Wait 3 minutes.
4. Bring the Pi back to its normal supply and look: `sudo cruiseplay probe-log`
5. If the log shows the role-switch request (`ROLE SWITCH`), do it all again with
   `sudo cruiseplay probe --switch`. This is the test that matters.
6. Back to normal: `sudo cruiseplay normal`

| Log | Meaning |
|---|---|
| `window-complete`, lowest `ext5v` above 4.7 V | One cable is enough so far |
| A run that ends about 1 s after the `ack`, and the next start says so | The truck switched the port off, most likely because it saw no host. That looks like a weak supply but was none here: read [P1](../docs/SYNC4-GUIDE.md#p1-the-role-knob-says-host-but-there-is-no-host) before you buy hardware |
| `ext5v` below 4.7 V, or `throttled` not `0x0` | The port is too weak: try `--arm-freq 1500`, then a separate supply |
| No `ROLE SWITCH` line | The truck did not ask, or not yet: [P2](../docs/SYNC4-GUIDE.md#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch). Keep the log, it says how far it got |

Probe mode allows 3 starts, so a truck that cuts the power cannot keep the Pi restarting for ever.
Every start uses one up, including the one at home in step 4.

With a separate 5 V supply the truck's own 5 V wire must **not** be connected to it: only data and
ground go to the truck. Then set `supply = "separate5v"` under `[usb.power]` in
`/etc/carlink/carlink.toml`.

What to measure in another vehicle: [docs/SYNC4-RESEARCH.md, section 6](../docs/SYNC4-RESEARCH.md#6-measuring-another-ford).

## 4. iPhone, Wi-Fi and Spotify

* **Calls:** first remove the iPhone's Bluetooth pairing with the truck (or switch it off), or two
  car kits fight over every call. Then pair from the CruisePlay screen, Settings. Turn on
  "Sync Contacts" for CruisePlay on the iPhone.
* **Contacts do not load:** Settings, iPhone tells how the last read ended. Unlock the iPhone, open
  Settings, Bluetooth and the (i) beside CruisePlay, and turn on "Sync Contacts". If there is no such
  switch, remove the pairing on both sides and pair again with this version running. If the phone turns
  the link down, disconnect it from the truck's own Bluetooth.
* **Photos of the contacts:** they come by themselves in the minutes after the contacts and stay on the Pi;
  `contact_photos = false` under `[phone]` switches them off and removes them.
* **More than one phone:** each has its own contacts, photos and calls (`/var/lib/carlink/phones/`). Settings,
  Pairing, "Forget" deletes those of one phone. `uninstall.sh --purge` deletes all.
* **Phone audio:** what the iPhone plays comes out of the car, and it connects by itself when the car
  starts. Settings, Bluetooth has a switch for each, and one for Bluetooth itself.
* **Music of the phone:** it is held back by 0.2 s so that short trouble on the radio is not heard. Set
  `music_buffer_ms` under `[phone]` to change that (`0` switches it off). `journalctl -u carlinkd | grep
  'the phone streams'` names the codec, and `grep 'holes in the sound'` each minute with trouble. `grep
  'fell behind'` finds trouble of the Pi itself. For better quality see [AAC](#aac-for-the-music-of-the-phone).
* **Wi-Fi:** Settings, Wi-Fi on the car screen, or `sudo nmcli device wifi connect "NAME" --ask`.
  NetworkManager alone keeps the password. A network that cannot be joined is not kept, and the car
  goes back to the one before. When the router goes away and comes back, the car joins it again, for
  ever: it looks every 10 s in the first five minutes, and once a minute later. During a call it does
  not look and joins nothing by itself, because calls use the same antenna. The network last chosen on
  the screen goes first, then the strongest known one. While `carlinkd` runs, `nmcli device show wlan0`
  therefore says `GENERAL.AUTOCONNECT: no`; when it ends, NetworkManager chooses again. The switch in
  the settings is on again after the next start, because the Wi-Fi is the way into the Pi
  (`carlink-wifi-on.service`, which does not need `carlinkd`). Networks that
  ask for a user name, or show a page to sign in, do not work.
  Use a 5 GHz network: 2.4 GHz disturbs Bluetooth, calls and music. To keep a network on 5 GHz:
  `sudo nmcli connection modify "NAME" wifi.band a`.
* **Send to car:** the address is `http://<name of the Pi>.local:8787`, normally
  `http://cruiseplay.local:8787`. It is answered on Wi-Fi and, when the Pi is in your
  Tailscale network, at the same port of its Tailscale address. There your own devices pair with a
  button. A Pi with a Tailscale tag needs your Tailscale sign-in name in `http.tailscale_users`.
* **Setup page:** in Settings on the car screen, scan the QR code with the phone (same Wi-Fi). Keys
  can be added or replaced there, and it shows the state of the car.
* **Spotify:** with the phone on the same Wi-Fi, play something in the Spotify app and pick the car in
  its device list (needs Premium). That is all, also for search, playlists and likes; those pages are
  not yet tried with a real account in the truck. A client ID and the second sign-in on the setup page
  are only needed without the built-in player, to steer Spotify on another device.

If the SD card was made with `wifi/prepare-sdcard.ps1`, your Wi-Fi passwords are still on its
boot partition. After the first good boot, delete the folder `/boot/firmware/cruiseplay` (it can
also hold a Tailscale key) and the `write_files` part of `/boot/firmware/user-data`.

## 5. Waze and Google Maps (optional, experimental)

Android runs in a container (Waydroid). Waze ran with it in the truck
([how fast](../docs/SYNC4-GUIDE.md#48-maps)); everything else works without it. Follow this order, with the screen session running:

```sh
sudo bash deploy/waydroid-setup.sh check
sudo bash deploy/waydroid-setup.sh kernel          # 4 KiB pages; then reboot and check again
sudo bash deploy/waydroid-setup.sh install         # adds the package source repo.waydro.id
sudo bash deploy/waydroid-setup.sh init gapps      # about 1 GB; Google's terms apply to you
sudo bash deploy/waydroid-setup.sh configure --density 200
```

Google Play has no tile of its own. Add this to `/etc/carlink/carlink.toml`, then run
`sudo systemctl restart carlinkd`. If the file already has `[apps.waydroid]`, add only the second
line there: the same heading twice makes the file invalid.

```toml
[apps.waydroid]
extra_apps = [["com.android.vending", "Google Play"]]
```

Open Google Play on the CruisePlay screen, wait a few minutes, and go on:

```sh
sudo bash deploy/waydroid-setup.sh certify         # shows an ID and what to do with it
sudo bash deploy/waydroid-setup.sh location        # the app that passes on the truck's position
```

While `location` runs, look at the CruisePlay screen: Google Play Protect may ask there whether the
app may be installed, also for an update, and the command waits for the answer.

After the steps that `certify` shows, sign in to Google Play and install Waze and Google Maps there.

Build the location app first (`android/location-helper/README.md`, section Build). The daemon does
the rest of the "Install" section there by itself. The same app lets the assistant operate Waze and
Google Maps (`[nav.control]`); the first test of that is in `crates/carlink-apps/README.md`.

Google Play refuses to work until *you* register that ID with your Google account at
`google.com/android/uncertified`; the script only prints the steps. If the Android window stays
black, run `configure --software-gl`: it works but is slow. `status` shows which GPU is in use.
Back to the normal kernel: `kernel-undo`.

Android draws a smaller picture and enlarges it: that makes the maps smoother, and everything keeps
its size. The driver chooses in Settings > Display > Map quality. "Automatic", the usual one, begins like
"Sharp" and draws a map less fine only when that map stays below 20 pictures a second; the page says where it is. "Balanced" draws exactly
`render_scale_pct` and `render_scale_wide_pct`; "Sharp" 10 and 5 more, "Smooth" 10 less. A choice that was made
by hand stays after an update. What "Automatic" does is in
`journalctl -u carlinkd | grep "map sharpness"`; what it has found is in `map_sharpness.json` in the data
directory, and choosing another quality and then "Automatic" again makes it begin anew. To
move all of them, set `render_scale_pct` (80) and, for the wide part of the car's screen,
`render_scale_wide_pct` (70) under `[apps.waydroid]`, 60 to 100, and restart the Pi. While an app is
open, a change between the two parts of the screen keeps the scale, because another one could end a
route ("Automatic" may change it during a route, and starts the route again if the app lost it). When Waze or Google Maps is in front and shows its map without a route, the scale of the new
part is taken after some seconds, and the app builds its screen once more.

When the screen session or Android itself breaks down, `carlinkd` starts Android again and opens the
app that was in front. Settings > Apps does it by hand, for one app or, with Spotify and YouTube, for all. A route that ran is lost with it: a card asks whether it goes on. After three tries without success it waits for a tap on an app. Follow it with
`journalctl -u carlinkd | grep -i android`.

`configure` also switches off Android's zoom effect when an app opens or closes. Movement inside the
apps, such as the map of Waze, stays as it is (`animator_duration_scale` is not touched). To get the
effect back, with an Android app open on the CruisePlay screen:

```sh
for s in window transition; do sudo waydroid shell -- settings put global ${s}_animation_scale 1; done
```

An Android that was set up earlier gets the change the same way with `0` instead of `1`, or by
running `configure` again with the same `--density` as before.

`configure` also switches off Android's opening film (`debug.sf.nobootanimation=1` in
`/var/lib/waydroid/waydroid.cfg`). Android plays it to the end before it says that it has started, and
does nothing else for about 8 s. An Android that was set up earlier keeps the film until `configure`
runs again, with the same `--density` as before. With `--boot-film` it comes back.

At each start of Android `carlinkd` switches off the banners of notifications and the small floating maps
(picture in picture) of Google Maps and Waze. The notifications still arrive, and other apps keep their
picture in picture. With `quiet_apps = false` under `[apps.waydroid]` and a restart of `carlinkd` both
are again as they were before `carlinkd` first changed them, also when you had switched them off
yourself. What you change in Android while `quiet_apps` is on is not kept.

**The Google account.** The apps and websites of Google that show the mail, files, photos, calendar, contacts or
account page of the account that is signed in for Google Play and YouTube stay closed for everybody in the truck.
Gmail, Drive, Chrome, the Google app and others are switched off in Android, and the browser refuses the sites of
Google. Google Play stays open: another mail program that somebody installs there is not stopped. To open all for
everybody, set `google_account = "shared"` under `[apps]`, run `sudo bash deploy/install.sh --steps browser`
and restart the Pi. What this does not cover, and why a Google account of its own for the truck is better:
[README of carlink-apps](../crates/carlink-apps/README.md#what-this-does-not-cover).

To see at home that the browser holds to it, with an empty profile that is signed in nowhere:

```sh
chromium --headless --user-data-dir=/tmp/policy-test --dump-dom https://drive.google.com/ | grep -o ERR_BLOCKED_BY_ADMINISTRATOR | head -1
```

It should print `ERR_BLOCKED_BY_ADMINISTRATOR`. Neither this command nor the list has been tried on a Pi yet (CODE).

Android starts dark and then follows the colours of the car screen: `carlinkd` tells it day or night
once that has lasted 5 s, and never while a route may run: when Waze or Google Maps has been open, it
waits until that app is in front with its plain map. Waze and Google Maps follow only when their
own setting for colours follows the system.

After the change to the 4 KiB kernel, repeat the USB role check of `cruiseplay status`.

## Options

`sudo bash deploy/install.sh --help` lists everything. Values you choose are remembered.

| Option | Use |
|---|---|
| `--steps a,b` / `--skip a,b` | Run or leave out single steps |
| `--prebuilt DIR` | Install finished ARM programs instead of building |
| `--with gpsd` | USB GPS receiver, if the truck does not send its position |
| `--with eeprom` | Bootloader: no wait for a USB-PD supply at start, SD card only. Saves some seconds per start. Do the next boot on a good supply |
| `--arm-freq 1500` | Less power, slower. `off` undoes it |
| `--hdmi off` | Switches off HDMI. You then have SSH only |
| `--aac on` | AAC for the [music of the phone](#aac-for-the-music-of-the-phone). `off` removes it |
| `--dock-width PX` | Space for the dock beside Waze and YouTube. 148 fits a screen 882 px high; use about 72 for 800x480. Set `dock_px` under `[apps.waydroid]` to the same number |

**OBD-II adapter:** an ELM327 on a common USB chip appears as `/dev/carlink-obd`. Set
`enabled = true` and `device = "/dev/carlink-obd"` under `[vehicle.obd]`. A USB GPS receiver with
one of the same chips (CH340, FTDI, CP210x, PL2303) gets that name too and is ignored by gpsd;
u-blox receivers with their own USB port are fine.

**Kernel network mode:** after setting `ncm = "kernel"` under `[usb]`, run
`install.sh --steps modules` and reboot. The step removes the block on `cdc_ncm`.

### AAC for the music of the phone

An iPhone streams with AAC when the other side has it, and with SBC when not. PipeWire of Debian comes without AAC, so
it is SBC. **Off by default, and it has never run on a Pi (CODE).**

| Question | Answer |
|---|---|
| Is it better? | Perhaps a little: AAC keeps more of the music at the same rate, but an iPhone agreed on up to 389 kbit/s with SBC here (SEEN), and that sounded good to the driver. Not compared by ear yet (ASSUMED) |
| Can a Pi 5 do it? | Decoding one stereo stream is little work for it (ASSUMED, not measured) |
| Does it cure choppy music? | Probably not, although its packets take a little less time on the radio (ASSUMED). The cushion is there for that: `music_buffer_ms` under `[phone]` (CODE) |
| What if it does not work? | If it cannot be built or loaded, the phone keeps SBC (CODE). If it runs but sounds worse, switch it off: see "The way back" |

**Licence.** The library (`libfdk-aac2t64`, from Debian's `non-free`) is the FDK AAC codec of Fraunhofer. Its licence
grants no patent rights, and Debian leaves the codec out of PipeWire for that. Whether you may use it where you live is
for you to find out. This repository has no part of it, neither source nor binary. Do not pass a built plugin on.

**1. First without it.** Install the new version of CruisePlay alone and let it have one good start. Play music from the
phone for ten minutes and note what `journalctl -b -u carlinkd | grep 'holes in the sound'` says. With both changes at
once nobody knows which one was to blame. Look before the power goes: `-b` shows only the running start of the Pi. After
a drive write `-b -1` for the start before this one; `journalctl --list-boots` lists them all.

**2. Switch it on**, at home, on a good supply and with internet:

    sudo bash deploy/install.sh --steps audio --aac on
    sudo reboot

This refreshes the package lists, installs the library and a compiler, fetches the source of PipeWire from Debian, checks its SHA-256, builds the one
missing plugin, loads it once as a test, and only then puts it into `/usr/local/lib/carlink/spa-0.2`. No file of a package
is changed. It stops when the voltage is too low at that moment, when the version of PipeWire is not one that
`install.sh` lists (now 1.4.2), or when a check fails: then it says `no AAC`. With `--prebuilt DIR` a finished plugin
comes from `DIR/aac` when its `pipewire-version` is the installed one, and nothing is built on the Pi.

**3. Test.** Play music from the phone, then:

    sudo journalctl -b -u carlinkd | grep 'the phone streams'
    sudo journalctl -b | grep -iE 'wireplumber.*(aac|codec|incompatible|plugin)'

* `codec="AAC"`: it works. Settings, iPhone shows the same in the row "Music". Play the same music for ten minutes, skip,
  pause, take a call, let the assistant speak, and compare the holes with those of step 1.
* `codec="SBC"`: the phone may remember the old list. Remove the pairing on both sides and pair again.
* `incompatible ABI version`: the plugin does not fit, and SBC goes on.

Please report the result with experiment E23 in [the research file](../docs/SYNC4-RESEARCH.md#3-known-unknowns-and-experiments).

**The way back:** `sudo bash deploy/install.sh --steps audio --aac off`, then a restart. After an update of PipeWire to a
version that is not listed, the next run of the installer takes the plugin away. Until then PipeWire refuses a plugin with
another interface by itself.

## What the installer changes

| Where | What |
|---|---|
| `/boot/firmware/config.txt`, `cmdline.txt` | A marked block with the USB overlay and faster start; `quiet`, no splash screen, no serial console. The originals stay beside them as `*.fordpilink-orig` |
| Fonts | `fonts-inter`, `fonts-dejavu-core`, and `fonts-noto-color-emoji`, without which emoji on web pages are empty boxes |
| Services | `carlinkd`, `carlink-compositor` (labwc without a display), `carlink-shell`, and `carlink-probe` (off) |
| User | `carlink`, without login; owns `/var/lib/carlink` and `/etc/carlink/secrets` |
| Browser | `/etc/chromium/policies/managed/carlink-google.json`: which sites of Google every Chromium on the Pi refuses. A file of that name that is not from here stays as it is, and the installer says so |
| sudo | One rule: `carlink` may run `/usr/libexec/carlink-intent` as root (checked with `visudo`) |
| Computing time | System services and the services of the users go before Android when both want the processor (`CPUWeight=400` and `IOWeight=400` for `system.slice` and `user.slice`; the second only counts with the card scheduler `bfq`). Android starts 12 s after `carlinkd`, or at once when the car shows our picture. While it starts and the car does not show our picture yet, its own share is 25 in place of 100, for 60 s at most; `carlinkd` may give the sound and its picture encoder a higher priority (`LimitNICE=-11`). When memory runs out, the compositor and the shell are ended last (`OOMScoreAdjust=-500`) |
| Start-up | No desktop, no waiting for the network, no automatic `apt` runs, no cloud-init. The status report `cruiseplay-diag` of the SD card setup is off, because it writes to the boot partition at every start |
| Network | NetworkManager keeps off the car link; `carlink-wifi-on.service` turns the Wi-Fi on at every start; Wi-Fi power saving off; once a minute it asks `network-test.debian.org` whether the internet is there; mDNS on `wlan0` and `eth0` only |
| polkit | One rule: `carlink` may look for Wi-Fi networks, start and stop known connections of any kind, and use the Wi-Fi switch (`/etc/polkit-1/rules.d/50-carlink-wifi.rules`). It may not change or read connections: `carlink-intent` saves a Wi-Fi network, removes one, and never gives out a password. `carlinkd` itself holds file rights near those of root (see `setcap` in `install.sh`), so this protects the passwords from the other programs of `carlink`, not from a broken `carlinkd` |
| Bluetooth, sound | Hands-free unit and loudspeaker for the phone; `carlinkd` passes both on to the car. The sound server of every other user (`/etc/wireplumber`) keeps off Bluetooth |
| Only with `--aac on` | The AAC plugin in `/usr/local/lib/carlink`, and a drop-in for WirePlumber that names this folder (`60-carlink-aac.conf`) |
| Power cuts | Changed data is written to the card after 10 s instead of 30 s, and less of it waits in memory (`/etc/sysctl.d/90-carlink.conf`). `/var/lib/carlink-keep` (only root) holds good copies of the small files with sign-ins, keys and settings: Waze, every app that you install in Android, Android's accounts, the browser profiles, Bluetooth, Wi-Fi networks and CruisePlay's own. They are made in gear P and now and then on the road, never leave the Pi, and a file that a power cut has ruined comes back at the next start (`carlink-mend`, `carlink-mend-later`). See section 3.10 of `docs/ARCHITECTURE.md`, also for what this cannot do |
| Logs | Kept on the SD card (200 MB at most), so a drive that ends in a power cut can be read later |

**No automatic updates:** install them yourself at home now and then
(`sudo apt update && sudo apt full-upgrade`), then test the USB role knob again.

SSH and Tailscale are not touched.

### Privileges

`carlinkd` does not run as root, but it is close to it: it needs `cap_sys_admin`,
`cap_dac_override`, `cap_net_admin`, `cap_net_raw`, `cap_sys_time` and `cap_sys_rawio` for the USB
gadget, the network link, the clock and the USB port's registers (through `/dev/mem`: the kernel's
role switch alone does nothing while the car powers the port). They are attached to the program file, so the programs it starts, such
as Chromium and Waydroid, do not inherit them. Copying a new `carlinkd` by hand loses them; use the
installer.

This is not a wall against a hostile program: Chromium runs as the same user, so a break-out from
Chromium's own sandbox could read the keys, and could start `carlinkd` with settings of its own and
so get nearly root's rights. Keep Chromium up to date.

### Read-only system (not automatic)

A power cut can damage an SD card that is being written. CruisePlay writes its own files safely,
and Raspberry Pi OS offers a read-only mode (`raspi-config`, Performance, Overlay File System).
The installer never turns it on, because then **everything** is forgotten at power-off: Bluetooth
pairings, the Spotify sign-in, destinations, logs. Use it only after moving `/var/lib/carlink`,
`/etc/carlink`, `/var/lib/bluetooth` and `/etc/NetworkManager/system-connections` to a separate
writable partition.

## Problems

```sh
sudo cruiseplay status      # services, USB, voltage, which keys are stored
sudo cruiseplay boot        # how long the last start took, and what was slow
sudo cruiseplay pair        # pair a phone without the truck's screen; it reconnects by itself later
sudo cruiseplay logs        # live log
```

* **No USB role knob:** is `dtoverlay=carlink-dwc2` in `/boot/firmware/config.txt`? Then
  `sudo dmesg | grep -i dwc2`.
* **The Pi does not start after a boot change:** put the SD card in a PC and copy
  `config.txt.fordpilink-orig` over `config.txt`, and the same for `cmdline.txt`.
* **"Car power dropped. Reconnecting":** three starts in a row ended there. See section 3 and
  [P1](../docs/SYNC4-GUIDE.md#p1-the-role-knob-says-host-but-there-is-no-host). The program goes on by itself after 5 s.
* **No sound in calls:** set `bluez5.enable-msbc = false` in
  `/var/lib/carlink/.config/wireplumber/wireplumber.conf.d/50-carlink.conf` and reboot. The next
  `install.sh` run puts the file back, so change `deploy/audio/` too.
* **Calls without sound after a system update:** BlueZ 5.86 and newer has a hands-free part of its own
  that competes with PipeWire for the calls. `install.sh` warns about it and changes nothing.
  `dpkg-query -W bluez` shows the version; trixie's own is 5.82. Do not take `bluez` from Debian
  testing.
* **No music from the phone:** after an update of these files reboot once, so that every sound server
  reads them. On the iPhone, choose CruisePlay in the list of loudspeakers.
* **Choppy music from the phone:** put the Wi-Fi on 5 GHz, and see
  [P16](../docs/SYNC4-GUIDE.md#p16-sound-with-holes-or-missing-words).
* **No picture from the screen session:** `journalctl -u carlink-compositor`.

### Forgotten PIN of the pedal

The button on the pedal unit may be a quick way (as its owner tells; **not tried**, do not rely on it). To set a new PIN:

1. Take the SD card out and put it in a PC, or use the console of the Pi.
2. On the small partition that a PC can read (`/boot/firmware` on the Pi) make a text file with the name
   `cruiseplay-reset-pedal-pin.txt`. Its first line is `RESET PEDAL PIN`.
3. Start the Pi. Within some seconds the old PIN and the waits are gone. When the unit says that it is still locked, the
   page stays, and "unlock" works once without a PIN.
4. Set a new PIN, and delete the file. It counts only once; for another reset change or write it again.

Whoever has the card can do this. Without the card or the console nobody can.

When the locked pedal unit is broken, was taken out or replaced, the right PIN offers "Open without the pedal". The pedal may
still be disabled then. With `open_without_unit = false` below `[pedal_lock]` in `/etc/carlink/carlink.toml` that way is closed,
and only the unit or this reset opens CruisePlay.

A unit that was locked stays under "My devices" after that and cannot be removed: remove the PIN first, then the unit.

Were the files of the lock damaged, the pedal still gets its own curve back, for that is in a file of its own. Is that lost too, it
gets a plain curve, and the screen says so.

## What happens when something fails

| Failure | What follows |
| --- | --- |
| `carlinkd` crashes, or one of its main tasks is lost | the USB port is given back; systemd starts it again after 2 s, and after repeated crashes with growing waits of up to 20 s |
| `carlinkd` hangs | it stops its signs of life, systemd kills it (`WatchdogSec=30`) and starts it again |
| a panic in a task that can stand alone (assistant, vehicle data, sound capture, phone page) | only that task starts again |
| `carlink.toml` or a file below `/var/lib/carlink` is damaged | the broken parts get default values; the log names them and the screen says so for the settings. `carlinkd --check-config` stays strict |
| a power cut damages the map of Waze | the next start of Android finds it and removes it, and Waze loads its map again; its sign-in and settings files come back from a good copy when there is one (where Waze keeps those two is not confirmed). `journalctl -u carlinkd \| grep "files of Waze"`. Not every damage can be found: is the map gray and the log says `tiles=ok`, stop Waze, remove `tiles_nt.db*` in its folder `waze/maps` and open it. Has Waze lost its sign-in without a damaged file, the copies `user.db` and `user.old.db` are in `/var/lib/carlink-keep/com.waze`; with Waze stopped one of them can be put back with `sudo cp -p`, after `user.db-wal`, `-shm` and `-journal` of the live file are removed |
| the disk is full or read-only | everything runs, new settings last until the next start. The pedal can be unlocked but not locked, and each wrong PIN costs at least 30 s |
| Bluetooth, Avahi, PipeWire or WirePlumber crash | restarted without a limit (`50-carlink.conf` drop-ins) |
| no GPU for the screen session | drawn in software, slowly |

## Uninstall

```sh
sudo bash deploy/uninstall.sh             # keeps settings, keys and data
sudo bash deploy/uninstall.sh --purge     # deletes those as well, after a question
sudo reboot
```

It undoes the boot changes, restores replaced files and switches the services it had turned off
back on. Packages, bootloader settings and a Wi-Fi country set with `--wifi-country` stay.

## For developers

`deploy/tests/run.sh` checks the scripts without root or a Pi, in Git Bash or on Linux. It edits
sample boot files and runs the installer and uninstaller in a scratch folder.
`modprobe.d/` and `modules-load.d/` belong to the USB crate; the installer copies them.

### What has been tested

* On Windows (Git Bash): `bash -n` on every script and `tests/run.sh`, including install twice,
  uninstall and the refused options; `xmllint` on `labwc/rc.xml`.
* On a Pi 5: the installer, the USB overlay and role switch, simulated drives, YouTube and Waydroid.
* In one truck: the role switch with the forced host mode, picture in both sizes, sound, touch, the
  voice button, one bridged call, Waze. The guide marks what was [seen](../docs/SYNC4-GUIDE.md#how-sure-each-statement-is) and what was not.
* **Not confirmed:** the repair of files after real power cuts; everything that the guide marks as CODE.
* **Not confirmed either:** the finished programs of a release on a new Pi, and the encoder library of Cisco in a truck.
* **Not run:** `shellcheck`. `tests/run.sh` uses it when it is installed.

### Making a release

On GitHub: Actions, Release, Run workflow, with a version such as `v0.1.0`. It builds the programs in Debian trixie on an ARM
machine, lists the licences of the libraries (`crates/carlinkd/examples/licenses.rs`), packs everything with
`release/pack.sh`, installs the packed file in the container, and drives it with the made-up car. With "draft" it also makes a
draft of the release, which nobody but the owner sees. **Read the draft, install its file on a Pi, drive with it, and only then
publish it by hand.** `pack.sh` refuses programs with a path of somebody's own PC inside, and programs that have the encoder
inside.

### Known gaps

* A plain `cargo build` uses an alpha TLS library. The installer builds with the `tls-native`
  feature of `carlinkd` instead.
* gpsd cannot read `vehicle.nmea_fifo` (`/run/carlink/nmea`): that folder is private because the
  phone book passes through it. Nothing needs it at present.
* The dock width is a fixed number, while the shell works its own out from the size the truck
  reports. A wrong value leaves a gap or hides an edge of the app.
* The address is the Pi's own name, not `car.local` as in the specification. This needs no second
  mDNS name; the installer sets `http.hostname` to match.
