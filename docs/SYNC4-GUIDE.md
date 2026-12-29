# How Ford SYNC 4 talks to a CarPlay device, and how a Raspberry Pi 5 can answer

This guide describes what a real Ford SYNC 4 head unit does on its CarPlay port, step by step. It also
lists the problems we met with a Raspberry Pi 5 on that port, and how each one was solved. It is written for
a capable hobbyist, a researcher or an AI agent who starts from nothing.

**In a hurry?** Read [section 1](#1-what-this-is-and-what-it-was-tested-with), then the
[table of problems](#51-quick-look). If the Pi reboots about one second after the car finds it, go straight to
[problem P1](#p1-the-role-knob-says-host-but-there-is-no-host). To build one yourself, follow
[section 6](#6-from-an-empty-sd-card-to-a-picture).

| Document | Use it for |
|---|---|
| This guide | Reading from start to end: how it works, what went wrong, how to do it |
| [SYNC4-REFERENCE.md](SYNC4-REFERENCE.md) | Looking up messages, fields, state machines, times, samples of good and bad starts |
| [SYNC4-RESEARCH.md](SYNC4-RESEARCH.md) | Why it is built like this, what nobody knows yet, experiments, report template for other vehicles |
| [AGENTS.md](../AGENTS.md) | Start page for AI agents: code map, commands, rules |

## Contents

1. [What this is and what it was tested with](#1-what-this-is-and-what-it-was-tested-with)
2. [The whole picture](#2-the-whole-picture)
3. [Each layer in depth](#3-each-layer-in-depth)
4. [Screen, touch, sound, maps, Park](#4-screen-touch-sound-maps-park)
5. [Problems and fixes](#5-problems-and-fixes)
6. [From an empty SD card to a picture](#6-from-an-empty-sd-card-to-a-picture)
7. [Debugging](#7-debugging)
8. [Another Ford](#8-another-ford)
9. [Safety and legal notes](#9-safety-and-legal-notes)

---

## 1. What this is and what it was tested with

CruisePlay is a program in Rust. A Raspberry Pi 5 plays the **phone's** side of wired CarPlay. The car shows
the picture of the Pi, plays its sound and sends it touches, the voice button, position and gear.

| Part | Tested with |
|---|---|
| Vehicle | **One** 2022 full-size Ford Bronco |
| Head unit | SYNC 4. It reports AirPlay version 450.14.3, iAP2 firmware 4.0.26093 and QNX 7.0.4 |
| Computer | Raspberry Pi 5, 8 GB, Raspberry Pi OS trixie (64 bit), kernel 6.18.65 |
| Cable | One USB-C cable from the car's CarPlay **data** port. It carries data and also powers the Pi |
| Time | Drives in December 2026 |

**Status.** CarPlay sessions run in the truck: picture, touch, music, prompts, the voice button and one bridged
phone call. The wide screen layout works too.

**Limits.** Everything here comes from one vehicle. Other models, SYNC versions, SYNC 4A, other Pi models
and other kernels are **unknown**.

### How sure each statement is

| Mark | Meaning |
|---|---|
| **SEEN** | Seen in the truck: in a recording, or confirmed by the owner in front of the screen |
| **CODE** | Works in our code and is in use, but was not shown separately in the truck |
| **ASSUMED** | Our reading or a guess |

The recordings are not in this repository, because they hold positions, serial numbers and names. So you cannot
check a SEEN statement here. Repeat the measurement instead ([section 7](#7-debugging)).

### Which document to believe

1. This guide, for what the truck does.
2. The code and its comments, for what the program does.
3. [ARCHITECTURE.md](ARCHITECTURE.md), for the design.
4. The research notes in [docs/spec/](spec/). They were written **before** the truck tests, partly from other
   people's work with other cars. They have the byte-level detail that this guide leaves out. Where they
   disagree with this guide, this guide is newer. [Section 3.10](#310-where-the-plan-was-wrong) lists the
   differences.
5. [AUDIT-FINDINGS.md](AUDIT-FINDINGS.md) is a snapshot from before the first drive. Most of it is fixed:
   [what became of it](SYNC4-RESEARCH.md#2-the-audit-list-today).

### Words used here

| Word | Meaning |
|---|---|
| USB host / device | The host asks, the device answers. A PC is a host, a phone or stick is a device |
| Gadget | Linux playing a USB *device* |
| Role switch | Both ends stay connected and swap host and device |
| UDC | The USB device controller in the kernel. On the Pi 5 it is a `dwc2` |
| ep0, control request | The channel for USB set-up questions. We write a request as type and number, for example `40 51` |
| iAP2 | The accessory protocol between the car and a phone: identity, position, calls, now playing |
| CDC-NCM | A standard way to carry a network over USB |
| TAP | A network card made by software |
| mDNS | Finding services on a local network without a server |
| RTSP | A text protocol like HTTP, used here to control the session |
| Binary property list | A compact file format for keys and values. The bodies of the messages use it |
| HID | The USB standard for keys and touch. CarPlay uses its report format over the network as well |
| IDR | A video picture that needs no earlier picture |
| NMEA | Text lines with position, speed and time, as GPS receivers send them |
| configfs, FunctionFS | Two parts of the Linux kernel. With the first a program puts a gadget together, with the second it answers the USB requests itself |
| PTP, usbmux | Two things that an iPhone offers over USB: fetching pictures, and a channel for programs on a PC. We only show them |
| SYN, ACK, EAK | Packets of the iAP2 link: open the link, "received", "received, but some before it are missing" |
| TEARDOWN | The RTSP request that ends one stream or the whole session |
| SRV, TXT, AAAA | Entries of mDNS: port and host of a service, its properties, its IPv6 address |
| NAL unit, `avcC` | A NAL unit is one piece of an H.264 stream. An `avcC` block carries the settings that the decoder needs first |
| Profile A, profile B | Our names for a session without pairing (`profile=Plain` in the log) and a paired, encrypted one |
| Start strategy | `start_strategy` under `[iap2]`: whether we refuse the car's iAP2 message `4301` and let the network start CarPlay. SYNC 4 does not list that message |
| gpsd | A common Linux service that passes a position on to programs. We only speak its protocol |
| labwc | The compositor: the program that puts the windows on our screen together |
| WirePlumber | The part of the sound server PipeWire that connects devices, also Bluetooth |

---

## 2. The whole picture

The surprising part: the Pi is first a USB **device** (it looks like a phone), and one second later the
USB **host** of the car. The car keeps supplying the 5 V all the time.

```mermaid
sequenceDiagram
    participant S as SYNC 4
    participant P as Raspberry Pi 5
    Note over S,P: Phase A - the Pi is a USB device
    S->>P: 5 V on the port, the Pi boots
    P->>S: Presents a phone with four configurations
    S->>P: Selects configuration 2
    S->>P: C0 53, can you do CarPlay
    P-->>S: 01 00 00 00
    S->>P: 40 51 value 1, please become host
    P-->>S: ACK, then the gadget goes away
    Note over S,P: Phase B - the Pi is the USB host
    P->>P: Role knob to host, then force host mode
    P->>S: Finds the car, claims iAP2 and NCM
    par iAP2 on the bulk pair
        S->>P: Detect bytes, then SYN
        P-->>S: Same bytes, then SYN+ACK
        S->>P: Identification
        P->>S: Certificate request and challenge
        S-->>P: Certificate and signature
        S->>P: Position, gear, vehicle status
    and CarPlay on the network
        P->>S: mDNS, here is a CarPlay device
        S->>P: GET /ctrl-int/1/connect, the invite
        P->>S: TCP to port 7000, SETUP
        P->>S: GET /info
        S-->>P: Screen sizes, sound formats, touch
        P->>S: RECORD, modes, SETUP of the screen
        P->>S: Video header and first IDR
    end
```

**Times (SEEN).** From "gadget presented" to "streaming" took 2.0 to 2.8 s in 13 of 15 starts that could be
timed. In the other two the car asked for the role switch only after about 31 and 40 s. How long the slow case can
last is in [section 3.2](#32-the-pi-as-a-phone-usb-device).

| Step, counted from "gadget presented" | Typical |
|---|---|
| Role switch request | 0.1 to 0.66 s, sometimes up to 1.7 s |
| Pi is host | 0.53 to 0.80 s |
| Car found on USB | 1.2 to 1.5 s |
| iAP2 link opens | 1.5 to 2.2 s |
| CarPlay streaming | 2.0 to 2.8 s |

Before that the Pi has to boot. The daemon presents the gadget about 6 s after the kernel starts (5.6 to 7.1 s, SEEN).
The firmware needs roughly 7 s before the kernel (ASSUMED, not timed in the truck).

### Where it is in the code

| Layer | Code |
|---|---|
| USB, role switch, network over USB | [crates/carlink-usb](../crates/carlink-usb/README.md) |
| iAP2 | [crates/carlink-iap2](../crates/carlink-iap2/README.md) |
| Discovery, session, screen, sound, touch | [crates/carlink-airplay](../crates/carlink-airplay/README.md) |
| Capture, video encoder, local sound | [crates/carlink-media](../crates/carlink-media/README.md) |
| Position, gear, speed, clock | [crates/carlink-vehicle](../crates/carlink-vehicle/README.md) |
| Android apps such as Waze | [crates/carlink-apps](../crates/carlink-apps/README.md) |
| Calls | [crates/carlink-phone](../crates/carlink-phone/README.md) |
| The daemon that joins all of it | [crates/carlinkd/src](../crates/carlinkd/src/daemon.rs) |
| Installer, services, USB overlay | [deploy](../deploy/README.md) |

---

## 3. Each layer in depth

### 3.1 Power

- **SEEN** The Pi boots when the port comes alive and loses power **without a message**. There is no goodbye. How the end of a drive can still be
  guessed is in [section 4.9](#49-park-and-the-end-of-a-drive).
- **SEEN** The supply at the Pi was mostly 4.9 to 5.2 V, on average about 5.1 V.
- **SEEN** During a successful role switch the voltage does not drop: the lowest values in eleven switches were
  4.96 to 5.07 V. No battery or capacitor was needed for the switch.
- **SEEN** After iAP2 is up the car *offers* 3000 mA in some sessions and 2400 mA in others. That is an offer, not
  proof that the port delivers it. Under load the kernel sometimes logs `Undervoltage detected!` for 2 to 4 s.
- **SEEN** When the truck starts, the port goes off and on several times. The Pi often boots two to four times
  in a row, and some of these boots last only a few seconds. Every start must work without the one before.
- **SEEN** Cranking the engine cut the power of the Pi twice, about 4 s after the Pi had started.
- **CODE** The Pi never feeds 5 V into the port.

### 3.2 The Pi as a phone (USB device)

**The port.** The stock `dwc2` overlay of Raspberry Pi OS has no role switch. The project has its own:
[deploy/overlays/carlink-dwc2.dts](../deploy/overlays/carlink-dwc2.dts) with `dr_mode = "otg"`, `usb-role-switch`
and the default role `peripheral`. Do not load both. On the Pi 5 this gives (SEEN):

- the controller `1000480000.usb` in `/sys/class/udc`
- the role knob `/sys/class/usb_role/1000480000.usb-role-switch/role`

**The gadget.** It is built with configfs, FunctionFS and the kernel's `f_uac1`
([gadget.rs](../crates/carlink-usb/src/gadget.rs), [descriptors.rs](../crates/carlink-usb/src/descriptors.rs)).
It shows the USB identity of an iPhone at high speed, 500 mA, with a random serial number that is made once and
kept. The truck accepted these four configurations (SEEN):

| Configuration | Content |
|---|---|
| 1 | PTP (pictures) |
| **2** | **USB audio and HID. The truck chose this one every time** |
| 3 | PTP and usbmux |
| 4 | PTP, usbmux and Ethernet |

**What the truck asks (SEEN).** The code is in [ep0.rs](../crates/carlink-usb/src/ep0.rs) and
[ffs.rs](../crates/carlink-usb/src/ffs.rs).

| Order | Request | Details | Our answer |
|---|---|---|---|
| 1 | Select configuration 2 | Mostly 0.27 to 0.37 s after presenting, sometimes up to 1.3 s | accept |
| 2 | `C0 53` | value 0, index 0, length 4. Usually 3 to 12 ms later | `01 00 00 00` |
| 3 | `40 51` | **value 1**, index 0, length 0. Usually 60 to 150 ms later | ACK, then switch |

**The slow start (SEEN).** Sometimes step 3 does not come. The truck then reads the HID report descriptor and sends
the iAP2 detect bytes through HID once a second, exactly ten times within about 9 s, and then it is silent
([exact bytes](SYNC4-REFERENCE.md#12-the-hid-message-of-a-slow-start)). Each new presenting gets ten questions again.
This means "CarPlay is not starting on this attempt yet".

| How long it takes (SEEN) | |
|---|---|
| SYNC is ready when the phone is presented | 0.1 to 0.4 s |
| SYNC becomes ready while the phone is there | by itself, about 5 s after a presenting, or later, up to about 55 s |
| The longest wait so far that ended with a request | seven presentings, none of them answered at once. The request came 5 s after the seventh, 93.7 s after the power. One more start took 116 s, but there our program was restarted in between ([P6](#p6-no-invite-from-the-car)) |

In the first recordings the truck chose a configuration 34 times. The request came within about 1.7 s in 22 of them and after 3, 11, 31 and
40 s in four. In the other eight it did not come before the power went or we presented again. What the program does about it:
[P2](#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch). All other requests and our answers:
[reference, section 1](SYNC4-REFERENCE.md#1-usb).

### 3.3 The role switch

This is where most time was lost. The order that works (SEEN):

1. The car sends `40 51` with value 1.
2. The Pi writes a small marker file to the card, then sends the ACK. The marker takes 9 to 82 ms, which the
   truck always accepted. It lets the next boot know that the last one ended at this point.
3. The Pi takes the gadget down.
4. The Pi writes `host` to the role knob.
5. **The Pi forces host mode in the controller itself** and checks that it happened.
   This is the step that the kernel leaves out. See
   [P1](#p1-the-role-knob-says-host-but-there-is-no-host).
6. The car appears as a USB device.

| Step | Time (SEEN) |
|---|---|
| Force bit written until the controller reports host | 100 ms |
| ACK until host, gadget teardown included | 112 to 145 ms |
| Host until the kernel sees the car | 0.41 to 0.47 s |
| `40 51` until iAP2 and network pipes are open | 1.1 to 1.4 s |

Code: [role.rs](../crates/carlink-usb/src/role.rs), [dwc2.rs](../crates/carlink-usb/src/dwc2.rs),
[driver.rs](../crates/carlink-usb/src/driver.rs), [boot.rs](../crates/carlink-usb/src/boot.rs).

### 3.4 The car as a USB device

SEEN: USB ID `042f:0601`, product name "OTGHUB-Dnstream", high speed, one configuration.

| Interface | Class | Endpoints | Use |
|---|---|---|---|
| 0 | `FF/F0/00` | bulk OUT `0x01`, IN `0x81`, 512 bytes | iAP2 |
| 1 | `02/0D/00` | interrupt IN `0x82` | network control |
| 2, setting 0 | `0A/00/01` | none | network idle |
| 2, setting 1 | `0A/00/01` | bulk OUT `0x03`, IN `0x83`, 512 bytes | network data |

**Look for the interface classes, not for the USB ID.** Another car in the research notes has another ID and other
endpoint numbers, but the same classes. Code: [car.rs](../crates/carlink-usb/src/car.rs),
[host.rs](../crates/carlink-usb/src/host.rs).

### 3.5 The network over USB

The program talks to the network function itself and copies the frames to a TAP device called `carlink0`
([ncm.rs](../crates/carlink-usb/src/ncm.rs), [tap.rs](../crates/carlink-usb/src/tap.rs)). The kernel driver `cdc_ncm` is
blocked for that reason. It was never tried in the truck.

We read the car's block sizes, set our own input size, wait 220 ms, choose interface 2 setting 1 and set the packet filter. The truck accepted all of it (SEEN). The
values are in the [reference](SYNC4-REFERENCE.md#14-requests-from-the-pi-while-it-is-the-host).

- **SEEN** Only IPv6 link-local addresses are used. There is no router and no DHCP.
- **SEEN** The first block we send fails in most starts. See [P5](#p5-the-first-network-block-fails).

### 3.6 iAP2: the link

iAP2 runs on interface 0. **The car speaks first** (SEEN):

1. The car sends `FF 55 02 00 EE 10`. We send the same six bytes back.
2. About 1 ms later the car sends SYN with its parameters.
3. We answer SYN+ACK. We repeat the car's values and put in only our own window and packet size.
4. About 11 ms later the car sends the final ACK. The link is open. One round was always enough.

- The car allows 16 packets without an answer, 4096 bytes in each, and repeats after 2 s. Take such values from its SYN, not from this page. Packet layout, all
  parameters and the state machine: [reference, section 2](SYNC4-REFERENCE.md#2-iap2-link).
- The final ACK has the **same** sequence number as the SYN. The first data packet has that number plus one (SEEN).
- The car offers three sessions: control, file transfer and external accessory. Only control was used.
- Repeating lost packets and restarting the link are in the code but were never needed (CODE).

Code: [link.rs](../crates/carlink-iap2/src/link.rs), [packet.rs](../crates/carlink-iap2/src/packet.rs).

### 3.7 iAP2: identification, proof and subscriptions

| Order | Message | Direction | What it does (SEEN) |
|---|---|---|---|
| 1 | `1D00` | Pi to car | Asks who the car is, right after the link opens |
| 2 | `1D01` | car to Pi | 2366 bytes about the car. Arrives in about 1 ms |
| 3 | `1D02` | Pi to car | Accepted. It never had to be refused |
| 4 | `AA00` / `AA01` | both | We ask for the car's certificate, it sends it |
| 5 | `AA02` / `AA03` | both | We send 20 random bytes, the car signs them. **This takes 270 to 305 ms** |
| 6 | `AA05` | Pi to car | Done |

**Who proves what.** In iAP2 the *car* proves to the *phone* that it is a genuine accessory. The phone's side therefore
needs no special chip. SYNC never asked the phone to prove itself here (SEEN). Our code does **not** check the car's
certificate or signature. It only writes down that they came (CODE). That is a gap we state openly.

**What the car says about itself (SEEN).** Name and model, languages, USB, Bluetooth and Wi-Fi parts, a vehicle status part
(range, outside temperature, range warning), a location part (`GPGGA`, `GPRMC`, `PASCD`), and two displays for turns,
"Cluster display" and "IOD display". It also lists about 40 names for other phone apps, which CarPlay does not need.

**What the car sends and accepts.** Its identification lists every message number in both directions. Send only what it accepts: our code holds back the rest. The lists and
all fields are in the [reference, section 3](SYNC4-REFERENCE.md#3-iap2-messages). `4300` and `4301`, iAP2's own messages for starting CarPlay, are **not** in the list. SYNC 4
starts CarPlay over the network instead ([section 3.9](#39-finding-each-other-and-the-carplay-session)).

**After the proof (SEEN).** We send our identifier, language, name and USB identifier, and ask for position and vehicle status.
Within 10 ms the car asks for power, now playing, call state, call details, lists and turns, always in that order. We
answer all but the turns. Leaving those unanswered did no harm. So nothing about turns goes out before there is a route
and CarPlay has a picture. Then we send them to the car's own displays, on by default. The car accepted our first turns and
the session ran on (SEEN). Whether a display draws them, nobody has seen yet:
[reference, section 3.5](SYNC4-REFERENCE.md#35-turns-on-the-cars-own-displays).

Code: [session.rs](../crates/carlink-iap2/src/session.rs), [identification.rs](../crates/carlink-iap2/src/identification.rs).

### 3.8 Reading the car: position, speed, gear, range

**Position (SEEN).** The first report comes 0.3 to 1.6 s after we ask. After that there is one about every 0.6 s. Each is a group of
three messages with one sentence each: `GPGGA`, `GPRMC` and Ford's own `PASCD`.

**`PASCD` (SEEN).** This is the most useful one. The shape, with words in place of values:

```text
$PASCD,<second of the day, UTC>,<sensor type>,<gear>,<not decoded>,<slots>,<offset>,<speed>,<offset>,<speed>,...*<checksum>
```

| Field | Meaning |
|---|---|
| 1 | Seconds since midnight, UTC |
| 2 | Sensor type |
| 3 | Gear letter. P and D were seen. The code also knows R, N and U |
| 5 | Number of slots, always 10 here |
| 6, 7 and so on | Pairs of time offset (s) and speed (**metres per second**) |

The car always sends ten slots but fills only about the first six. The rest say speed 0. See
[P11](#p11-speed-is-zero-while-driving). What was measured on the sentences:
[reference, section 10](SYNC4-REFERENCE.md#10-vehicle-data).

**How to ask (SEEN).** Read the car's identification first. It declares which vehicle status fields and which sentences it has. Ask only for those.

**Vehicle status (SEEN).** `A101` brings range, outside temperature and sometimes a range warning, mostly 2.0 to 2.6 s after we ask. After that the car sends one only
**when a value changes**, and only that value. Silence is no fault: keep the last value.

| Value | Unit | How sure |
|---|---|---|
| Range | Kilometres | Strong, but indirect. The raw number was as low as 47 with the warning, and over 510 without it. A full tank fits that in kilometres. In miles it is far more than this vehicle can drive. Nobody compared it with the dashboard yet |
| Outside temperature | Whole degrees Celsius | ASSUMED. Small raw values were seen, also below zero |

If another vehicle differs, change `iap2_range_unit`, `iap2_temperature_divisor` and `iap2_temperature_unit` under `[vehicle]`.

**What does not come this way**

- Not offered by this truck: fuel level, tyre pressure, engine data, doors, lights, climate, inside temperature, seats, ignition (SEEN: not in its lists).
- An OBD-II adapter can read fuel level, engine speed, temperatures, odometer and more, if the vehicle answers. It is a separate part, off by default and never tried in the truck (CODE). The list
  is in [obd_pids.toml](../crates/carlink-vehicle/src/data/obd_pids.toml).
- The Pi talks only to the CarPlay function of the head unit. Nothing we send changes a vehicle setting. Speed and gear are copies, about a second old, and can stop. They are fine for maps and for saving
  files, not for anything that controls the vehicle.

**What it is used for**

- **Saving files in time (CODE).** Gear P first, otherwise the speed: [section 4.9](#49-park-and-the-end-of-a-drive).
- **The clock (SEEN).** The Pi's clock is set from the position report: [P12](#p12-the-clock-is-wrong-after-every-start).
- **Position for Waze and Google Maps**: [section 4.8](#48-maps).

**A lesson about new data.** The first version of the speed was wrong for a long time, because the plan, the simulator and the tests all used a sentence with one slot, and zero is a legal
speed. Print the raw sentence of a new car once and read it by eye before you trust a decoded value.

Code: [nmea.rs](../crates/carlink-vehicle/src/nmea.rs), [iap2.rs](../crates/carlink-vehicle/src/iap2.rs),
[clock.rs](../crates/carlink-vehicle/src/clock.rs), [location_feed.rs](../crates/carlink-apps/src/location_feed.rs).

### 3.9 Finding each other, and the CarPlay session

**Discovery (SEEN).** The car announces `_airplay._tcp` on port 7000 and looks for `_carplay-ctrl._tcp`. We announce the second one. The name we
give can be free.

**The invite (SEEN).** This is the real start signal on SYNC 4. The direction is easy to get wrong:

1. Mostly 17 to 65 ms after we announce ourselves, the **car** connects to *our* announced port and sends
   `GET /ctrl-int/1/connect`.
2. We answer `200 OK` without a body.
3. Then **we** connect to the *car's* port 7000 and start the session.

If no invite comes for 3 s we connect anyway. On this truck that never led to a picture
([P6](#p6-no-invite-from-the-car)). The records, the invite and the timers are in the
[reference, section 4](SYNC4-REFERENCE.md#4-finding-each-other-on-the-network). Code: [discovery.rs](../crates/carlink-airplay/src/discovery.rs).

**The session (SEEN).** RTSP on one TCP connection. The bodies are binary property lists. Every key is in the
[reference, section 5](SYNC4-REFERENCE.md#5-carplay-session-requests).

| # | We send | The car answers | Time |
|---|---|---|---|
| 1 | `SETUP /setup`: who we are, our timing port, our features | Its event, keep-alive and timing ports, the agreed features | 28 to 55 ms |
| 2 | `GET /info` | Screen, touch, sound formats, who owns what. About 2 KB | 22 to 25 ms |
| 3 | TCP connection to the event port | | 1 ms |
| 4 | `RECORD /` | 200 | 6 to 8 ms |
| 5 | `POST /command` `modesChanged`, twice | 200 | 2 to 3 ms each |
| 6 | `SETUP /` for stream 110, the screen | A data port | 13 to 14 ms |
| 7 | TCP connection to that port, video starts | | |
| 8 | `SETUP /` for stream 100, the music | A data port | 10 to 890 ms |

- **Step 5 is a small trick.** We first say "the car has the screen", then "the phone has it". The car then switches to CarPlay
  by itself. SYNC 4 accepts it in about 5 ms (SEEN). The exact condition: [reference, 6.2](SYNC4-REFERENCE.md#62-commands-from-the-pi).
- **Pairing.** SYNC 4 accepted a session **without pairing** at the first try, every time. No PIN was asked for (SEEN). Control and sound are then not
  encrypted, and the encryption step of the video stream keeps nothing secret. All of it stays on the USB cable. A paired, encrypted
  session is in the code for cars that ask for it, and was never needed here (CODE).
- **iAP2 and CarPlay run side by side.** In several starts the picture was up before the iAP2 proof was finished (SEEN).

**While it runs (SEEN)**

| What | How often | Note |
|---|---|---|
| `POST /feedback` | every second | Usually answered in 1 to 2 ms, with [the clock of the car's sound](SYNC4-REFERENCE.md#55-post-feedback-seen). The car answers requests **one after another**, see [P7](#p7-the-session-looks-dead-while-sound-is-set-up) |
| Keep-alive over UDP | every second | Four zero bytes, never answered |
| Clock questions from the car | five at the start, then every 2 to 3 s | Have the answer ready before the first SETUP |
| Commands on the event connection | when something happens | Answer 200 at once, then do the work |

| Command from the car | Meaning |
|---|---|
| `updateViewArea` | Show this part of the screen now |
| `changeModes` | The car takes the screen or the sound, or gives it back |
| `requestSiri` | The voice button |
| `hidSendReport` | A touch or a button |
| `requestUI` | The driver goes back to CarPlay. The address in it was empty |

After every `changeModes` that we accept we send our own `modesChanged` (CODE). The fields and the numbers for owners are in the
[reference, section 6](SYNC4-REFERENCE.md#6-commands-and-who-owns-what).

**Day or night.** `/info` has the value `nightMode`. It was `true` in all three saved answers, on one afternoon (SEEN). What the car bases it on is unknown, and we have no
recording with `false`. A change would come as `setNightMode`, which was never seen, but only short recordings could show it. With `theme = "auto"` under `[shell]` the program follows the car, and Android
is told after 5 s without another change (CODE). The usual setting is `dark`, so a dark picture proves nothing about the car.

**The end (SEEN).** A drive ends with a power cut, not with a goodbye. Code: [session.rs](../crates/carlink-airplay/src/session.rs),
[channel.rs](../crates/carlink-airplay/src/channel.rs), [modes.rs](../crates/carlink-airplay/src/modes.rs).

### 3.10 Where the plan was wrong

The research notes were our best guess. This is what the truck changed (all SEEN):

| Plan | Truck |
|---|---|
| Writing `host` to the role knob is enough | It is not. Host mode must be forced |
| The car cuts the 5 V for a moment at the switch, so extra hardware is needed | No dip. The car switches the port off when no host appears |
| The role switch request comes quickly | Usually. It also came by itself after 3, 11, 31 and 40 s, and on one day only after 57, about 390, 608 and 880 s |
| The car also sends `40 40` and other requests first | None of them was found |
| iAP2 messages `4300` and `4301` may start CarPlay | Neither is listed. The network invite starts it |
| Pairing with a PIN is probably required | Never asked for |
| CarPlay starts after the iAP2 proof | Both run at the same time |
| Position once a second, one speed | About every 0.6 s, ten speed slots |
| Offer wide view areas only when the car shows them | The other way round: the car shows them only after the offer |
| 352 samples in each microphone packet | 240 |
| Three seconds without `/feedback` mean the session is dead | Too strict |
| The start area in `/info` is what the car shows | The car may correct it, after 0.6 s and after about 3.5 s in the two cases seen |
| The position may come with quality 6 (dead reckoning) | Always 1 |

---

## 4. Screen, touch, sound, maps, Park

### 4.1 Screen sizes

You do not need to search for the right resolution. **The car names it in `/info`.**

| | Without the wide layout | With the wide layout |
|---|---|---|
| We offer the feature `viewAreas` in the first SETUP | no | yes |
| Stream size | 1334 x 882 | **1920 x 886** |
| Physical size | 179 x 118 mm | 258 x 119 mm |
| Pictures per second | 30 at most | 30 at most |
| Area 0 | none named | 1334 x 882 at (0, 2) |
| Area 1 | none named | 1920 x 882 at (0, 2) |

All SEEN. The pixels are square (7.45 and 7.47 pixels for each mm). The car names no safe area, so the whole height can be used.

**How the wide layout works**

1. Send the feature text `viewAreas` in the first SETUP. The car repeats it in its answer.
2. Read the stream size and both areas from `/info`.
3. Encode **1920 x 886 for the whole session**. In the small layout only the left 1334 pixels are shown.
4. Put the visible area into the video header ([4.2](#42-video)). Without it we saw an empty page.
5. The car sends `updateViewArea` with the number of the area. Send a new header and an IDR every time.
6. To change the size yourself, send `requestViewArea`. The car answered with `updateViewArea` after 4 to 38 ms, in both directions.
   Change nothing on the screen until it does.

**Three things that surprise (SEEN)**

- **The start area may be corrected.** `/info` names a start area. In two sessions it said 0, and the car then showed area 1, once 0.67 s and once about 3.5 s later. Draw what `/info` says, but start nothing slow, such
  as Android, with a size that it cannot leave again.
- **`updateViewArea` comes again after every time the car took the screen**, also when the size is the same. Answer each one with a new header and an IDR, or the page may stay empty.
- **Neighbours.** The car names for each area which one may follow, and whether the phone may leave it. Here 0 and 1 are neighbours of each other, and leaving is allowed for both. Offer a size button only when
  both say yes.

| Event | Time (SEEN) |
|---|---|
| Streaming until the first `updateViewArea` | 0.18 to 0.83 s, but about 3.5 s in one of ten sessions. Do not wait for it |
| `updateViewArea` until our capture runs in the new size | 45 to 64 ms |
| `updateViewArea` until Android has the new size (Android already running) | 1.5 to 2.3 s |
| The car gives the screen back until `updateViewArea` comes again | 0.34 to 0.51 s |
| `requestUI` until `updateViewArea` | 0.22 s, seen once |

The car kept the screen for about 7 to 11 s in the cases that could be timed. It gives no reason for it: the text for that was always empty. That it was the reversing camera is ASSUMED.

If you do not offer the feature, the car still sends `updateViewArea` with number 1. It means nothing then. Ignore it (SEEN).

The setting is `view_areas` under `[carplay]`, on by default. After several failed sessions in a row the program tries without it ([P13](#p13-the-picture-fills-only-part-of-the-screen), CODE). Leave `force_width` and `force_height` unset: they
switch the areas off, because the rectangles no longer fit the stream (CODE). They were never needed here.

How our own picture gets into these sizes is in [section 4.7](#47-one-picture-four-sizes).

### 4.2 Video

| Property | Value | Mark |
|---|---|---|
| Codec | H.264 Constrained Baseline, level 4.0 | SEEN |
| Form | 4:2:0, one slice for each picture, no B-frames | CODE |
| Colours | BT.709, limited range | CODE, not measured |
| Order | Video header, then an IDR, then the rest | CODE |
| IDR pictures | Only when needed, no fixed interval | SEEN, the picture holds |
| Other profiles, more slices, HEVC | Never tried | unknown |

Every packet has a header of 128 bytes, then the content. The video header also carries the encoded size and, in the wide layout, the **visible area**. All bytes, with test vectors
from the truck: [reference, section 8](SYNC4-REFERENCE.md#8-video).

Code: [screen.rs](../crates/carlink-airplay/src/screen.rs), [video.rs](../crates/carlink-media/src/video.rs).

**Speed on the Pi 5 (SEEN).** The Pi 5 has no H.264 encoder in hardware. OpenH264 does it in software.

| 1920 x 886 | Pictures per second | Colour conversion | Encoding (median, 95 %, worst) |
|---|---|---|---|
| Good stretches | 25 to 28 | 9.8 ms | 14, 18, 28 ms |
| Busy Pi | 12 to 18 | 9.3 ms | 30, 38, 47 ms |

The times are typical values from 10 s windows of one day. A still screen sends one picture a second or fewer, sometimes only one a minute. A low number alone
is therefore no fault. With Waze and a route, at the full 2400 MHz, the Pi ran at 66 to 68 degrees C.

### 4.3 Touch and buttons

The car describes its input devices in `/info` with HID descriptors. SYNC 4 names three (SEEN): a touch screen for **one finger**, a device with the media keys, and one with a single
telephone key, which does nothing in our program. The bytes are in the [reference, section 9](SYNC4-REFERENCE.md#9-input).

- **One finger only, no pinch.** A map needs zoom buttons.
- Position in pixels is `value * stream width / 32768`, then take away the corner of the area. In the wide layout the car counts over the whole 1920 x 886 stream, also while the small area is shown. This was
  used on the road, but the exact fit at the edges was not measured (CODE).

Worked example, a made-up touch in the small area of the wide layout: X = 11384, Y = 16384.

```text
right:  x = 11384 * 1920 / 32768 - 0 = 667    y = 16384 * 886 / 32768 - 2 = 441    the middle of the small area
wrong:  x = 11384 * 1334 / 32768     = 463    204 pixels too far left
```

**How to read an error:** a wrong scale is right at the left edge and grows to the right. A constant offset means a forgotten corner.

- When the area changes, the car takes the screen or the session ends, lift all fingers and buttons yourself. Ignore a touch that began while the car had the screen until the finger lifts (CODE).
- Where the media keys of the steering wheel arrive is open. Our recordings could hardly show it.

Code: [hid.rs](../crates/carlink-airplay/src/hid.rs), [uinput.rs](../crates/carlink-media/src/uinput.rs).

### 4.4 Sound

Uncompressed PCM is enough for everything (SEEN).

| Use | Stream | Format that works | Time to set up |
|---|---|---|---|
| Music | 100 | 48 kHz stereo | first time mostly 160 to 580 ms, after other sound **750 to 890 ms** |
| Assistant, with microphone | 100 | 24 kHz mono | 280 to 320 ms |
| Phone call, with microphone | 100 | 16 kHz mono (32 kHz when the phone uses LC3: CODE, not tried) | 100 ms |
| Ringtone | 100 | 48 kHz stereo | 160 to 240 ms |
| Navigation prompt | 101 | 48 kHz stereo | 11 to 16 ms, but also 102 and 156 ms |

- Only one stream 100 exists at a time. To change its use: TEARDOWN, `modesChanged`, SETUP. That costs almost a second of music, so do not
  change without need.
- Stream 101 runs beside it. Use it for prompts.
- To the car: RTP over UDP, big-endian samples, 352 per packet (SEEN).
- From the microphone: 240 samples per packet. Accept any length (SEEN).

Everything the car offers, the packets and the rules for stream 100: reference, [section 7](SYNC4-REFERENCE.md#7-sound) and
[11.5](SYNC4-REFERENCE.md#115-sound).

Code: [audio.rs](../crates/carlink-airplay/src/audio.rs), [audio_task.rs](../crates/carlink-airplay/src/audio_task.rs).

### 4.5 The voice button

A **long** press on the steering wheel reaches the phone as `requestSiri` (SEEN):

| Action | Meaning | When |
|---|---|---|
| 1 | Get ready | First |
| 2 | Button down | 499 to 505 ms after 1, in all six complete presses |
| 3 | Button up | On release |

The button came up 0.84 to 1.05 s after action 2. During a running turn a tap came as 2 and 3 only, 111 to 161 ms apart. Do not insist on action 1. The first microphone packet comes 0.42 to 0.46 s after action 2.
A short press starts Ford's own assistant (ASSUMED, not recorded).

A turn that works: pause the players, end the music stream, report "phone is listening", open the speech stream with microphone, report "speaking" while the answer
plays, end it, open the music again. The states and limits: [reference, 11.6](SYNC4-REFERENCE.md#116-voice-button). Code: [voice.rs](../crates/carlink-airplay/src/voice.rs).

### 4.6 Phone calls

The iPhone is paired with the **Pi** over Bluetooth, and the Pi passes both directions to the car. One complete call bridge ran in the truck: 8.06 s received and 8.06 s
played (SEEN). The truck has a hands-free kit of its own. When the iPhone is paired with both, both may want the call. Remove the
iPhone from SYNC's Bluetooth list. Details: [P17](#p17-calls-vanish-or-jump-to-the-cars-own-kit).

### 4.7 One picture, four sizes

Most pictures that are stretched, cut or in the wrong place come from mixing up these sizes:

| Size | Small layout | Wide layout | Who sets it |
|---|---|---|---|
| Stream (encoder) | 1920 x 886 | 1920 x 886 | the car, fixed for the session |
| Our screen (compositor, launcher) | 1334 x 882 | 1920 x 882 | the visible area |
| Place for an app beside the side bar of 148 | 1186 x 882 | 1772 x 882 | our design |
| What Android really draws with the quality "Balanced" | 948 x 706, 216 dpi | 1240 x 618, 189 dpi | 80 % and 70 %, Android enlarges it |

The app sizes and scales are SEEN, the rest is CODE. Without view areas the stream is 1334 x 882, the same as our screen.

**Our screen in the stream (CODE).** Each captured picture is copied to the corner (0, 2) of a black picture of 1920 x 886. The encoder never restarts. When the area changes, everything outside is painted black. 4:2:0 video
needs even sizes and corners, so round down. Code: [video.rs](../crates/carlink-media/src/video.rs), [convert.rs](../crates/carlink-media/src/convert.rs).

**Android's window (CODE).** Android gets its window size only when its session starts, so it always gets the *largest* one, 1920 x 882. The app then gets a smaller size inside it with `wm size` and `wm density`. Android puts that smaller
picture into the middle of its window, so the window has to move until the picture sits beside the side bar:

```text
x of the window = side bar - (window width - app width) / 2
wide:   148 - (1920 - 1772) / 2 = 74
small:  148 - (1920 - 1186) / 2 = -219
```

These two places are fixed key actions in [rc.xml](../deploy/labwc/rc.xml) and **fit only the pair 1920 and 1334**. For another car change the constant 293 (half of the difference) in
[windows.rs](../crates/carlink-apps/src/windows.rs) and `SMALL_LEFT` in [common.sh](../deploy/lib/common.sh).

**Rules that cost us time (CODE)**

- Resolution and density shrink together. Then text and buttons keep their size, and only the sharpness changes. The base is 270 dpi for a height of 882. Code:
  [android_size.rs](../crates/carlink-apps/src/android_size.rs).
- When the *area* changes while an app is open, keep the density and change only the width. Apps build their screen anew for another density, and a map may lose its route.
- While Android starts, `waydroid prop set` can report success and store nothing. Read every value back.

If something looks wrong: [P20](#p20-an-app-has-the-wrong-size-or-place).

### 4.8 Maps

Waze and Google Maps run in Android (Waydroid) on the Pi. Three things make them usable in a car.

**The position.**

```text
car report (every 0.6 s, about 0.8 s old) -> filter -> 2 positions a second, computed for "now"
   -> small server that speaks gpsd's protocol, on Android's own bridge only
   -> our helper app in Android -> test providers "gps" and "fused"
```

| Situation | What Android gets (CODE) |
|---|---|
| Normal | An even pace of 2 a second (`location_hz`), moved forward by the delay (`car_position_delay_ms = 800`) |
| Between reports | Wheel speed and turn rate carry the position on |
| Reports without a position (tunnel) | Goes on for up to 20 s on the wheels, with a stated accuracy that gets worse |
| No report at all | Goes on for 5 s, then "no position" |
| One position far off | Ignored as a jump. After five in a row it is believed |
| Standing | The marker is held still, although the GPS wanders |

- How the 0.8 s were found is not written down. On another car: raise the value if the marker runs behind, lower it if it overshoots at stops.
- **Plan with a helper app.** Android's own `cmd location` was refused with a `SecurityException` in the cases that we looked at (SEEN), and it cannot carry a direction.
- The feed uses a clock that never jumps. Apps throw away reports whose time goes backwards, and the Pi's clock jumps when it is set.
- **Check:** `mock location route route=Companion`. A `route=Shell` for a moment at the start is normal.

Code: [smooth.rs](../crates/carlink-apps/src/location/smooth.rs), [location_feed.rs](../crates/carlink-apps/src/location_feed.rs),
[helper app](../android/location-helper/README.md).

**The map turns with the car (CODE).** Two separate things must be right.

1. *The position needs a direction.* Android has no compass here. We keep the last direction while standing, over gaps and over a restart. The course says where the car *goes*, not where it *points*, so in gear R
   it is turned by 180 degrees. Code: [heading.rs](../crates/carlink-apps/src/location/heading.rs).
2. *The app must not be locked to north.* Waze has a setting for that. Our action first presses the button that centres the map, and otherwise switches "Keep map north up" off. The names of these settings come from help pages and are not
   confirmed in the real app. If they are wrong, nothing is changed and the screen shows the way by hand.

**The apps stay open.** After a fresh start of Android the first picture of Waze took 5.5 to 16 s, 13 s in the middle (9 starts). A running Waze came back in 0.8 to 1.9 s (SEEN). So the apps are never closed to save memory. They are taken off
Android's battery limits, Android is not restarted for a new screen size, and if it dies it starts again with the app that was in front (CODE). A trap: `waydroid status` can say STOPPED while Android runs fine.

**Sharpness.** A finer map costs pictures a second. The rule of the owner: stay sharp, and only get coarser below 20 pictures a second.

| Quality | Small area | Wide area |
|---|---|---|
| Automatic (default) | starts at 90 % | starts at 75 % |
| Sharp | 90 % | 75 % |
| Balanced | 80 % | 70 % |
| Smooth | 70 % | 60 % |

*Measured (SEEN)*, wide area at 70 %, 210 windows of 10 s, not all with a moving map: 68 windows had 15 pictures or more, 22 in the middle and 28.2 at best. The start value of 75 % was **not** measured. At the same 70 % Waze also
moved between 19 and 27.6: its one main thread is often the limit, and then a coarser map does not help.

*What "Automatic" does (CODE):*

| Rule | Value |
|---|---|
| Too slow | below 20: 5 points coarser. Below 17: 10 points. Never below 60 % |
| One judgement | the middle of 4 windows of 30 s each with a moving map. 8 windows before a step is taken back or given up |
| A step must bring | at least 1 picture a second, otherwise back |
| Finer again | only at a new start, after 10 min of smooth driving. A scale that was too slow before is tried again only after 5 such starts, and after 10, 20 and 40 when the tries fail |
| Heat | 60 s at 79 degrees C or more: 10 points coarser until the next start |
| During a route | only for the map in front, never within 500 m of a turn. A lost route is started again, and that app then keeps its scale during routes |

**Counting pictures is the hard part.** A still map draws only now and then, so a low number alone proves nothing. Count only pictures that change at least half of the screen, only while the car moves, and treat a gap over 220 ms as "perhaps a still
map". Check: `journalctl -u carlinkd | grep "map sharpness"`. Code: [sharpness.rs](../crates/carlink-apps/src/sharpness.rs),
[sharpness_watch.rs](../crates/carlink-apps/src/sharpness_watch.rs), [pictures.rs](../crates/carlink-core/src/pictures.rs).

### 4.9 Park and the end of a drive

The truck ends **every** drive with a hard power cut. In 20 starts of one afternoon none logged a shutdown, and all 18 that got far enough to check their files found the marks of a cut: `uncleanly shut down` for the journal and `Dirty bit is set` for the
boot partition (SEEN). These two lines are therefore normal in a vehicle.

**There is no message that says "ignition off".** These are the hints:

| Hint | When we notice it | Mark |
|---|---|---|
| Gear P in `PASCD` | within 1 to 2 s | gear SEEN, reaction CODE |
| The CarPlay session ends | at once | CODE |
| Speed below 1.5 m/s | within 1 to 2 s | CODE |
| The truck falls silent | after 10 s, with or without P before it. Not right after our own start | CODE |
| The car takes the screen | at once. It was the last sign before the cut in six of eight sessions, but it also comes at other times: [research, section 4](SYNC4-RESEARCH.md#4-a-possible-early-sign-of-the-cut) | pattern SEEN, not used by the code |

**P is only a hint.** In one recording the truck stood in P for at least 351 s with full power, 5.03 to 5.17 V (SEEN). So writing once is not enough, and nothing is closed, paused or locked for it. The driver may drive on at once. How long the power
stays on after P or after the stop button is not known.

**When everything is written to the card (CODE)**, in [flush.rs](../crates/carlinkd/src/flush.rs):

| Moment | What happens |
|---|---|
| The truck comes to a stand | written once, every 30 s at most |
| Gear P, end of the session, or silence | written at once (3 s after the last time at the earliest), and again 4 s later. Then good copies: Waze first, then everything else |
| Waiting in P | every 6 s, but only when 256 kB or more are waiting. This begins after the first movement, or 60 s after the first CarPlay session, because Android writes a lot while it starts |
| P again within 30 s (parking manoeuvre) | the calm pace of 6 s |
| On the road | good copies every 5 min |
| The program ends | written before it lets go of the USB port, 2 s at most |

**Good copies (CODE).** Settings, pairings, Wi-Fi networks, keys, browser cookies, Android's accounts and the small files of every installed app are copied to a folder that only root can read. Caches never are.

- A copy counts only when the app left the file alone while it was made.
- Two generations are kept. A file that has suddenly lost a table or more than half of its rows does not replace a good copy: an app that lost its database may have made a new, empty one, and that file passes every check.
- What the owner deletes goes from the copies too. A sign-out *inside* an Android app is the exception: that copy can stay for one or two more starts.

**Checks at each start (CODE)**

| When | What | Limit |
|---|---|---|
| Before Bluetooth, network and `carlinkd` | own files, keys, pairings, networks | 2 s, killed after 4 s |
| Beside the start of the picture | browser and Android sign-ins | 20 s, killed after 30 s |
| While Android starts | the three databases of Waze | 12 s |
| 90 s later, then every 10 min | the map file of Waze | |

This is only an order. If a check hangs, everything starts as before. **Never let the picture depend on a check.** Logs hold only numbers, because file names can contain an account or a network.

**Fewer writes (CODE).** Changed data waits 10 s in place of 30 s, and less of it waits in memory ([90-carlink.conf](../deploy/sysctl/90-carlink.conf)). A shorter `commit` of the file system would not help: a database is changed in
place and waits for the first limit. The journal is written every 20 s ([50-carlink.conf](../deploy/journald/50-carlink.conf)), so **the last 20 s before a cut are missing in it**. How much is written in an hour was not measured.

What still can go wrong is in [P9](#p9-a-power-cut-damages-files), the complete design in [ARCHITECTURE.md, section 3.10](ARCHITECTURE.md#310-power-cuts).

---

## 5. Problems and fixes

### 5.1 Quick look

The numbers are fixed names, given as the problems were written down. The text below is sorted by topic, so they are not in order there.

| # | You see | Cause | Fix | Mark of the fix |
|---|---|---|---|---|
| [P1](#p1-the-role-knob-says-host-but-there-is-no-host) | The Pi reboots 1.1 s after the role switch | The kernel never really becomes host | Force host mode in the controller | SEEN |
| [P2](#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch) | No role switch request | SYNC is not ready yet | Present again when it stops asking | does no harm: SEEN |
| [P3](#p3-the-program-crashes-when-the-car-appears) | Crash when the car appears | USB library built without a feature | Switch the feature on | SEEN |
| [P4](#p4-restarting-the-program-costs-the-power) | A restart in the truck reboots the Pi | The car's host vanishes | Do not restart there once the Pi is host | rule only |
| [P5](#p5-the-first-network-block-fails) | First network block fails | Car not ready | Retry, then claim again | SEEN |
| [P6](#p6-no-invite-from-the-car) | iAP2 is fine, no session | No invite, or a late one | Wait or next start | open |
| [P7](#p7-the-session-looks-dead-while-sound-is-set-up) | Session ends when sound starts | Car answers one by one | Wait 10 s | CODE |
| [P8](#p8-undervoltage-under-load) | `Undervoltage detected!` | Load on a car port | No builds, lower clock | partly |
| [P9](#p9-a-power-cut-damages-files) | Files broken after a drive | Hard power cut | Save in P, copies, checks | CODE |
| [P10](#p10-waze-shows-no-roads) | Waze without roads | Damaged tile file | Delete that file | SEEN |
| [P11](#p11-speed-is-zero-while-driving) | Speed 0 on the road | Empty slots in `PASCD` | Last slot that is not zero | CODE |
| [P12](#p12-the-clock-is-wrong-after-every-start) | Wrong time after start | No clock battery | Set it from the position | SEEN |
| [P13](#p13-the-picture-fills-only-part-of-the-screen) | Narrow picture | Feature not offered | Offer `viewAreas` | SEEN |
| [P14](#p14-wide-layout-accepted-but-the-page-is-empty) | Empty page in the wide layout | Area missing in the header | Fill in bytes 32 to 47 | SEEN |
| [P15](#p15-the-picture-stutters) | Jerky maps | Work done one after another | Two threads, less to draw | SEEN |
| [P16](#p16-sound-with-holes-or-missing-words) | Gaps, lost words, silence | Buffers, silent ringtone | Bigger cushion, never drop speech | mostly SEEN |
| [P17](#p17-calls-vanish-or-jump-to-the-cars-own-kit) | Calls vanish or change sides | Sound server crash, two kits | Ask later, leave calls alone | CODE |
| [P18](#p18-a-copied-program-file-does-not-start-carplay) | `Permission denied` | Rights lost by copying | Use the installer | SEEN |
| [P19](#p19-the-kernel-log-is-flooded) | Thousands of `Mode Mismatch` lines | Not analysed | Filter them | open |
| [P20](#p20-an-app-has-the-wrong-size-or-place) | One app too narrow, cut or huge | Four sizes mixed up | See the table there | mixed |
| [P21](#p21-an-online-service-is-dead-after-the-truck-has-left-home) | An online service is dead after leaving home | A connection of the Wi-Fi at home stays open | Watch the own address, connect anew | CODE |
| [P22](#p22-the-iphone-does-not-give-its-contacts-and-calls) | No contacts, favourites or recent calls | The iPhone refuses them | Unlock it. The Pi keeps asking | CODE |

### 5.2 USB and power

#### P1. The role knob says "host", but there is no host

- **Symptom.** The car asks for the role switch. No car appears on USB. The Pi loses power about 1.1 s later and starts again, for ever. In three recorded
  cases it took 1.10 to 1.11 s.
- **Cause.** The car feeds 5 V into the port. The kernel's `dwc2` driver takes that as "session already valid" and skips the step that forces host mode. Writing the knob
  succeeds and it reads `host`, but the controller is still a device. The car waits for a host, sees none and switches the port off. The first half was measured in the
  controller's registers. Why the car switches off is ASSUMED.
- **Wrong track.** It looks exactly like a weak supply. We first blamed the power and wanted a battery. The voltage was normal until the last sample.
- **Fix.** After writing the knob, set the "force host" bit in the controller (register `GUSBCFG`, bit 29, with bit 30 cleared) through `/dev/mem`. Then wait until
  `GINTSTS` bit 0 reports host mode. The program needs `cap_sys_rawio` for this. It first checks that the address really belongs to such a controller.
- **Check.** Good: the log says `is host after 100 ms (forced, the kernel had left it)`. Bad: the knob says `host` and no USB device appears.
- **Where.** [dwc2.rs](../crates/carlink-usb/src/dwc2.rs), commit [bccacb8](https://github.com/Vergona1/CruisePlay/commit/bccacb8). SEEN.

Our own guard made it worse at first. After three such starts it paused for two minutes and asked for power hardware, also after a plain crash. The pause is now 5 s, and the
marker is removed as soon as the car is found: [boot.rs](../crates/carlink-usb/src/boot.rs), commit
[2267f35](https://github.com/Vergona1/CruisePlay/commit/2267f35).

#### P2. The car sees the phone but does not ask for the role switch

- **Symptom.** `C0 53` is answered. After that only the HID message of [section 3.2](#32-the-pi-as-a-phone-usb-device) comes once a second.
- **Cause.** SYNC decides when it is ready, not we. Probably the port has power before SYNC's CarPlay part is awake (ASSUMED). It happens when the engine is cranked just as the Pi starts, and as long as the
  screen of the car is off (SEEN). The questions and the times are in [section 3.2](#32-the-pi-as-a-phone-usb-device).
- **It can take long (SEEN).** On one day the request came 0.6, 57, about 390, 608 and 880 s after the first presenting, all with the same truck and the same cable. The one with 880 s had 32 presentings. Before the fast one there had been a start of only a few seconds.
  Slow starts came with the truck started from afar and nobody in it yet (reported by the driver for some of them), so SYNC may wait for the driver (ASSUMED, [E4](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments)).
- **Fix.** Look again soon. When the car has been silent for 3 s after its ten questions, so about 12 s after a presenting, leave the bus for 1 s and present the phone again. It was 45 s before. From the ninth time on wait
  at least 30 s. Without any question be patient for 45 s, then 60 s.
- **Result.** Presenting again 36 times did no harm, nor did 32 times in one start (SEEN). It does not seem to wake SYNC, but it gives the request a chance as soon as SYNC is ready: one start waited the full 45 s for nothing, and had the request 1.4 s after the new
  presenting (SEEN).
- **Check.** `with no role-switch request, and the car stopped asking; re-presenting`.
- **Where.** `role_switch_quiet_ms` and `role_switch_grace_ms` under `[usb]`, [ffs.rs](../crates/carlink-usb/src/ffs.rs) and [driver.rs](../crates/carlink-usb/src/driver.rs), commit
  [0be162d](https://github.com/Vergona1/CruisePlay/commit/0be162d).

#### P3. The program crashes when the car appears

- **Symptom.** A panic in the same second as "car found", then the power goes.
- **Cause.** The USB library `nusb` was built without its `tokio` feature. The simulated car never opens a real USB device, so no test found it.
- **Fix.** Switch the feature on, and test with a real USB device once.
- **Where.** Commit [726fef8](https://github.com/Vergona1/CruisePlay/commit/726fef8), test in [host.rs](../crates/carlink-usb/src/host.rs). SEEN.
- **Lesson.** A simulator does not replace the first real device.

#### P4. Restarting the program costs the power

- **Symptom.** After `systemctl restart carlinkd` in the truck the Pi reboots. Two planned restarts were the last thing in the log of that start (SEEN). Twice, when a crash gave the host role back, the power was gone
  0.11 s later (SEEN).
- **Cause.** ASSUMED: the car takes a vanished host for an unplugged phone and switches the port off.
- **Fix.** None in software. Install at home and let the next start of the truck load the new version. Never use `install.sh --start` in the truck.
- **Exception.** One restart while the Pi was still a USB *device*, so before the role switch, kept the power (SEEN once). It is no reason to try it on a drive: nobody can see from the seat which role the Pi has.
- **Where.** The idea of handing the host role over is described, not built: [ARCHITECTURE.md, section 3.10](ARCHITECTURE.md#310-power-cuts). The test for it is experiment E1 in
  [SYNC4-RESEARCH.md](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments).

#### P5. The first network block fails

- **Symptom.** `NCM bulk OUT transfer error (1 in a row)`. It happened in 14 of 22 starts counted.
- **Cause.** The car's network part does not take data right after it is switched on (ASSUMED).
- **Fix.** Clear the error and try again after 200 ms, up to five times. The errors went on for about 0.6 s after the role switch and were survived, again on a later day (SEEN). If that fails, release the car and claim it again **without** touching the role. This worked in the
  truck once: claimed again after 0.23 s, picture 3.9 s later.
- **Check.** One error followed by `first network frame sent` is harmless. `car re-claimed (1 of 3)` is the harder case.
- **Where.** [host.rs](../crates/carlink-usb/src/host.rs), [reclaim.rs](../crates/carlink-usb/src/reclaim.rs), commit
  [2267f35](https://github.com/Vergona1/CruisePlay/commit/2267f35). SEEN.

#### P8. Undervoltage under load

- **Symptom.** `Undervoltage detected!` in the kernel log. An earlier build on the Pi in the truck was lost to a power cut.
- **Cause.** A Pi 5 under full load can need more than the port gives.
- **Fix.** Never compile or run `apt` on the truck's power. If it still happens, `install.sh --arm-freq 1500` limits the clock. Waze still ran at about 27 pictures a second with
  that limit (SEEN). That it cures the undervoltage was not measured.
- **Check.** `sudo cruiseplay status` shows the voltage and the `throttled` value.

#### P18. A copied program file does not start CarPlay

- **Symptom.** The service runs, the car sees nothing, the log says `Permission denied` for `usb_gadget`.
- **Cause.** The rights of `carlinkd` are attached to the file. Copying it loses them, also with `cp -p`.
- **Fix.** Use the installer ([install.sh](../deploy/install.sh)).
- **Check.** `getcap /usr/local/bin/carlinkd` must print a list. `systemctl is-active` proves nothing. Look for `gadget presented` in the log. SEEN.

#### P19. The kernel log is flooded

- **Symptom.** `Mode Mismatch Interrupt: currently in Host mode`, about 190,000 lines in one collected log. Other messages get lost.
- **Cause.** Not analysed. Probably a side effect of the forced mode (ASSUMED). Good sessions exist with and without it.
- **Fix.** None. Leave it out when reading: `journalctl -b -k | grep -v 'Mode Mismatch'`.

### 5.3 Session

#### P6. No invite from the car

- **Symptom.** iAP2 is ready and the car is visible on the network, but there is no invite, or it comes seconds late. No picture follows. Our own attempt after 3 s ends with a timeout,
  either at the TCP connection or, after an accepted SETUP, at `GET /info`.
- **How often (SEEN).** 16 of 22 links that could be followed got an invite and a picture. The other six got no picture: four had no invite, one had it after 2.0 s but port 7000
  did not answer, and one had it only while our own attempt was already waiting.
- **Another form (SEEN once).** SYNC asked for the role switch only 116 s after the power, with a restart of our program in between, and then refused every connection to its port 7000 for more than 25 s. It ended when the power went off and on again. What would have
  helped without that is open: [E25](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments).
- **Cause.** ASSUMED: SYNC was still starting or was going down. The six recordings above end within 20 s after our first attempt.
- **Fix.** Try again: a pause of 1 s, then up to 3 s for an invite. After 120 s without a picture the program rebuilds the USB link (CODE, never seen at work).
- **Check.** `source=LegacyFallback` in place of `source=Invite`.
- **Where.** [discovery.rs](../crates/carlink-airplay/src/discovery.rs), [lib.rs](../crates/carlink-airplay/src/lib.rs).

#### P7. The session looks dead while sound is set up

- **Symptom.** The picture would drop about 3 s after music or the assistant starts. Found by reading the code, before it happened.
- **Cause.** The car answers requests strictly one after another. A `/feedback` that is sent during a slow SETUP is answered only after it, once 567 ms later (SEEN).
- **Fix.** Only one open `/feedback` at a time, and 10 s of patience in place of 3.
- **Check.** `the car is slow to answer /feedback` is a warning, not the end.
- **Where.** [session.rs](../crates/carlink-airplay/src/session.rs), commit [2267f35](https://github.com/Vergona1/CruisePlay/commit/2267f35). CODE.

### 5.4 Power cuts, files, clock and vehicle data

#### P9. A power cut damages files

- **Symptom.** Settings, sign-ins or maps are lost after a drive.
- **Cause.** Every drive ends with a hard power cut, and what was being written at that moment is broken.
- **Fix (CODE).** Write early, keep good copies, check at each start: [section 4.9](#49-park-and-the-end-of-a-drive). Own files are written as a new file, `fsync`, rename, `fsync` of the folder
  ([fsutil.rs](../crates/carlink-core/src/fsutil.rs)).
- **Where.** First commit [d830520](https://github.com/Vergona1/CruisePlay/commit/d830520).

**What this cannot do**

- It was tested on a PC, not by real cuts in the truck. SQLite's quick check called 142 of 200 deliberately damaged files "ok" in a PC test.
- A cut right after the stop button comes before any writing. The last seconds are always lost, and a cut in the middle of an app's own write cannot be prevented.
- A card can lose data that it has confirmed, or damage data beside it. No `fsync` helps, and the copies are on the same card. Keep an image of the card at home.
- The boot partition is the worst place for a damage, because the Pi may then not start. Nothing of ours writes there during a drive. Never update the system in the vehicle.
- The service behind an old sign-in may refuse the copy.

**A small battery board that ends the Pi properly is the only real cure.** We have not tried one.

#### P10. Waze shows no roads

| What you see | Likely cause | What to do |
|---|---|---|
| Buttons and car, no roads, no route, the same after every start | Damaged map file (SEEN once) | Remove the file, see below |
| The whole screen black or frozen, other apps too | The video path, not the map | [4.2](#42-video), [5.5](#55-picture) |
| An empty map without internet, or a dark map at night | Not a fault | Nothing. The program never judges the look of a map, for this reason |
| A gray map although the log says `tiles=ok` | A damage that SQLite's check cannot see | Remove the file by hand |
| The map is there, the marker does not move | No position in Android | [4.8](#48-maps) |

- **Cause of the first row.** Its map cache `tiles_nt.db`, an SQLite database, was damaged. It was last written in the second of a power cut.
- **Wrong track.** We thought that the map lost its drawing surface when the size changed, and forced a redraw. That did nothing. It is off now (`redraw_after_resize`).
- **Fix by hand.** Stop Waze, delete `tiles_nt.db` and the files beside it that begin with that name, open Waze. The roads came back within seconds. Sign-in and route were kept (SEEN).
  The commands below are put together from the code and were not run in this form (CODE). Android must be running:

  ```sh
  sudo /usr/libexec/carlink-intent stop com.waze
  sudo waydroid shell -- sh -c 'ls -l /data/data/com.waze/waze/maps/tiles_nt.db*'
  sudo waydroid shell -- sh -c 'rm -f /data/data/com.waze/waze/maps/tiles_nt.db*'
  ```

  Look at the second line's answer before you use the third. Then open Waze from the launcher.
- **Fix in the code (CODE).** The file is checked at each start of Android, 90 s later and then every 10 minutes. Two damaged results 30 s apart, and surely no route: Waze is stopped and the file removed. If a route may run, one message appears and
  the repair waits. After 2 real repairs or 4 stops the program gives up and logs that the card may be failing.
- **Check.** `journalctl -u carlinkd | grep "files of Waze"`. Words for each file: `ok`, `cured`, `damaged`, `missing`, `busy`, `unknown`, `changing`, `large`, `foreign` (encrypted, or from a newer SQLite), `poorer`, `saved`,
  `same`.
- **Not confirmed on the Pi:** where the two small databases of Waze really are (`missing` is a normal answer), and how long the checks take.
- **Where.** [map_care.rs](../crates/carlink-apps/src/map_care.rs), [files.rs](../crates/carlink-apps/src/bin/carlink-intent/files.rs), commits
  [1d44722](https://github.com/Vergona1/CruisePlay/commit/1d44722) and [0610062](https://github.com/Vergona1/CruisePlay/commit/0610062).

**How to check the database of any app safely**

1. Never open the app's own file. Copy it with its `-wal` and `-journal` into memory. SQLite then finishes there what the cut left open, and the original stays untouched.
2. Run `PRAGMA quick_check` on the copy, with the rights of the app and not as root.
3. Call it damaged only when SQLite says so **and** a second reading agrees. No time or any other error means "unknown", and nothing changes.
4. If the file changed while it was copied, the result counts for nothing.
5. Before you remove a database, remove its `-wal`, `-shm` and `-journal`. Otherwise the new file takes over the old log.
6. A cache may be deleted. Sign-ins and settings may only be replaced by a good copy, never just deleted.

#### P11. Speed is zero while driving

- **Cause.** `PASCD` has ten slots, but the last ones are empty and say 0. Reading the last slot gives 0.
- **Fix.** Take the last slot that is not zero. When all are zero, the truck stands. A stop shows one report late at most.
- **Where.** [nmea.rs](../crates/carlink-vehicle/src/nmea.rs), commit [98e457e](https://github.com/Vergona1/CruisePlay/commit/98e457e). The sentence is SEEN, the fix is CODE.

#### P12. The clock is wrong after every start

- **Symptom.** Boots overlap in the journal. Log times jump by minutes. Secure connections can fail early.
- **Cause.** The Pi 5 has a clock but no battery is fitted.
- **Fix.** Set the clock from the car's position reports: only forward, once per run, when two reports agree and the difference is over 30 s. A battery on the Pi's clock connector is simpler.
- **Trap for your own analysis.** Never compare wall-clock times across the jump. One of our own notes had a wait of "4 minutes" that was really 31 s. Use the boot ID and the time since the kernel started.
- **Where.** [clock.rs](../crates/carlink-vehicle/src/clock.rs). SEEN: `system clock stepped from GNSS time`.

#### P21. An online service is dead after the truck has left home

- **Symptom.** The player is in the device list of Spotify, but picking it does nothing. The internet works.
- **Cause.** The Pi starts on the Wi-Fi of the place where it is parked and loses it about 95 s later on the road. An open TCP connection does not notice that: it stays "established" and dead, and what goes into it is lost (SEEN).
- **Fix.** Rule for every program with a long connection: look now and then which own address leads to the internet. When it is another one, connect anew. When none leads out for a moment, wait: the old network may come back.
- **Check.** `the Spotify device connects anew` with the reason `the car is on another network`.
- **Where.** [way_out.rs](../crates/carlink-apps/src/way_out.rs), used by [connect.rs](../crates/carlink-apps/src/connect.rs), commit [a0f5956](https://github.com/Vergona1/CruisePlay/commit/a0f5956). The fault is SEEN, the fix CODE.

### 5.5 Picture

#### P13. The picture fills only part of the screen

- **Symptom.** The picture covers about 70 % of the glass. `/info` names only 1334 x 882.
- **Cause.** The car names the wide layout only after the phone has offered `viewAreas`. The program stops offering it after two failed sessions in a row in which the car answered, or six in
  which it stayed silent, until a picture came. Dials that never reached the car do not count (CODE).
- **Fix.** Offer it in the first SETUP: `view_areas = true`.
- **Check.** `enabled_features=Some("viewAreas")` and `screen of the car width=1920 height=886`.
- **Proof.** On one day the setting was switched between starts. Off: 5 sessions with 1334 x 882. On: 5 sessions with 1920 x 886. The size followed the offer every time (SEEN).
- **Where.** [session.rs](../crates/carlink-airplay/src/session.rs), commit [0d656a6](https://github.com/Vergona1/CruisePlay/commit/0d656a6). SEEN.

#### P14. Wide layout accepted, but the page is empty

- **Symptom.** Everything in the log is healthy and the driver sees an empty page.
- **Cause.** Very likely the visible area in the video header was left at zero, so the car did not know what to show. We never went back to test the zeros again.
- **Fix.** Fill in bytes 32 to 47 ([section 4.2](#42-video)). Send a new header and an IDR after **every** `updateViewArea`, also when nothing changed.
- **Check.** The log line `header of the VideoConfig bytes_16_to_48`. Zeros in the second half are the fault. Compare it with the [test vectors](SYNC4-REFERENCE.md#8-video).
- **Where.** [screen.rs](../crates/carlink-airplay/src/screen.rs), commit [b67be80](https://github.com/Vergona1/CruisePlay/commit/b67be80). The owner confirmed the big picture (SEEN).
- **Lesson.** A healthy connection says nothing about the picture. Somebody has to look.

A related trap: do not treat a new area as a new display. The first design would have restarted the encoder and the Android apps for each change. Now the stream keeps its size and only the drawing area
moves: commits [7a2779f](https://github.com/Vergona1/CruisePlay/commit/7a2779f) and [37e3c3c](https://github.com/Vergona1/CruisePlay/commit/37e3c3c). SEEN.

#### P15. The picture stutters

- **Symptom.** 13 to 16 pictures a second while a map moves.
- **Fix, in several steps.** Together they gave about 27 pictures a second in Waze at 1920 pixels in good stretches (SEEN; the usual numbers are in [4.8](#48-maps)). What each step brings was not measured apart.

| Step | Where |
|---|---|
| Capture and encoding in two threads, always the newest picture | [video.rs](../crates/carlink-media/src/video.rs), [dc041b2](https://github.com/Vergona1/CruisePlay/commit/dc041b2) |
| Ask for the next picture in step with the screen | [pacing.rs](../crates/carlink-media/src/pacing.rs) |
| Draw at 30 pictures a second, as the car takes them, not at 60 | [77140a0](https://github.com/Vergona1/CruisePlay/commit/77140a0) |
| Android draws a smaller picture and enlarges it | [37e3c3c](https://github.com/Vergona1/CruisePlay/commit/37e3c3c) |
| "Automatic" map quality, [section 4.8](#48-maps) | [sharpness.rs](../crates/carlink-apps/src/sharpness.rs), [8f0815b](https://github.com/Vergona1/CruisePlay/commit/8f0815b) |
| Picture and sound go before the apps when the processor is busy | [priority.rs](../crates/carlink-media/src/priority.rs) |

- **Check.** The log line `video timing (p50/p95/max)`, every 10 s. A high `capture_wait_ms` with a moving map means that the app is slow. A high `encode_ms` or `replaced` means that the Pi is
  overloaded.
- **A map that blurs in turns.** More bits for larger pictures and a limit on how coarse a picture may get (`encoder_max_qp = 42`):
  [cf676cd](https://github.com/Vergona1/CruisePlay/commit/cf676cd). The values are chosen, not measured in the truck (CODE).

#### P20. An app has the wrong size or place

**Is only one app wrong, or the whole screen?** One app means Android or its files. The whole screen means the video header, the area or the encoder. The sizes are explained in [4.7](#47-one-picture-four-sizes).

| You see | Cause | Fix | Mark |
|---|---|---|---|
| The launcher has the wrong width for a moment after a switch | The compositor gives the window its old size once more | Ask for the size again. Log: `the window has another size; asking again` | SEEN |
| An app stays narrow after the switch to wide | Android's window was started too narrow and cannot grow | Start it with the largest area: [37e3c3c](https://github.com/Vergona1/CruisePlay/commit/37e3c3c) | CODE |
| An app lies under the side bar or is cut at the left | Android centres its picture and the window was not moved | Formula in 4.7. Log: `Android's window has no place that fits this screen` | CODE |
| Everything in Android is huge or tiny | Size changed without density | Change both: [ef19392](https://github.com/Vergona1/CruisePlay/commit/ef19392) | CODE |
| A black border at the right or bottom | The capture is smaller than the encoder | Log: `captured frames are smaller than the encoder size; the rest is black` | CODE |
| Taps hit the wrong place in the small layout | Touch scaled to 1334, not to 1920 | [4.3](#43-touch-and-buttons) | CODE |

### 5.6 Sound and calls

#### P16. Sound with holes or missing words

| Symptom | Cause | Fix | Mark |
|---|---|---|---|
| Words missing in spoken answers | Answers arrive faster than they are spoken, and the full buffer dropped the oldest | Never drop speech; stop reading while the buffer is full. [42f4341](https://github.com/Vergona1/CruisePlay/commit/42f4341) | SEEN |
| Short holes in music | Only 20 ms of cushion | 120 ms, filled again after a hole. [42f4341](https://github.com/Vergona1/CruisePlay/commit/42f4341) | SEEN |
| The phone's music over Bluetooth is choppy now and then | Heard by the driver (SEEN). Packets come late, and PipeWire plays silence until they are there (read in its [source](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/media-source.c)). Why they are late is ASSUMED: Wi-Fi on the same antenna, or other Bluetooth work | A cushion of 200 ms that mends what comes late and grows after a hole; no paging of absent phones while music streams. Wi-Fi on 5 GHz | SEEN on one drive: two holes, 66 ms together, in the first two minutes, then none in the log. The driver heard good sound |
| The caller sounds chopped or scratchy | Heard by the driver (SEEN). PipeWire 1.4.2 does not replace lost call packets, and writes silence when its buffer runs dry (read in its [source](https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/1.4.2/spa/plugins/bluez5/sco-source.c)). That this was the reason in the truck is ASSUMED | The voice goes on over a hole, and the buffer to the car refills once after a loss. Wi-Fi on 5 GHz. The next steps: [E28](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments) | CODE |
| Music stops for 5 s without a sound | A silent ringtone player took the main stream | Open the ringtone only for real sound. [77140a0](https://github.com/Vergona1/CruisePlay/commit/77140a0) | Fault SEEN, fix CODE |
| No spoken turns while the radio plays | Waze plays into the music stream, which is closed then | Send sound after a silence as a prompt on stream 101. [77140a0](https://github.com/Vergona1/CruisePlay/commit/77140a0) | CODE |

**Check.** `speech played ... received_ms played_ms dropped_ms`: the last number must be 0. `audio playout underruns=` appears only when something went wrong.
For the phone: `the phone streams codec=...` names the codec, and `holes in the sound of the phone` appears in each minute with trouble. `mended` was not heard,
`heard` was. No such line although it sounded choppy: the holes are not in the Bluetooth part.

**Dull sound is another matter.** Without more, the phone streams with SBC and not with AAC, because PipeWire of Debian has no AAC. An iPhone agreed on SBC with up to 389 kbit/s (bitpool 64) in the truck, which is a high quality for SBC (SEEN).
AAC should keep more of the music, but it does not cure holes (ASSUMED). [How to add it, test it and go back, and why it is off](../deploy/README.md#aac-for-the-music-of-the-phone).

#### P17. Calls vanish or jump to the car's own kit

- **Symptom.** One second after connecting, the call is gone from the screen and all Bluetooth sound is dead.
- **Cause.** The sound server's Bluetooth part (WirePlumber) crashed when we asked for the call's sound before the phone had opened it. It crashed once in the recordings (SEEN).
- **Fix.** Ask only after the phone has opened call sound once. A service that restarts does not mean that the call is over:
  [625e224](https://github.com/Vergona1/CruisePlay/commit/625e224), [2879446](https://github.com/Vergona1/CruisePlay/commit/2879446). CODE.
- **Two kits.** When the car takes the sound of a call, leave it there until the driver asks for it: [8542d18](https://github.com/Vergona1/CruisePlay/commit/8542d18). CODE, from one recorded call.

#### P22. The iPhone does not give its contacts and calls

- **Symptom.** Calls work, but the phone book, the favourites or the recent calls stay empty. The iPhone refuses the lists (SEEN).
- **Cause.** Not the lock alone: one iPhone, reported as unlocked, turned the link down (errno 111, `LinkTaken`) at every try for 18 minutes (SEEN). In four of five starts with a picture it did so, in one it sent all three lists at once (SEEN). ASSUMED: another car kit, such as the truck's own Bluetooth, has the lists ([E26](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments)). For the other reasons in the log "Sync Contacts" may be off for the Pi.
- **Fix.** With `LinkTaken`: disconnect the iPhone from the truck's own Bluetooth, or remove that pairing. In the first start after the pairing was removed on the iPhone, all three lists came at the first try, 10 s after the phone had connected (SEEN once; more starts have to show it). Nobody has to press a button in the car: the Pi asks again every few seconds, later every minute, as long as the phone is connected. Before, it gave up after three more tries.
- **Check.** The `reason` in the log. What each one means, and all pauses: [README of carlink-phone](../crates/carlink-phone/README.md).
- **Where.** [pbap.rs](../crates/carlink-phone/src/pbap.rs), commit [3dfac93](https://github.com/Vergona1/CruisePlay/commit/3dfac93). CODE.

---

## 6. From an empty SD card to a picture

Work through the stages in order. Each one has a goal, the commands, what you should see, and what to do if you do not. All options of the installer, the phone, Wi-Fi, Spotify and Android are in
[deploy/README.md](../deploy/README.md).

**You need**

- a Raspberry Pi 5 (we used 8 GB) with a fan or heat sink, and an SD card
- a good 5 V / 5 A supply for home
- a USB-C data cable to the car's CarPlay port
- a PC with an SSH client and an SSH key pair

### Stage 0. Try it without any hardware

**Goal:** the program works on your PC with a made-up car. You need git and Rust 1.90 or newer. On Debian also `build-essential`, `pkg-config`, `cmake` and `clang`. On Windows Rust needs a linker: the C++ build tools of Visual Studio.

```sh
git clone https://github.com/Vergona1/CruisePlay.git
cd CruisePlay
cargo run -p carlinkd -- --simulate-for 30
```

**You should see:** exit code 0 after 30 s and `the simulated session was complete`. Several WARN lines are normal on a PC: no shell, no touch device, no sound nodes, files of Waze not checked. The first build takes some minutes. **If not:** the last log line names the stage. This has nothing to do with your car yet. What the made-up car cannot show is in
[SYNC4-RESEARCH.md](SYNC4-RESEARCH.md#5-what-the-made-up-car-does-differently).

### Stage 1. Write the SD card

**Goal:** a Pi that you can reach over SSH.

1. Write **Raspberry Pi OS trixie, 64 bit** with the Raspberry Pi Imager. In its settings choose a host name of your own, the user `pi`, SSH with your public key, and your Wi-Fi.
2. Put the card in, connect the good supply, wait some minutes.

```sh
ssh pi@<your-pi>.local
uname -m && . /etc/os-release && echo "$VERSION_CODENAME"
```

**You should see:** `aarch64` and `trixie`. **If not:** no answer usually means the wrong Wi-Fi or no key. Connect a network cable and try again.

[prepare-sdcard.ps1](../deploy/wifi/prepare-sdcard.ps1) does the same from Windows, with every Wi-Fi network that the PC knows. The passwords are then on the card: see
[deploy/README.md, section 4](../deploy/README.md#4-iphone-wi-fi-and-spotify) for how to remove them.

### Stage 2. Install at home

**Goal:** all programs, services and the USB overlay are in place. Never build on the truck's power.

When the [page of the releases](https://github.com/Vergona1/CruisePlay/releases) has a file, [one command on the Pi](../deploy/README.md#the-finished-programs-nothing-is-compiled) does this stage without compiling. Otherwise, and always for your own changes:

On the PC, in PowerShell, in the project folder:

```powershell
tar --exclude=./target --exclude=./.git --exclude=./.cargo -cf $env:TEMP\cruiseplay.tar .
scp $env:TEMP\cruiseplay.tar pi@<your-pi>.local:
```

On the Pi:

```sh
mkdir -p ~/CruisePlay && tar -xmf ~/cruiseplay.tar -C ~/CruisePlay && cd ~/CruisePlay
sudo bash deploy/install.sh --dry-run
sudo bash deploy/install.sh
sudo reboot
sudo cruiseplay status
```

**You should see:** `carlinkd` active, a USB role knob that ends in `-role-switch`, and a list of `capabilities`.

| If not | Then |
|---|---|
| No role knob | `dtoverlay=carlink-dwc2` must be in `/boot/firmware/config.txt`, and no other `dwc2` line |
| No capabilities | The program was copied by hand: [P18](#p18-a-copied-program-file-does-not-start-carplay) |
| The build runs out of memory | `--jobs 2` |
| An old version runs | Keep the `m` in `tar -xmf`: with old file times cargo may keep an old program |

### Stage 3. Test the role switch at home

**Goal:** the Pi's port can be device and host.

```sh
sudo systemctl stop carlinkd
sudo carlink-probe --role-test
sudo systemctl start carlinkd
```

**You should see:** it becomes host and device again. **If not:** check the overlay as in stage 2. This test does not prove [P1](#p1-the-role-knob-says-host-but-there-is-no-host), because at home nobody feeds 5 V in the way the car does.
**Never run it in the truck.**

### Stage 4. First visit: only listen

**Goal:** the truck takes the Pi for a phone.

1. Unplug every phone from the truck.
2. At home: `sudo cruiseplay probe`, then `sudo poweroff`.
3. Park outside with the engine on. Plug the Pi into the CarPlay data port. Wait 3 minutes.
4. At home again: `sudo cruiseplay probe-log`

**You should see:** `C0 53`, and a line with `ROLE SWITCH`.

| If not | Then |
|---|---|
| Nothing at all from the car | Another port or cable. It must be the data port that CarPlay uses |
| `C0 53`, but no `ROLE SWITCH` | [P2](#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch) |
| `no probe runs left` | The probe allows three starts. A start at home uses one too, and the truck may start the Pi several times in a row. Give the probe command again |

### Stage 5. Second visit: switch the role

**Goal:** the Pi is host, and the power holds. The same steps with `sudo cruiseplay probe --switch`.

**You should see:** the car's interfaces with the class `ff/f0/00`, `window-complete`, and no voltage below about 4.8 V. **If the Pi restarts here,** read [P1](#p1-the-role-knob-says-host-but-there-is-no-host) **before** you buy power hardware.

### Stage 6. The picture

**Goal:** CarPlay runs.

```sh
sudo cruiseplay normal
sudo poweroff
```

Plug the Pi into the parked truck. **You should see** our picture some seconds after the Pi has booted. At home, `journalctl -b -1 -u carlinkd` shows the [good signs](#72-in-the-vehicle).

| The last good sign | Read |
|---|---|
| `gadget presented` | [P2](#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch) |
| `ROLE SWITCH` | [P1](#p1-the-role-knob-says-host-but-there-is-no-host) |
| `is host after` | [P3](#p3-the-program-crashes-when-the-car-appears), [P5](#p5-the-first-network-block-fails) |
| `iap2: ready` | [P6](#p6-no-invite-from-the-car) |
| `CarPlay session streaming`, but no picture | [P14](#p14-wide-layout-accepted-but-the-page-is-empty), then `journalctl -u carlink-compositor` |

### Stage 7. Check the rest

In this order: touch in all four corners, music, the voice button, both sizes of the screen, a call. Then Android with the maps, which is optional:
[deploy/README.md, section 5](../deploy/README.md#5-waze-and-google-maps-optional-experimental).

### Every day

- Install new versions at home. Do not restart `carlinkd` in the truck ([P4](#p4-restarting-the-program-costs-the-power)).
- To remove everything: `sudo bash deploy/uninstall.sh`.

---

## 7. Debugging

### 7.1 Without a car

| Command | Use |
|---|---|
| `carlinkd --simulate` | The whole program with a made-up car |
| `carlinkd --simulate --simulate-size 1920x886` | Another screen size |
| `carlinkd --simulate --simulate-drive docs/samples/made-up-drive.txt` | A [made-up drive](samples/made-up-drive.txt): NMEA lines with checksums, one group for each second, an empty line between groups. It needs `--simulate`, also beside `--simulate-for`. The log does not print the decoded speed; the tests in [nmea.rs](../crates/carlink-vehicle/src/nmea.rs) check that |
| `carlinkd --check-config --config FILE` | Checks the settings. Without `--config` it looks for `/etc/carlink/carlink.toml` |
| `carlinkd --print-default-config` | Shows every setting |

Tests, and what runs on which computer: [AGENTS.md](../AGENTS.md#build-and-test).

The made-up car covers iAP2 and CarPlay. It does **not** cover USB, power and the role switch, and it differs from SYNC 4 in [some points](SYNC4-RESEARCH.md#5-what-the-made-up-car-does-differently). Problems P1 and P3 passed it without a sign. A PC on the Pi's port can show the gadget (`lsusb -v`), but it cannot
play the car after the switch.

### 7.2 In the vehicle

Park first. Let a second person look at the log.

```sh
sudo cruiseplay status      # services, USB, voltage
sudo cruiseplay boot        # what the last start did and when
sudo cruiseplay logs        # live log
journalctl -b -o short-monotonic -u carlinkd
```

**Good signs, in order**

| Log text | Stage |
|---|---|
| `gadget presented` | The Pi is visible as a phone |
| `ROLE SWITCH` | The car wants CarPlay |
| `is host after 100 ms (forced, the kernel had left it)` | The switch really worked |
| `first network frame sent` | The network runs |
| `iap2: ready` | iAP2 is complete |
| `source=Invite` | The car invited us |
| `CarPlay session streaming` | The picture is on its way |

The **last** of these lines tells you which part of this guide to read. Complete samples of good and bad starts are in the
[reference, section 12](SYNC4-REFERENCE.md#12-samples-of-starts).

**Settings for more detail** (in `/etc/carlink/carlink.toml`, see [carlink.example.toml](../deploy/carlink.example.toml)): `trace` under `[usb]`, `trace_messages` under `[iap2]` and `first_contact_dump` under
`[carplay]` are on by default, so check only that nobody switched them off. `trace_packets` under `[iap2]` is off. `first_contact_dump` writes what a new car says to `first-contact-*.log` in the log folder. It answered most of our questions in one visit: also the first command of every kind, with its whole body, and the first eight raw reports of each input device.

**Settings that mislead**

- `liveness_timeout_ms` below 10000 has no effect, although the example file says 5000.
- After a failed attempt the program waits `attempt_spacing_ms` = 20 s. The car sees nothing in that time. That is easily mistaken for a dead port.
- `extended_video_config` works only in a paired session, so it does nothing on this truck.

### 7.3 Collecting your own data

- **The last second before a cut matters most.** Normal logs lose it. Write each line with `fsync`.
- **Record together:** supply voltage (`vcgencmd pmic_read_adc EXT5V_V`), `vcgencmd get_throttled`, `/sys/class/udc/*/state`, `/sys/class/usb_role/*/role`, and the controller's real mode. Only voltage *and* real mode together tell "weak
  power" from "switched off".
- **USB traffic:** `sudo modprobe usbmon`, then `tcpdump -i usbmonN -U -s 2048 -w FILE` for the right bus. Limit the file size.
- **Use the time since the kernel started**, not the clock ([P12](#p12-the-clock-is-wrong-after-every-start)).
- **One experiment for each boot.** A power cut then just leads to the next one.
- **These files are private, and so is the normal journal.** At each start `carlinkd` writes the first sentence of every kind in full (`first contact: NMEA sentence`), and that is a **real position**. The journal also has the host name and addresses. Copy single lines by hand, never a whole log. Recordings hold positions, serial numbers, addresses, contacts and names. Never attach them to a public issue. `first-contact-*.log` looks like a harmless text file, but it has the
  hardware addresses and identifiers of the car, and already its *file name* contains one.
- **Two cheap measurements for any vehicle.** (1) *Time to the cut:* write gear, age of the last report and the 5 V value once a second, `fsync` each line, shift to P, wait, press stop. (2) *Marks of a cut:* `journalctl --list-boots`, then look in
  each boot for the two lines of [section 4.9](#49-park-and-the-end-of-a-drive).

### 7.4 For AI agents and researchers

Commands, code map and rules are in [AGENTS.md](../AGENTS.md). The numbers of this truck in one block are in the [reference, section 13](SYNC4-REFERENCE.md#13-all-values-in-one-block). For reading logs:

- Start with the good signs in [7.2](#72-in-the-vehicle). Find the last one that appeared, then look in the matching part of [section 3](#3-each-layer-in-depth).
- "Last line" is not "last event": the journal loses up to 20 s before a cut.
- Before you call an end "the car's fault", look for our own restart in the last lines (`systemctl restart`, `systemd-run`).
- Check for each start which settings were active. The same program ran with and without `view_areas` on one day.
- Never compare wall-clock times across a clock jump. It fooled a check of this guide too: "5 minutes" until the first `updateViewArea` were 3.5 s and a jump of 310 s ([P12](#p12-the-clock-is-wrong-after-every-start)).
- A comment in the code may describe another car. Example: the 3.2 s for one SETUP in `session.rs` come from the research notes. The slowest one measured here is 890 ms.
- Do not turn an ASSUMED cause into a fact. Ask for the measurement that would decide it.

---

## 8. Another Ford

Nothing here is a promise for another vehicle. What to measure, in which order, the way to find its screen values, and the **report template** are in
[SYNC4-RESEARCH.md, section 6](SYNC4-RESEARCH.md#6-measuring-another-ford). What nobody knows yet, with an experiment for each point, is in
[section 3 there](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments). Answers from other vehicles are welcome.

---

## 9. Safety and legal notes

**Safety**

- Test while parked. The driver must not type, read logs or watch video while driving. The program does not stop anyone from doing that, so the driver is responsible.
- Park outside when the engine runs.
- The Pi gets warm. Give it air, and do not leave it loose near the pedals or an airbag.
- Never connect a second 5 V supply to the car's 5 V wire. See [deploy/README.md, section 3](../deploy/README.md#3-first-in-the-truck-the-power-test).
- The project only uses the CarPlay port, and an OBD-II adapter if you add one. It changes nothing in the software of SYNC.
- Writing to a controller through `/dev/mem` can hang the Pi when the address is wrong. Do not copy the address to another board.

**Legal**

- This is an independent hobby project. It is not affiliated with, endorsed by or supported by Apple or Ford. CarPlay, iPhone, AirPlay and Siri are trademarks of Apple Inc. Ford, SYNC and Bronco are trademarks of Ford
  Motor Company. Waze and Google Maps are trademarks of Google LLC.
- The guide describes our own observations of our own vehicle, in our own words. It has no text from Apple or Ford documents and no keys or certificates. Please keep it that way when you add something.
- The Pi shows itself to the car as an iPhone. It is meant for your own vehicle and for research. Do not sell it as an Apple product or as certified. Laws and terms of use differ from place to place, so check yours. This is
  not legal advice.
- Android apps have terms of their own. The [README](../README.md) says what that means for Waze.
