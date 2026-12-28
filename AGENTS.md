# Start page for AI agents

**Purpose.** A Raspberry Pi 5 plays the phone's side of wired CarPlay towards a Ford SYNC 4 head unit. It sends its own picture and sound, runs Waze, Google Maps, Spotify and a voice assistant, and reads touch, position and gear from the
car. Rust, public repository. Tested in **one** 2022 full-size Ford Bronco.

## Reading order

1. [docs/SYNC4-GUIDE.md](docs/SYNC4-GUIDE.md), sections 1 to 3: what happens on the wire. Then [the table of problems](docs/SYNC4-GUIDE.md#51-quick-look).
2. [docs/SYNC4-REFERENCE.md](docs/SYNC4-REFERENCE.md) when you need a message, a field, a limit or a sample. [All values in one block](docs/SYNC4-REFERENCE.md#13-all-values-in-one-block).
3. [docs/SYNC4-RESEARCH.md](docs/SYNC4-RESEARCH.md) before you change a decision or answer an open question.
4. [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): contracts between the crates. Read the section of the crate that you change.
5. The README of that crate, then the code. `carlinkd` and `carlink-core` have none: read the comments at the top of `daemon.rs` and `lib.rs`. `docs/spec/` has byte-level research from **before** the first drive.

## Evidence

Mark every statement about the car. Keep the marks when you quote or summarize, and never turn the third into the first.

| Mark | Meaning |
|---|---|
| **SEEN** | seen in the truck |
| **CODE** | our code does it, not shown separately in the truck |
| **ASSUMED** | a reading or a guess |

When documents disagree: [which one to believe](docs/SYNC4-GUIDE.md#which-document-to-believe). "Works in the simulator" is CODE, not SEEN.

## Rules

1. **No private data in this public repository**, in issues, commits, tests or answers: no positions, NMEA sentences from a vehicle, addresses, places, serial numbers, VIN, MAC or Bluetooth addresses, host, network or tailnet names, IP addresses of a
   person, accounts, contacts, song names. Recordings and `first-contact-*.log` files stay private, and already the names of those files hold an identifier. **So does the normal journal**: at each start `carlinkd` logs the first sentence of every kind in full, with the real position. Made-up samples are welcome when they are labelled.
2. **No key material**: no keys, tokens, certificates or pairing secrets. No text copied from Apple or Ford documents. No instructions for getting around a protection.
3. **No restart of `carlinkd`, no `install.sh --start` and no build in the truck.** A restart costs the power ([P4](docs/SYNC4-GUIDE.md#p4-restarting-the-program-costs-the-power)), and a build overloads the port
   ([P8](docs/SYNC4-GUIDE.md#p8-undervoltage-under-load)). Install at home, the next start of the truck loads the new version.
4. **`carlinkd` needs file capabilities.** They are lost when the file is copied. Use the installer, or set them again as [install.sh](deploy/install.sh) does, and check with `getcap`
   ([P18](docs/SYNC4-GUIDE.md#p18-a-copied-program-file-does-not-start-carplay)).
5. **Nothing is locked, hidden, paused or ended because the vehicle moves or is parked.** Limits for motion may exist only as an option (`[safety]`) that is **off by default**. Gear and speed are there for saving files in time and for the
   map. **The one exception is locking the gas pedal**: it takes the throttle away, which in traffic would be dangerous, so it is accepted only with a fresh report of Park. Unlocking is always possible, in any gear
   ([3.11](docs/ARCHITECTURE.md#311-the-pedal-lock)). The page of a locked pedal does cover everything, moving or not: because of the lock, not because of the motion.
6. **The picture comes first.** No check, app or network may hold up the start of CarPlay.
7. Do not write sizes, ports, endpoints or link values of the car into code. The car names all of them.
8. A power cut can come at any moment: write files with [fsutil.rs](crates/carlink-core/src/fsutil.rs).

## Code map

Every library crate depends on `carlink-core` only, and `carlinkd` joins them. The protocol code takes bytes and time and gives bytes and events, without doing any input or output itself. So it is tested without a car.

| Crate | Purpose | Start reading at |
|---|---|---|
| `carlink-core` | Settings, events, traits | `config/link.rs`, `event.rs`, `transport.rs` |
| `carlink-usb` | Phone on the bus, role switch, car as a device, network over USB | `driver.rs`: `run`, `attempt_once`, `switch_and_host` |
| `carlink-iap2` | iAP2 link, identity, subscriptions | `lib.rs`: `run`, then `session.rs` |
| `carlink-airplay` | Discovery, session, screen, sound, touch | `lib.rs`: `CarPlayService::run`, then `session.rs` |
| `carlink-media` | Capture, colours, encoder, sound graph, touch input | `video.rs`: `run_video`, `input.rs`: `run_input` |
| `carlink-vehicle` | Position, speed, gear, range, clock | `lib.rs`: `VehicleHub`, `nmea.rs` |
| `carlink-phone` | iPhone over Bluetooth, calls | `lib.rs`: `start`, `service.rs` |
| `carlink-pedal` | Throttle controller at the gas pedal | `keeper.rs`, `wire.rs` |
| `carlink-apps` | Android, Waze, YouTube, Spotify, destinations | `lib.rs`, `waydroid.rs`, `navigation.rs` |
| `carlink-assistant` | Voice assistant | `session.rs`, `tools.rs` |
| `carlink-shell` | The picture that the driver sees | `app.rs`, `ui/` |
| `carlinkd` | The daemon: wiring, saving, settings | `daemon.rs`: `run`, `link.rs`: `host_phase` |

| Question | File |
|---|---|
| How is a USB request answered? | `carlink-usb/src/ep0.rs`, `classify` |
| How does the Pi really become host? | `carlink-usb/src/dwc2.rs`, `role.rs` |
| When is the power guard set and cleared? | `carlink-usb/src/boot.rs` |
| When is the phone presented again? | `carlink-usb/src/ffs.rs`, `represent_grace_ms` and `represent_quiet_ms` |
| What happens when the car drops off for a moment? | `carlink-usb/src/reclaim.rs`, `supervise` |
| Which iAP2 message is which? | `carlink-iap2/src/csm.rs`, module `id` |
| Which start signal won? | `carlink-airplay/src/discovery.rs` |
| What did the car send? | `carlink-airplay/src/channel.rs`, `handle` |
| Who owns the screen or the sound? | `carlink-airplay/src/modes.rs` |
| When may turns go to the car's own displays? | `carlinkd/src/directions.rs` |
| How does the lock speak to the pedal unit? | `carlink-pedal/src/lock.rs`, `keeper.rs` |
| Which files are kept in two copies? | `carlink-core/src/pair.rs` |
| When may the pedal be locked, and what is shut then? | `carlinkd/src/lock/mod.rs`, `lock/people.rs` |
| What comes back after a start? | `carlinkd/src/resume.rs`, the intro in `intro.rs` |
| Which lists does the iPhone give, and when is it asked again? | `carlink-phone/src/pbap.rs` |
| What happens when the Pi gets another network? | `carlink-apps/src/way_out.rs` |
| When is everything written to the card? | `carlinkd/src/flush.rs` |
| What does each setting do? | [carlink.example.toml](deploy/carlink.example.toml), `carlink-core/src/config/` |

Outside the crates: `deploy/` (installer, services, USB overlay, `release/` for finished programs), `android/location-helper` (Java app that passes the position on), `vendor/` (changed copies of other projects).

## Build and test

Rust 1.90 or newer, edition 2024. **No check runs by itself, so run them yourself.** Only a release is built on GitHub, when the owner starts it ([how](deploy/README.md#making-a-release)). For one crate use `-p <crate>` in place of `--workspace`.

| Check | Windows PC | Linux PC | Pi (at home) |
|---|---|---|---|
| `cargo fmt --all --check` | yes | yes | yes |
| `cargo test --workspace` | yes, about 12 minutes with the first build on one PC | yes, with some more tests of the Linux parts | yes, slow |
| `cargo clippy --workspace --all-targets -- -D warnings` | yes | yes | yes |
| `cargo check --workspace --target aarch64-unknown-linux-gnu` | yes. Checks the Linux code without running it; needs that Rust target | yes | not needed |
| `cargo run -p carlinkd -- --simulate-for 30` | yes, with a test picture | yes, the real picture if the compositor runs | yes |
| `carlinkd --print-default-config`, `--check-config --config FILE` | yes. Without `--config` it looks for `/etc/carlink/carlink.toml` | the same | yes |
| `bash deploy/tests/run.sh` | yes, in Git Bash | yes, with more checks if `shellcheck` and `dtc` exist | yes |
| `node --test crates/carlink-apps/tests/web/*.mjs` | needs Node | the same | the same |
| `sh android/location-helper/test.sh` | needs a JDK, 17 or newer; in Git Bash | the same | the same |
| OpenH264 (`--features carlink-media/openh264`) | needs a C++ compiler | the same | the installer builds it |
| OpenH264 of Cisco (`--features carlink-media/openh264-library`), in releases | tests need `CARLINK_TEST_OPENH264=` a library of Cisco for the PC | the same | the installer fetches it |
| Phone on the bus, role switch, `carlink-probe` | no | no proof | yes |
| Capture, touch, sound server, Bluetooth | no | partly | yes |

Tests marked "ignored" need something special: `ffmpeg` with x264, a Chromium, a stored Spotify sign-in, a real or made-up USB device, or release mode. The build rules, for example "no C code in the usual build", are in
[ARCHITECTURE.md, section 9](docs/ARCHITECTURE.md#9-build-rules).

**Simulator.** `--simulate` runs the whole daemon with a made-up car, `--simulate-size 1920x886` changes its screen, `--simulate-drive FILE` drives it with NMEA lines ([sample](docs/samples/made-up-drive.txt)) and needs `--simulate` too, also beside `--simulate-for`. WARN lines about the shell, touch, sound nodes and Waze are normal on a PC.
It also tries `sudo -n` for the helper of the Android apps; without that helper this fails and changes nothing. It skips USB and power, and
[differs from SYNC 4](docs/SYNC4-RESEARCH.md#5-what-the-made-up-car-does-differently).

## Handle a new message from the car

Unknown messages do no harm: both sides log them, and nothing else happens. Look at the raw content first, in the private first-contact file. Write a made-up sample for the test, never the real bytes.

**iAP2** (`crates/carlink-iap2/src/`)

1. `csm.rs`: the number in the module `id` and its name in `name()`.
2. `features.rs`: a function that reads the fields. A missing or odd field must not be an error.
3. `lib.rs`: an entry in `Iap2Event`, if somebody outside needs it.
4. `session.rs`: a line in `match msg.id`. Without one the message goes to `unhandled()`, which reports each number once for a link.
5. `crates/carlinkd/src/link.rs`, `on_event`: what the daemon does with the event.
6. `testing.rs`: let the made-up car send it, then test in `session.rs`.
7. If we answer: the car must list the number in field 7 of `1D01`. Otherwise `send_gated` holds it back. If the car has to be asked first, ask only for what it declares.

**CarPlay command** (`crates/carlink-airplay/src/`)

1. `channel.rs`: a line in the `match` of `handle`, and an entry in `CarEvent`. Unknown types already get 200 and the log line `car command acknowledged`.
2. `session.rs`, `on_car_event`: the work. It starts after the answer has gone out, and must not hold it up.
3. A test beside each of the two.

**Then** write the message into the [reference](docs/SYNC4-REFERENCE.md), marked SEEN only when it is in a recording from a vehicle. Run the tests of the crate, `clippy` and the simulator.

## When you change something

- New knowledge about the car goes into the guide or the reference, with its mark. A decision that others may question gets a line in the [decision log](docs/SYNC4-RESEARCH.md#1-decision-log).
- Say each thing in one place and link to it.
- Say in your report what you ran and what you could not run. A passing simulator does not prove anything about USB, power or the real car.
