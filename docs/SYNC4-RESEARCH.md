# SYNC 4 over CarPlay: decisions, unknowns, experiments

For people and AI agents who want to go on from here. How it works is in [SYNC4-GUIDE.md](SYNC4-GUIDE.md), messages and fields are in
[SYNC4-REFERENCE.md](SYNC4-REFERENCE.md). The marks **SEEN**, **CODE** and **ASSUMED** have the [meaning of the guide](SYNC4-GUIDE.md#how-sure-each-statement-is).

## Contents

1. [Decision log](#1-decision-log)
2. [The audit list today](#2-the-audit-list-today)
3. [Known unknowns and experiments](#3-known-unknowns-and-experiments)
4. [A possible early sign of the cut](#4-a-possible-early-sign-of-the-cut)
5. [What the made-up car does differently](#5-what-the-made-up-car-does-differently)
6. [Measuring another Ford](#6-measuring-another-ford)

---

## 1. Decision log

What was tried, what happened, what we do now. The details of the problems are in [section 5 of the guide](SYNC4-GUIDE.md#5-problems-and-fixes).

| Question | Tried or considered | What happened | Decision | Evidence |
|---|---|---|---|---|
| Become USB host | Write `host` to the kernel's role knob | The knob reads `host`, no car appears, the power goes after 1.1 s | Force the mode in the controller, then check it | SEEN, [bccacb8](https://github.com/Vergona1/CruisePlay/commit/bccacb8) |
| The Pi restarts at the switch | Blame the supply, plan a battery | The voltage was normal | Dropped for the switch. Still the best cure for damaged files | SEEN |
| Guard against restart loops | Pause 120 s after three failures | It also punished a crash of ours, and hid the phone from the car | 5 s, and the marker goes once the car is found | SEEN, [2267f35](https://github.com/Vergona1/CruisePlay/commit/2267f35) |
| When to write that marker | After the ACK | The car may cut the power first | Before the ACK. 9 to 82 ms were always accepted | SEEN |
| No role switch request | Wait 45 s; present the phone again quickly | The car asks ten times in 9 s and is silent then. One start waited the full 45 s for nothing and had the request 1.4 s after presenting again. 36 times presenting again did no harm. But SYNC decides: once seven presentings were needed | 3 s after the last question (`role_switch_quiet_ms`), else 45 s ([P2](SYNC4-GUIDE.md#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch)) | SEEN, [0be162d](https://github.com/Vergona1/CruisePlay/commit/0be162d) |
| Network over USB | The kernel's `cdc_ncm`, or our own code | The kernel driver was never tried in the truck | Our own with a TAP. It logs every step and can claim the car again | CODE |
| The first network block fails | End the attempt | That is a role change, which can cost the power | Repeat 5 times, then claim again without a role change | SEEN, [2267f35](https://github.com/Vergona1/CruisePlay/commit/2267f35) |
| Start of CarPlay | iAP2 `4301`, the invite, our own attempt | SYNC 4 does not list `4301`. The invite works | Invite first, own attempt after 3 s | SEEN |
| Security | Without pairing first, or pairing with a PIN | Without pairing was accepted every time | Without pairing first, the paired way in reserve | SEEN |
| When is a session dead | Three missed `/feedback` | The car answers one by one, so a slow SETUP holds the answer back | 10 s | CODE |
| Wide screen | Search for the right size | The car names it only after the offer | Offer `viewAreas` | SEEN, [0d656a6](https://github.com/Vergona1/CruisePlay/commit/0d656a6) |
| Empty wide page | Look at the encoder and at Android | The session was healthy, the page empty | Name the visible area in the video header | SEEN, [b67be80](https://github.com/Vergona1/CruisePlay/commit/b67be80) |
| Change of the area | Treat it as a new display | It would restart the encoder and Android | One stream size, only the drawing area moves | [7a2779f](https://github.com/Vergona1/CruisePlay/commit/7a2779f), [37e3c3c](https://github.com/Vergona1/CruisePlay/commit/37e3c3c) |
| Video encoder | Hardware, `ffmpeg` with x264, OpenH264 | The Pi 5 has no H.264 encoder in hardware. Each IDR on request restarts `ffmpeg` | OpenH264, one thread, one slice | CODE |
| Capture and encoding | One after the other | 13 to 16 pictures a second | Two threads, the newest picture wins | SEEN, [dc041b2](https://github.com/Vergona1/CruisePlay/commit/dc041b2) |
| Automatic sharpness of maps | Aim at 30 pictures a second; later never go back up | Maps became coarser than needed | Stay sharp, step down only below 20 | [7fdd175](https://github.com/Vergona1/CruisePlay/commit/7fdd175), [ce5326e](https://github.com/Vergona1/CruisePlay/commit/ce5326e), [8f0815b](https://github.com/Vergona1/CruisePlay/commit/8f0815b) |
| Waze without roads | Force a redraw | No effect | Off. The cause was a damaged file | SEEN, [1d44722](https://github.com/Vergona1/CruisePlay/commit/1d44722) |
| Speed | Take the newest slot of `PASCD` | The last slots are empty and say 0 | The last slot that is not zero | [98e457e](https://github.com/Vergona1/CruisePlay/commit/98e457e) |
| Speech | Drop the oldest sound when the buffer is full | Words were lost | Slow the sender down, drop nothing | SEEN, [42f4341](https://github.com/Vergona1/CruisePlay/commit/42f4341) |
| Holes in the music of the phone | A setting of PipeWire; longer cycles; PipeWire 1.6.9 from backports; a cushion of our own | 1.4.2 has no setting for its Bluetooth buffer (read in the source), and a newer sound server is a big step for the calls too | Our own cushion, 200 ms, only for this music. The price: the sound of a video on the phone is late by as much | CODE |
| Holes in the voice of a caller | A cushion as for music; a newer PipeWire | A cushion delays the talk of both sides, and a newer sound server is a big step | Filled in with the last period of the voice, 4.5 ms later | CODE |
| AAC from the phone | Build all of PipeWire; its one plugin; a binary in the repository | Debian leaves AAC out because of the library's licence | One plugin, built by the installer from the checked source, off by default | CODE, never run on a Pi |
| Picture encoder in a release | Compiled in; from Debian; from Cisco | Cisco pays the fee for the H.264 patents only for its own library, and only when each device fetches it by itself. Built on your own Pi, the encoder is compiled in as before | The installer fetches Cisco's library and checks its SHA-256; without it `ffmpeg` | CODE, not in a truck yet |
| Prepare for the cut | Close the apps in P | P does not mean that the drive is over | Only write and copy. Nothing closes | [d830520](https://github.com/Vergona1/CruisePlay/commit/d830520), [4bca96f](https://github.com/Vergona1/CruisePlay/commit/4bca96f) |
| Files that survive | A read-only system, `data=journal`, the browser cache in memory, a card for constant writing | Considered, not built | See [ARCHITECTURE.md, 3.10](ARCHITECTURE.md#310-power-cuts) | |
| Start intro | A film in the video stream; a splash program; drawn live by the shell | Not tried in the truck. A film has to be hidden when somebody touches, and it ends in a picture that may differ from the real one | Live over the real home screen, so that a touch counts from the first picture and the end is exact ([3.9a](ARCHITECTURE.md#39a-the-start-intro)) | CODE. What SYNC shows just before our first picture, and the load of the first 2 s, were never measured |
| Turns on the car's own displays | Off until tried when parked; on without a guard | Nobody would ever see them; a car that refuses them could cost CarPlay at each start. The car took our first ones | On, as a trial with a note on the card before the first turn. [What a break means](ARCHITECTURE.md#61-turns-on-the-cars-own-displays) | Accepted: SEEN once. Drawn by a display: open, E11. Effect on the speed limit sign: open, E24 |
| A new network on the road | Trust the open connection | The Pi joins the Wi-Fi at home and loses it about 95 s later. The connection stayed "established" and dead | Watch the own address of the way out, and connect anew ([P21](SYNC4-GUIDE.md#p21-an-online-service-is-dead-after-the-truck-has-left-home)) | Fault SEEN, fix CODE, [a0f5956](https://github.com/Vergona1/CruisePlay/commit/a0f5956) |
| Music without internet | Six songs ahead; an hour of them on the card; an hour in memory | On a drive the music stopped with the internet and went on only at the phone. One request without an answer held up all loading, and nobody noticed for minutes that the connection was dead | An hour in memory, a limit for each request, and a loaded song plays as soon as the next one is late ([how](../crates/carlink-apps/README.md)). The card is spared, and a power cut costs only the songs | Stop reported from the truck, causes read in the code, fix CODE |
| The iPhone refuses its lists | Three more tries, then a button | Nobody pressed it, and the phone was unlocked later | Ask as long as the phone is connected, no button ([P22](SYNC4-GUIDE.md#p22-the-iphone-does-not-give-its-contacts-and-calls)) | Refusal SEEN, fix CODE, [3dfac93](https://github.com/Vergona1/CruisePlay/commit/3dfac93) |
| Two phones in the truck | Use the phone that had the last call | Not seen in the truck. In the code one call on the second phone made it the phone in use, also for the next start, with its contacts | A call only lends a phone. The one of the last drive stays, unless another one is alone for 20 s ([README](../crates/carlink-phone/README.md#two-phones-at-once)) | CODE; the 20 s are ASSUMED |
| Theft protection with the pedal unit | Lock only the screen, or allow locking in any gear | A lock of the screen alone would pretend that the pedal is off. Without throttle in traffic somebody can get hurt | The lock is in the unit, only its own word counts, and only one that came after the write, and it is set only in Park: the one exception to "no limits because of the motion" ([3.11](ARCHITECTURE.md#311-the-pedal-lock)) | CODE, with a made-up unit |
| Restart without losing power | Leave the Pi as host for the next process | Not built, the reaction of SYNC is unknown. Before the role switch a restart kept the power (SEEN once) | Open: experiment E1 | |

**Lessons**

- Check every success that a kernel file reports a second time at the hardware.
- Do not read a symptom through your favourite cause. Record the voltage *and* the mode of the controller.
- A made-up car proves the logic, not the first real USB device.
- Change one thing for each start, and write down which setting that start used.

---

## 2. The audit list today

[AUDIT-FINDINGS.md](AUDIT-FINDINGS.md) is from before the first drive. These are the points that matter for SYNC, checked in today's code. Others were not checked again.

| Finding | Now |
|---|---|
| Unpaired session, discovery and sound missing | built, SEEN |
| Bodies answered only after our own `modesChanged` | fixed: the answer goes first |
| The end of a session sends nothing | fixed (`goodbye()` in `session.rs`). The car's reaction is not recorded |
| Marker written after the ACK | fixed |
| The request `81 06`, value `2100`, refused | fixed |
| A reset before the first SYN ends the link; a later equal SYN is ignored | both fixed, with tests in `link.rs` |
| The phone's identifier was new in every session | fixed, it is stored |
| Temperature always Celsius | a setting. The real unit is open |
| Certificate and signature of the car | still **not checked** |
| The number of calls in `4158` was always 0 | fixed |
| Turns for the car's own displays left unanswered | built, and accepted by the car (SEEN once). Whether a display draws them is open |
| A dead connection after a change of the network | not in the list, found on a drive: [P21](SYNC4-GUIDE.md#p21-an-online-service-is-dead-after-the-truck-has-left-home) |
| The time limit of a talk with the assistant (120 s then) cut it off in the middle | fixed: the usual limit is 10 minutes, and the running answer is finished |

---

## 3. Known unknowns and experiments

**New here? Read this first.** SYNC 4 comes without a public description of what it expects from a phone. We only know what one truck did in front of us. Each row below is one
open question, and a way to answer it. An answer makes a start faster, saves a file, or lets us drop a guess from the code. You need no knowledge of Rust for most of them: you change one line in the settings file at
home, drive or park as the row says, and read the log afterwards. A result of "nothing changed" is worth as much as a success.

| What it takes | Experiments |
|---|---|
| **Only a normal drive.** Change nothing, look at the log at home. Notes are best made by a passenger, or after parking | E2, E4, E11, E18, E20, E22, E26 |
| **One changed setting**, then a normal start or drive | E5, E6, E7, E8, E24 |
| **At home, without the truck**: the phone, the Pi and a good power supply | E23, E27 |
| **A visit to the parked truck**: press, tap, switch or measure something | E3, E9, E10, E12, E13, E14, E16, E17, E19, E28, E29 |
| **A test build** by somebody who can change the program | E1, E15, E21 |
| **Waiting for luck**: nobody can call it up, so know what to save when it happens | E25 |

**What can go wrong.** E1, E3 and E19 **can or will cost the power of the Pi**: the port goes off, the Pi stops without warning and starts again, and a file that is being written may be lost. Do them parked, with nothing important open. E8 can end
in a start without CarPlay, so go back to the usual setting at home. E16 needs a meter in the cable and reaches the limit of the port on purpose. The others cost at worst one start without a picture. No experiment sends anything to the
functions that drive, brake or light the truck, and none needs attention from the driver on the road.

**What to do with a result.** Write it down with its mark, SEEN only for what somebody saw in a vehicle, and send it with the [report template](#63-report-template). Another Ford is as welcome as another start of this one.

**Rules for all.** Park first. Where a row needs a drive, a passenger looks and writes. Change the setting at home and let the next start of the truck load it. One change for each start. After each change, check the file with
`carlinkd --check-config --config FILE`: a value that the program refuses is replaced by the default, with only an error line in the log. Record with `fsync` for each line: 5 V, mode of the controller, state of the port, log of the
program ([how](SYNC4-GUIDE.md#73-collecting-your-own-data)). Compare at least five starts with the change and five without, because single starts vary. Keep the recordings private.

| # | Unknown | Do | Record | What the result means |
|---|---|---|---|---|
| E1 | Does the port stay on when only the *program* ends, but the Pi stays host? Known: before the role switch, still as a phone, a restart kept the power (SEEN once) | Needs a small test build that stops without writing the role knob. At home first. Expect a restart of the Pi | 5 V, `usb_role`, bus, time until the cut | Stays on: a restart without power loss is possible. Goes off: closing the interfaces alone is enough for the car, drop the idea |
| E2 | Is "screen taken" an early sign of the cut? ([section 4](#4-a-possible-early-sign-of-the-cut)) | Change nothing. Note by hand: stop button, door, reverse gear, camera, radio page | `changeModes`, gear, position reports, 5 V, all in time since the kernel start | Always some seconds before the cut: a useful hint. Also with the camera or the radio: only a hint together with gear P |
| E3 | How long does the port live after the engine is off, and after P? | Stop the engine, first with the door shut, then with the door opened | 5 V every 100 ms, gear, age of the last report | A fixed time gives a budget for saving. A change with the door shows the trigger |
| E4 | Why is the role switch request sometimes slow? **Partly answered:** SYNC decides, it also comes without a new presenting, once it took 93.7 s after the power, and on one day about 390, 608 and 880 s (SEEN). Probably the port has power before SYNC is awake (ASSUMED) | Note for each start: cold or warm truck, how long it was off, whether the engine was cranked or started from afar, when the driver got in, whether the screen was on, other phones near | `gadget presented`, `C0 53`, first HID message, `40 51`, all in time since the kernel start | Slow only after a long stop: SYNC is still starting. Random: something else |
| E5 | Does presenting again help? **Mostly answered:** it does no harm (36 times), it does not seem to wake SYNC, and it brings the request 0.1 to 0.4 s later when SYNC is ready. Open: is 3 s of silence the best wait? | `role_switch_quiet_ms` 3000 in some starts, 2000 or 10000 in others. The program refuses 1 to 1999, because the car asks once a second | Time from the first presenting until `40 51`, and how often we presented | The same total time: leave it. Sooner with 2000: shorten it |
| E6 | Does our own attempt after 3 s disturb the invite? | `start_trigger = "invite"` under `[carplay]` | Late invites, port 7000, picture | Late invites now lead to a picture: wait longer before our own attempt. No change: SYNC was not ready |
| E7 | Is the wait of 220 ms needed, and why does the first block fail? | `ncm_alt_setting_delay_ms` 0, 220 and 500 | `NCM bulk OUT transfer error`, time to the first frame. So far: 14 of 22 starts, and once more with errors for about 0.6 s | Fewer errors with 500: the car needs time. No change: another cause |
| E8 | Does the kernel's `cdc_ncm` work? | `ncm = "kernel"`, and unblock the module ([how](../deploy/README.md#options)), only for this test | Interface, link-local address, invite, pictures a second | Works: a simpler way exists. Fails: note the step, go back |
| E9 | What does `nightMode` follow? | Lamps on and off, display mode in the Ford menu, tunnel or dusk | `/info`, and "first command of type" in the first-contact file. For later changes add one log line in `channel.rs` | Follows the lamps or the menu: maps can follow it. Never sent: read it at the start only |
| E10 | Where do the media keys of the steering wheel arrive? | Press each key once, 5 s apart, with CarPlay in front, then with the radio in front | First-contact file: the first eight raw reports of each input device. Also `iap2 <-` lines | In PlaybackButtons: HID. In an iAP2 message: there. Nowhere: SYNC keeps them |
| E11 | Do the car's displays show our turns? **Half answered:** the car asked for displays 2 and 1 and accepted the first turns (SEEN). Nobody has looked whether one draws them | They are on by default, so a drive with a route is enough: a passenger looks behind the wheel. To see every kind of arrow when parked: `guidance_demo = true` under `[iap2]`. It sends a made-up route of 60 s once, when the car has asked and stands still | What the cluster shows, page by page. The log lines of [reference, 3.5](SYNC4-REFERENCE.md#35-turns-on-the-cars-own-displays), `5201`, `5202` | Shown: note which fields. Nothing: compare the fields that the display declares |
| E12 | Units of range and temperature | Read the dashboard at the same moment. Switch SYNC between miles and km and look again | Log line `iAP2 vehicle status changed (raw values)` | The raw value follows the menu: units change with it. Stays: a fixed unit |
| E13 | Echo, and lowering of the radio | Play a constant tone as a prompt over the radio. Then speak while the assistant is silent, and while it talks | `rms_dbfs` of the microphone lines, and listen | The tone is hardly in the microphone: the car removes echo. Strong: we must do it |
| E14 | Touch at the edges | Tap the four corners and the middle in both sizes | Raw X and Y, position after conversion | [How to read the error](SYNC4-GUIDE.md#43-touch-and-buttons) |
| E15 | Was the zero area the only cause of the empty page? | Test build that writes zeros in bytes 32 to 47 in the wide layout | Somebody looks at the screen; header line in the log | Empty again: proven. A picture: a second cause existed |
| E16 | How much current does the port give? | USB meter between truck and Pi. Idle, map moving, everything busy. No builds | Current, `EXT5V_V`, `get_throttled` | The voltage falls below about 4.8 V at a certain current: that is the practical limit |
| E17 | What are `00B0` to `00B4`? | Only log. Do **not** send guessed messages | Message number, length, and what the driver did | A link with a door, a user profile or a setting gives a meaning. Without one, leave it open |
| E18 | Would SYNC ever ask for pairing? | Change nothing. Look after each update of SYNC | Status of the first SETUP, `profile=` | `403`: the paired way in our code gets its first real test |
| E19 | Reaction to a proper goodbye | At the end of a visit: `systemctl stop carlinkd`. It sends TEARDOWN first. Expect a power cut | Answers to TEARDOWN, CarPlay page on the screen, time until the cut | The page closes cleanly: good for a later hand-over. A cut at the same time as without a goodbye: the USB role decides, not the session |
| E20 | Does the position go on in a tunnel? Is the wheel speed negative in reverse? | Record a tunnel, and a slow drive in reverse | `GPGGA` quality, `PASCD` slots and gear. **Private** | Decides how much our own filter has to do |
| E21 | Does iAP2 over HID work in the slow start? | Needs new code that answers the detect bytes in the HID report | Next message from the car | It answers: a way around the slow start. Silence: only waiting helps |
| E22 | Does a route in Waze or Google Maps survive a new screen density? How fast is the wide area at 75 %? | Start a route, let "Automatic" change the scale | `map sharpness` lines, and look whether the route is still there | Survives: the scale may change more freely |
| E23 | What helps the phone's music over Bluetooth: codec, cushion, or less traffic on the antenna? **Partly answered:** with the cushion of 200 ms and SBC one drive had two holes, 66 ms together, and sounded good (SEEN) | Same playlist, 10 minutes each, one change at a time. **a)** `music_buffer_ms` 0, 100, 200, 300. **b)** SBC, then AAC ([how](../deploy/README.md#aac-for-the-music-of-the-phone)). **c)** Wi-Fi on 5 GHz, on 2.4 GHz, off. **d)** `FastConnectable = false` in `/etc/bluetooth/main.conf`: true listens for phones about 14 % of the time, false about 1 % (computed from the scan times). **e)** a USB Bluetooth stick, with the one of the Pi off. At home first, then on a drive | `the phone streams`, `holes in the sound of the phone` (`heard`, `mended`, `longest_ms`, `cushion_ms`), `the player of the phone's music fell behind` (`slow_ms`), and what you hear. No song names | Holes only on 2.4 GHz: the antenna is shared, use 5 GHz. `mended` high and `heard` 0: the cushion is long enough. Holes with **d)** true only: change our default. `slow_ms`: the sound server on the Pi misses cycles, look at its load. Heard, but no line: look behind the Bluetooth part. With **e)** none: the Pi's own radio is the limit |
| E24 | Do our turns take the speed limit sign off the cluster? The driver missed it for a while after a destination had been sent. It came back by itself, and turns were off by then: no proof | The same road twice, both with a route: once with `guidance = true` under `[iap2]`, once with `false` (also a switch in the settings under Vehicle). A passenger watches the sign | Sign there or not, at which moment, and the lines about turns in the log | Gone only with turns: the driver has to choose, or we send less. Gone in both, or in none: something else, for example a road without a known limit |
| E25 | Why does SYNC sometimes refuse port 7000 after the role switch, and does it recover? Seen once: role switch only 116 s after the power, with a restart of our program in between, then refused for more than 25 s, until the power was cycled | Nobody can call it up. When there is no picture although the Pi is host: do **not** unplug. Wait 3 minutes, because the program rebuilds the USB link after 120 s | Time of the role switch, `iap2: ready`, invite or not, and whether each connection was refused or not answered | A picture after some time or after the rebuild: patience is enough. Never: only a new start helps, and the program could tell the driver so at once |
| E26 | Why does the iPhone refuse its lists? The lock alone is not it: it also refused for 18 minutes while reported as unlocked (SEEN). Does another car kit use them? **First hint that it does:** in the first start after the iPhone had forgotten the truck's own Bluetooth the lists came at the first try (SEEN once) | Four starts: phone locked or unlocked, and the truck's own Bluetooth connected to the phone or not. Then unlock the phone and wait a minute | `reason` in the log ([what they mean](../crates/carlink-phone/README.md)), and when the lists came | Only the lock counts: the screen can say "unlock the phone". Only the other kit counts: it should say that instead |
| E27 | Are videos on the phone bearable with the cushion? | Play a video with speech on the phone, `music_buffer_ms` 200 and 0 | Lips and sound, by eye | Bad with 200: tell the phone the true delay, so that it holds its picture back. PipeWire 1.4.2 reports only its own buffer; one way to try is a `pw-loopback` with a set delay |
| E28 | What makes the caller sound bad: lost packets, the narrow codec, or the antenna? | One call of 5 minutes each. **a)** as it is. **b)** Wi-Fi off. **c)** the iPhone removed from the truck's own Bluetooth | `audio link of the phone` (`codec`: 1 is telephone quality, 2 is wideband, 3 is LC3), `radio: ...` (damaged packets), `holes in the voice of the caller`, and what you hear | Many holes, fewer with Wi-Fi off: the antenna; use 5 GHz or a USB Bluetooth stick. `codec=1`: find out why wideband was not agreed on. Damaged packets, or fewer `received` in some seconds, without holes: still the radio. None of all this and `codec=2`: the sound is lost elsewhere |
| E29 | Why does the car's own display not follow when the music goes from the phone to Spotify here? Reported once by the driver (SEEN). Our program told the car nothing when the same song went on, and does now (CODE); that this was the reason is ASSUMED | Parked: Spotify on the phone over Bluetooth, wait until it plays here, then let the next song begin. The same with pause and play | What the display shows at both moments: title, artist, running time. `iap2: now playing fields requested` once, `iap2: now playing sent` at each step | Sent and shown: solved. Sent and not shown: the car wants more. It asks for the app (fields 7 and 16 of the player, SEEN in a recording), which was always empty and is named now (CODE); of what it asks for, the picture (field 26 of the song) is still missing. Not sent: the fault is ours. The time stands still between two updates: the car does not count by itself. **That is so** (SEEN with Spotify, December 2026: title and time shown, and the time stood at the one value that was sent). The position now goes out every second (CODE); still to see: that it runs, and that the title stays while only the time is sent |

**Order by value.** E11 and E24 first: they need one drive with a route, and one of them may touch something the driver misses. Then E2 and E3, whose data comes almost for free. Then E6 and E7, which concern failed starts. Then E9, E10 and E12, which take one visit together. E23 a) to c) needs no truck: it can be done at home.

**Unknown, and no good experiment yet**

- Why some sessions ended with a normal voltage and a working link.
- Meaning of `buttonInfo`, `displays.features` 8, the `ui...` and `mapAppearance...` keys, and the sound bits 23, 25, 26, 27 and 32.
- Why the range warning says false for a moment while the range is low.
- Where Waze keeps its two small databases, how long the file checks take on the Pi, and whether the names of Waze's map settings are right.
- Whether the repair of files holds up in real power cuts.

---

## 4. A possible early sign of the cut

The car sends `changeModes` when it takes the screen. On one day of drives this was the **last such event before the recording ends in six of the eight picture sessions that we did not end ourselves** (SEEN).

| Fact | Value |
|---|---|
| Time from "screen taken" to the last saved log line | 0.0, 0.1, 1.4, 4.0, 4.2 and 4.9 s |
| "Screen taken" on that day in all | 10 times |
| Not the end | four times. Three times the car gave the screen back after 7 to 9 s, once the driver came back with `requestUI` after about 25 s |
| Sessions that ended without it | two |

- The journal was written to the card every 5 s then, so the real cut may be up to about 5 s after the last line.
- **Reading, ASSUMED:** the car may show a page of its own when it is switched off. It also takes the screen for other things, perhaps the camera. So this is a hint and never proof.
- **Use:** a good moment for one more write to the card. Do not close, pause or lock anything for it. The code does not use this sign yet.

---

## 5. What the made-up car does differently

`carlinkd --simulate` proves the logic. A pass does **not** prove these points:

| | Made-up car | Truck (SEEN) |
|---|---|---|
| USB and role switch | skipped | the hardest part |
| How the session starts | the address is handed over directly | mDNS and invite |
| iAP2 `4301` | listed | not listed |
| iAP2 packets without an answer | 5 | 16 |
| Usual screen | 800 x 480 | 1334 x 882 or 1920 x 886 |
| Areas at 1920 x 886 | corner (0, 0), height 886 | corner (0, 2), height 882 |
| Position | every 1 s, one speed slot | about every 0.6 s, ten slots, the last ones empty |
| SETUP for sound | answered at once | up to 890 ms, and it holds other answers back |

Delays can be set in tests with `FakeCarOptions` (`audio_setup_delay`, `screen_setup_delay`, `require_pairing`, `area_requests`), but not on the command line.
**A good first contribution: a "SYNC 4" profile for the made-up car with the values of the right column.** With `--simulate-drive` you can already test empty slots; a ready made-up drive is
[samples/made-up-drive.txt](samples/made-up-drive.txt). The log does not show the decoded speed, so check that in a test of `nmea.rs`.

---

## 6. Measuring another Ford

### 6.1 Order

Measure in this order and stop at the first step that differs:

1. Voltage of the CarPlay data port, and when it goes off: ignition, doors, engine start, start-stop.
2. Probe without the switch: which configuration is chosen, do `C0 53` and `40 51` come, and when.
3. Probe with the switch: does the controller really become host, which interfaces appear, does the power hold for 2 s.
4. iAP2: the values of the SYN and the lists of messages.
5. Network: is there an invite? Does the car ask for pairing?
6. `/info` with and without `viewAreas`: sizes, areas, sound formats, input devices.
7. Position: interval, sentences, gear letters, number of filled slots.
8. The order and times of the voice button.
9. What happens to the power when the program ends before the role switch, and after it.

### 6.2 Its screen values

1. Leave `first_contact_dump = true`, and set no forced size.
2. One start with `view_areas = false`, one with `true`. Compare the lines `screen of the car width= height= areas= index= adjacent=`.
3. No areas in the second one: the car has one layout. Stop here, everything follows from its size.
4. Areas named: each must lie inside the stream and have even numbers. Look at the corner, it may not be (0, 2).
5. Square pixels? Width in pixels / width in mm must equal height / height.
6. Compare the line `header of the VideoConfig` with the [test vectors](SYNC4-REFERENCE.md#8-video).
7. Look at the glass: all four edges of our picture must be visible. There is no test page for this yet.
8. Touch the four corners and the middle in **each** layout.
9. Choose the side bar for the height: `install.sh --dock-width`, and the same number as `dock_px` under `[apps.waydroid]`. 148 fits a height of 882, about 72 fits 800 x 480.
10. Two areas other than 1920 and 1334: change the constant of [guide, section 4.7](SYNC4-GUIDE.md#47-one-picture-four-sizes).
11. Try the layout at the desk first: `carlinkd --simulate --simulate-size 1920x886`.

### 6.3 Report template

Copy this into an issue. Write the values by hand. **Do not attach logs, captures or photos of the screen.**

```text
VEHICLE
  Model and model year:
  SYNC generation (3 / 4 / 4A / other) and screen size in inches:
  AirPlay version of the car, if known:
COMPUTER
  Board, OS version, kernel version:
  Version (commit) of CruisePlay:
  Power: car port only / separate supply
USB
  Configuration chosen:
  C0 53 seen (yes/no), 40 51 seen (yes/no), ms after presenting:
  Controller really host (yes/no), power held for 2 s (yes/no):
  Car's USB ID (VID:PID only) and interface classes:
  Lowest voltage:
IAP2
  Window, packet size, repeat time:
  4300 or 4301 listed (yes/no):
CARPLAY
  Invite seen (yes/no), pairing asked for (yes/no):
  Sound formats that worked:
SCREEN
  Stream size without viewAreas, with viewAreas, areas:
  Start area in /info, first area in updateViewArea:
  Area sent again after the car took the screen (yes/no):
  nightMode in /info (true/false), and was it dark or light outside:
  Fingers reported by the touch screen:
VEHICLE DATA
  Kinds of sentences (names only, no content), interval, gear letters seen:
  Offsets and number of filled slots in PASCD, sign of the speed in reverse:
  Status fields offered (numbers), raw range next to the dashboard value and unit:
  Raw temperature next to the dashboard value and unit:
END OF A DRIVE
  Seconds from P, and from the stop button, to the power cut:
LAST GOOD SIGN from section 7.2 of the guide, and what happened then:

Before sending: no position, address, VIN, serial number, MAC or Bluetooth address,
IP address, host or network name, phone number, contact, account, key or certificate.
```
