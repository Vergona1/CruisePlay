# CruisePlay

**A Raspberry Pi 5 that plugs into a Ford with SYNC 4 and puts its own apps on the big screen.** The car treats it like an iPhone with CarPlay, over one USB cable that also powers it. Written in Rust.

![The home screen in the wide layout](docs/images/home.png)

> **Work in progress, tested in one vehicle:** a 2022 full-size Ford Bronco with SYNC 4. It may not work in yours yet. This is an unofficial hobby project, not affiliated with or endorsed by Apple or Ford.

**Jump to:** [What it does](#what-it-does) · [How it works](#how-it-works) · [Try it](#try-it) · [Does it work?](#does-it-work) · [Guides](#guides) · [Code](#where-things-are)

## What it does

| | |
|---|---|
| ![Music with the next turn in the side bar](docs/images/music-turn.png) | **Maps and music together.** Waze and Google Maps run on the Pi. The next turn can stay in the side bar while another app is open ([how, and how to switch it off](#good-to-know)). |
| ![Music library](docs/images/music-library.png) | **Spotify, built in.** Library, search, playlists and podcasts, made for a car screen. More pages: what comes next (Up next), lyrics, sleep timer, speed of podcasts, other devices, quality and loudness. It needs Spotify Premium. These new pages have [not been tried with a real account in the truck](#does-it-work) yet. |
| ![Favorites on the phone screen](docs/images/phone.png) | **Phone.** Calls, favorites, recents and contacts from your iPhone over Bluetooth. |
| ![An answer of the assistant](docs/images/assistant.png) | **Voice assistant.** The voice button in the car starts it. It can start a route, play music or make a call. It needs your own OpenAI API key. |
| ![Starlink status](docs/images/starlink.png) | **YouTube and Starlink.** Videos on the car screen. The map of what blocks the sky above a Starlink dish, its speed, delay, power and warnings. |

It also has a light look, and fits both sizes of the SYNC 4 picture:

| Light | Small layout |
|---|---|
| ![The home screen in the light look](docs/images/home-day.png) | ![The home screen in the small layout](docs/images/home-small.png) |

<sub>The pictures are drawn by the real interface of this project with made-up names, songs and numbers. They are not photos of a car.</sub>

## How it works

```mermaid
flowchart LR
    phone["iPhone"] -- "Bluetooth: calls, contacts, music" --> pi
    net["Wi-Fi in the car"] -- "internet" --> pi
    pi["Raspberry Pi 5<br/>apps, music, assistant"] -- "USB: picture and sound" --> car["Ford SYNC 4<br/>screen and speakers"]
    car -- "USB: power, touch, voice button,<br/>microphone, speed, position" --> pi
```

The Pi draws every screen itself and sends it as CarPlay video. SYNC 4 sends back touches, sound from the microphone and some data such as speed, gear and position. The Pi has **no access to steering, brakes or other controls of the vehicle**.

## Try it

**Without a car or a Pi:** look at the interface on a PC with [Rust](https://rustup.rs) installed.

```sh
git clone https://github.com/Vergona1/CruisePlay.git
cd CruisePlay
cargo run -p carlink-shell -- --demo
```

**In a car** you need:

- a Raspberry Pi 5 (8 GB is what we use) and a good SD card
- a USB-C data cable to the CarPlay port of the car
- a Ford with SYNC 4, and some patience

**Install:** [the installer](deploy/README.md#1-install) builds the programs on the Pi and makes all settings, also for the start. Finished programs that install with one command are prepared, but not released yet.

Then follow the [path from an empty SD card to a picture](docs/SYNC4-GUIDE.md). It says what you should see at each step, and what to check if you do not.

## Does it work?

| Part | State |
|---|---|
| Picture in both sizes, touch, music, voice button | Works in our truck |
| Waze with the position from the car | Works in our truck |
| The new Spotify pages (More, Up next, library, lyrics, sleep timer, devices, sound) | In use in our truck, and the driver reports that they work. Not every button was tried one by one |
| Next turn on the car's own displays | The car accepted our first turns. Whether a display shows them, nobody has seen yet. [Experiment E11](docs/SYNC4-RESEARCH.md#3-known-unknowns-and-experiments) |
| Speed, gear and other data from the car | Read in our truck, [some values not proven yet](docs/SYNC4-GUIDE.md) |
| Phone calls | Work in our truck, tried a few times only |
| Music from the phone over Bluetooth | Works in our truck, without choppy sound on the last drive |
| Contacts, favorites and recent calls | The iPhone often refuses them, also unlocked. After it had forgotten the truck's own Bluetooth they came at once, seen in one start. The Pi keeps asking. [More](docs/SYNC4-GUIDE.md#p22-the-iphone-does-not-give-its-contacts-and-calls) |
| Start of CarPlay | Mostly 2 to 3 seconds after the Pi is up. When SYNC itself is not ready it can take minutes, once almost fifteen. [Why](docs/SYNC4-GUIDE.md#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch) |
| YouTube, Starlink | Works on the Pi, full test in the truck still open |
| Sudden power cuts | Files are saved, checked and restored, but without a battery nothing is certain |
| Other Fords | **Unknown. [Tell us what you measured](docs/SYNC4-RESEARCH.md)** |

## Guides

- **[How Ford SYNC 4 talks to a CarPlay device](docs/SYNC4-GUIDE.md):** every step, every problem we met and how it was fixed. Start here.
- **[Message reference](docs/SYNC4-REFERENCE.md):** what both sides send, with fields and times.
- **[Research notes](docs/SYNC4-RESEARCH.md):** what was tried and what is unknown.
- **[Experiments](docs/SYNC4-RESEARCH.md#3-known-unknowns-and-experiments):** what is still open and how to find out, with a short introduction for newcomers. Many need only a normal drive.
- **[Installer](deploy/README.md)** and **[state for developers](HANDOFF.md)**.
- **[AGENTS.md](AGENTS.md):** start page for AI agents.

## Where things are

| Path | Contents |
|---|---|
| `crates/` | Rust workspace |
| `AGENTS.md` | Start page for AI agents: code map, build and test, rules |
| `docs/SYNC4-GUIDE.md` | How SYNC 4 communicates, problems and fixes, from an empty SD card to a picture |
| `docs/SYNC4-REFERENCE.md` | Messages, fields, state machines, times, samples |
| `docs/SYNC4-RESEARCH.md` | Decision log, open questions with experiments, report template |
| `docs/ARCHITECTURE.md` | Design and crate contracts |
| `docs/STARLINK.md` | The Starlink app |
| `docs/design/` | Style guide of the car screen |
| `docs/images/` | Pictures for this page |
| `docs/spec/` | Research notes per subsystem, written before the first drive |
| `deploy/` | Installer, services, USB overlay, SD card and Wi-Fi setup scripts |
| `android/` | Location helper for the Android apps |

## Good to know

**iPhone contacts.** On the iPhone open Settings > Bluetooth, tap (i) next to the car's name and turn on Sync Contacts, Phone Favorites and Phone Recents. Favorites and recent calls are never written to the card.

**Updates.** Install `carlinkd`, `carlink-shell` and `/usr/libexec/carlink-intent` together, from the same version.

**What CruisePlay changes in Android.** At each start `carlinkd` empties the status bar, switches off the banners of notifications (heads-up, for all apps) and takes the right to picture in picture from Google Maps and Waze, whose small floating map covered other apps. The notifications themselves still arrive, and YouTube and all other apps keep their picture in picture. `quiet_apps = false` under `[apps.waydroid]` brings back what was set in Android before, at the next restart of `carlinkd`. `deploy/waydroid-setup.sh configure` also switches off the opening film of Android, so that apps open about 8 s sooner after power-on (expected, not measured yet); `--boot-film` keeps it.

**Gmail, Drive and the like stay closed.** One Google account is signed in for Google Play and YouTube, and everybody in the truck can touch the screen. So Gmail, Drive, Photos, Calendar, Chrome, the Google app and others are switched off in Android, and the browser refuses the sites of Google. `google_account = "shared"` under `[apps]` opens them. This does not close the account itself: Google Play stays open, and [another mail program that somebody installs there is not stopped](crates/carlink-apps/README.md#what-this-does-not-cover). The safe way is a Google account of its own for the truck, without mail and files.

**Reading the next turn is on by default** (`nav.control.turns = true`). A helper app inside Android reads the notifications of Waze and Google Maps, and Waze's turn panel while Waze is in front, to show the next turn in the side bar, also beside other apps, and on the home screen, while the map is not in front, and on the car's own displays (`iap2.guidance`, "Directions on the car's displays" in the settings under Vehicle; the car accepted them, but whether it shows them is [not known](docs/SYNC4-REFERENCE.md#35-turns-on-the-cars-own-displays)). **This probably conflicts with Waze's terms**, which forbid automated access to its content. Whoever does not want that sets `turns = false` in the settings file and starts `carlinkd` again; then there is no next turn anywhere.

**Names and logos.** Waze, Google Maps, YouTube, Spotify and Starlink are names and marks of their owners. The app icons here are our own drawings, made so that you find the app at a glance. This project is not connected with any of these companies.

**The old name.** Until December 2026 this project was called FordPiLink. The Android helper (`org.fordpilink.location`), two folders of the installer and its marks in the boot files keep that name, so that systems which are already installed go on working. The command `sudo fordpilink` works there too.

## License

Copyright (C) 2026 vergona.

CruisePlay is under the [PolyForm Noncommercial License 1.0.0](LICENSE.md). In short: you may use, change and share it for free for **noncommercial** purposes, such as hobby projects, study and research. You may not sell it or use it commercially without permission. If you pass it on, pass on the license and its `Required Notice:` line too. It comes with **no warranty**. The license text decides, not this summary.

The source is open to read, but this is not an "open source" license in the usual sense. For commercial use, [open an issue](https://github.com/Vergona1/CruisePlay/issues) and ask.

The four libraries in `vendor/` come from [librespot](https://github.com/librespot-org/librespot) with our changes and keep their own MIT license ([audio](vendor/librespot-audio/LICENSE), [connect](vendor/librespot-connect/LICENSE), [core](vendor/librespot-core/LICENSE), [playback](vendor/librespot-playback/LICENSE)). Other libraries that are downloaded for the build keep theirs. CarPlay, iPhone, Ford, SYNC, Waze, Google Maps, Spotify, YouTube and Starlink are names of their owners.
