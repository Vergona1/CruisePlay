# SYNC 4 over CarPlay: message reference

Look things up here: requests, messages, fields, state machines, times and samples of good and bad starts. For the story from start to
end, read [SYNC4-GUIDE.md](SYNC4-GUIDE.md) first. Decisions and open experiments are in [SYNC4-RESEARCH.md](SYNC4-RESEARCH.md).

Everything comes from one vehicle ([what was tested](SYNC4-GUIDE.md#1-what-this-is-and-what-it-was-tested-with)). The marks
**SEEN**, **CODE** and **ASSUMED** have the [meaning of the guide](SYNC4-GUIDE.md#how-sure-each-statement-is). In this file SEEN always means "in a
recording from the truck".

Numbers such as `40 51` are hexadecimal. All samples are **made up or anonymized**: identifiers are left out, and times are rounded.

## Contents

1. [USB](#1-usb)
2. [iAP2 link](#2-iap2-link)
3. [iAP2 messages](#3-iap2-messages)
4. [Finding each other on the network](#4-finding-each-other-on-the-network)
5. [CarPlay session: requests](#5-carplay-session-requests)
6. [Commands and who owns what](#6-commands-and-who-owns-what)
7. [Sound](#7-sound)
8. [Video](#8-video)
9. [Input](#9-input)
10. [Vehicle data](#10-vehicle-data)
11. [State machines and time limits](#11-state-machines-and-time-limits)
12. [Samples of starts](#12-samples-of-starts)
13. [All values in one block](#13-all-values-in-one-block)

---

## 1. USB

### 1.1 Requests from the car while the Pi is the device

"bm" is `bmRequestType`. Code: `classify` in [ep0.rs](../crates/carlink-usb/src/ep0.rs).

| bm, request | Name | Condition | Our answer | Mark |
|---|---|---|---|---|
| `C0 53` | Capability | length 4 | `01 00 00 00` | SEEN |
| `40 51` | Role switch | value 1 | marker to the card, ACK, switch | SEEN |
| `40 51` | The same | value 0 | ACK, stay a device (`role_switch_on_any_value` changes that) | CODE |
| `40 40` | Power offer | | ACK | CODE |
| `81 06`, value `2200` | HID report descriptor | the car asks for 208 bytes | 208 bytes | SEEN |
| `81 06`, value `2100` | HID descriptor | | 9 bytes | CODE |
| `21 0A` | HID SET_IDLE | | ACK | CODE |
| `21 09` | HID SET_REPORT | value `020E`, 10 bytes | read, ACK, log. The content is **not** answered | SEEN |
| `A1 01` | HID GET_REPORT | | zeros | CODE |
| `C0 45` | usbmux mode | | `03 03 03 00` | CODE |
| `C0 52`, `C0 33`, `40 33` | Other probes (usbmux, Android accessory) | | STALL | CODE |
| other IN | | | STALL | CODE |
| other vendor OUT | | | STALL (`unknown_vendor_out`) | CODE |
| other class or standard OUT | | | ACK | CODE |

### 1.2 The HID message of a slow start

Output report 14, sent once a second, exactly ten times after each presenting of the phone, then nothing more (SEEN):

```text
0E                      report id
00                      link byte
FF 55 02 00 EE 10       the iAP2 detect bytes
00 00                   padding
```

One such start, counted from the moment when the car switched the configuration on: `C0 53` after 4 ms, the HID report descriptor after 333 ms, the
first SET_REPORT after 337 ms, then one every 1000 ms.

So the car offers iAP2 **over HID**. Our program does not take that offer. Report ids and sizes (data bytes without the id) that our descriptor names:

| Direction | Ids | Sizes in order |
|---|---|---|
| Phone to car | 1 to 12 | 5, 9, 13, 17, 25, 49, 95, 193, 257, 385, 513, 767 |
| Car to phone | 13 to 21 | 5, 9, 13, 17, 25, 49, 95, 193, 255 |

Probably the smallest report that fits is used (ASSUMED).

### 1.3 What the Pi shows

Code: [descriptors.rs](../crates/carlink-usb/src/descriptors.rs). Which configuration holds what is in
[the guide](SYNC4-GUIDE.md#32-the-pi-as-a-phone-usb-device).

| Function | Class | Endpoints |
|---|---|---|
| PTP | `06/01/01` | bulk OUT, bulk IN, interrupt IN |
| usbmux | `FF/FE/02` | bulk pair |
| HID | `03/00/00` | interrupt IN, 64 bytes |
| Ethernet | `FF/FD/01` | setting 0: none. Setting 1: bulk pair |
| Audio | from the kernel's `f_uac1` | isochronous IN |

USB 2.00, release `0x1001`, attributes `0xC0`, 500 mA, bulk packets of 512 bytes.

### 1.4 Requests from the Pi while it is the host

SEEN, in this order. The index is the control interface. Limit 250 ms each. A failure is logged and a default is used. Code:
[host.rs](../crates/carlink-usb/src/host.rs), [ncm.rs](../crates/carlink-usb/src/ncm.rs).

| bm, request | Name | Value |
|---|---|---|
| `A1 80` | Read the block parameters | 28 bytes from the car: 16-bit blocks, 16384 bytes at most, alignment 4 |
| `21 86` | Set our input size | 12288 as a 32-bit little-endian number |
| wait 220 ms | | from another car; whether SYNC needs it is unknown |
| standard | Interface 2 to setting 1 | |
| `21 43` | Packet filter | value `000F` |

Blocks have an `NCMH` header and an `NCM0` table. We put at most 40 frames of 14 to 1518 bytes into one block and send at most 15224 bytes in one (CODE).

---

## 2. iAP2 link

### 2.1 Packet

All numbers are big-endian. Code: [packet.rs](../crates/carlink-iap2/src/packet.rs).

| Byte | Field |
|---|---|
| 0, 1 | `FF 5A` |
| 2, 3 | Whole length, with header and checksums |
| 4 | Control: `80` SYN, `40` ACK, `20` EAK (names missing packets), `10` RST, `08` sleep |
| 5 | Number of this packet |
| 6 | Last number received in order |
| 7 | Session: 0 for the link itself, otherwise an id from the SYN |
| 8 | Header checksum: all header bytes add up to 0 (mod 256) |
| 9 ... | Content, then a checksum byte of its own. A packet without content is 9 bytes long |

SYNC 4 names three sessions (SEEN): 1 control (version 2), 2 file transfer (version 1), 3 external accessory (version 1). Only control was used.

### 2.2 Content of the SYN

Version u8, open packets u8, packet size u16, repeat time u16 (ms), ACK collect time u16 (ms), repeats u8, ACK after n packets u8. Then 3 bytes for each session: id,
type (0 control, 1 file, 2 accessory), version.

| Parameter | SYNC 4 (SEEN) | We advertise | We use when sending (CODE) |
|---|---|---|---|
| Version | 1 | 1 | |
| Packets without an answer | 16 | 127 | 5 at most |
| Packet size | 4096 | 65535 | 4096, so 4086 bytes of content |
| Repeat after | 2000 ms | the car's value | 2000 ms |
| Collect ACKs for | 200 ms | the car's value | not used: we ACK at once |
| Repeats | 30 | the car's value | 30 |
| ACK after n packets | 1 | the car's value | |

Take the car's values from its SYN. Another car in the research notes uses very different ones. The limits of our sender are under `[iap2.link]`.

### 2.3 Samples

The numbers are made up, the checksums are right:

```text
ACK only:             FF 5A 00 09 40 01 10 00 4D
"Who are you", 1D00:  FF 5A 00 10 40 01 10 01 45   40 40 00 06 1D 00   5D
```

---

## 3. iAP2 messages

### 3.1 Shape

`40 40`, total length u16, message id u16, then fields. A field is length u16 (its own 4 header bytes included), id u16, data. Types: **flag** (no data, being there means yes), bool and u8,
u16, u32, u64, i16, text (UTF-8 with a closing zero), list of u16, group (fields inside a field). Code: [csm.rs](../crates/carlink-iap2/src/csm.rs), which also has the names.

**Send only what the car accepts.** Its lists are in `1D01`: field 6 has the 27 ids that it sends, field 7 the 28 ids that it accepts. Our code holds back everything
else, except `1Dxx` and `AAxx`.

### 3.2 What SYNC 4 lists (SEEN)

| Topic | From the car | To the car |
|---|---|---|
| Position | `FFFB` | `FFFA`, `FFFC` |
| Vehicle status | `A101` | `A100`, `A102` |
| Power | `AE00`, `AE02`, `AE03` | `AE01` |
| Now playing | `5000`, `5002` | `5001` |
| Calls | `4154`, `4156`, `4157`, `4159` to `415C`, `4160` | `4155`, `4158` |
| Recent calls and favourites | `4170`, `4172` | `4171` |
| Turns on the car's displays | `5200`, `5203` | `5201`, `5202` |
| Sessions of accessory apps, start of an app | `EA02` (start an app), `EA03` | `EA00`, `EA01` (session begins, ends) |
| Device name, language, time and so on | | `4E09` to `4E0E` |
| Wi-Fi | `5703` | `5702` |
| Proof of the car | `AA01`, `AA03`, `AA06` | `AA00`, `AA02`, `AA04`, `AA05` |
| Not decoded | `00B1`, `00B3` | `00B0`, `00B2`, `00B4`, `FFF0` |

`4300` and `4301`, iAP2's own messages for starting CarPlay, are not in the list.

### 3.3 Messages from the car

"Flags" means that every listed field is an empty flag: "I want this". Code: [identification.rs](../crates/carlink-iap2/src/identification.rs),
[features.rs](../crates/carlink-iap2/src/features.rs), [session.rs](../crates/carlink-iap2/src/session.rs).

**Seen on SYNC 4**

| Id | Name | Fields | Our answer |
|---|---|---|---|
| `1D01` | Identification | next table | `1D02` |
| `AA01` | Certificate | 0 data, 908 bytes | `AA02` |
| `AA03` | Signature | 0 data, 128 bytes | `AA05`. **Not checked** |
| `AE00` | Wants power news | flags 0, 1, 6 | three `AE01` |
| `AE03` | Power source | 0 u16 mA, 1 u8 | none |
| `5000` | Wants now playing | 0 group of 7 fields {1, 4, 6, 12, 16, 18, 26}, 1 group of 8 {0, 1, 2, 3, 5, 6, 7, 16} | `5001` |
| `4154` | Wants call state | flags 0 to 4, 6 to 12 | `4155` |
| `4157` | Wants phone state | flags 0, 1, 2, 4 to 17 | `4158` |
| `4170` | Wants lists | 1 group, 3 u16, 4 u8, 6 group, 8 u16 | `4171`, "none" |
| `5200` | Wants turns | 0 u16 display, twice. Flags 1, 2, 5 | nothing before the first route, then `5202` and `5201` ([section 3.5](#35-turns-on-the-cars-own-displays)). SEEN: asked for the displays 2 and 1 |
| `A101` | Vehicle status | [section 10.1](#101-vehicle-status) | none |
| `FFFB` | Position | 0 text, one or more sentences | none |

Fields of `1D01`:

| Field | Content |
|---|---|
| 0 to 5 | Name, model, maker, serial number, firmware, hardware (texts) |
| 6, 7 | Ids it sends, ids it accepts (lists of u16) |
| 8, 9 | u8 kind of power, u16 most current in mA |
| 10 | One group for each app name, many |
| 12 | Language |
| 16 | USB host part: 2 iAP2 flag, 3 u8 CarPlay interface, 4 CarPlay flag |
| 20 | Vehicle: 2 u8 engine (0 petrol, 1 diesel, 2 electric, 3 gas), 6 name |
| 21 | Flags of the vehicle status fields it can send |
| 22 | Flags 17 to 23 of the position sentences it can send |
| 30 | One group for each display for turns ([section 3.5](#35-turns-on-the-cars-own-displays)) |
| 11, 13 (twice), 17, 24, 34 | Also there, not decoded by our code. 11, 13 and 34 are texts, 17 and 24 are groups |

**Only in our code, never seen here**

| Id | Name | Fields | We do |
|---|---|---|---|
| `AA10`, `AA12`, `AA14`, `AA15` | The phone shall prove itself | | log a warning, no answer |
| `4301` | Start CarPlay | 0 group {0 text address}, 2 u32 port, 3 device id, 4 public key, 5 version, 8 bool | connect |
| `415A` | Dial | 0 u8: 0 number, 1 voicemail, 2 redial. 1 text number | done |
| `415B`, `415C` | Accept, end | 0 u8: accept 1 also ends the current call, end 1 ends all | done |
| `415D`, `415E` | Swap, merge | | done |
| `415F`, `4160` | Hold, mute | 0 bool | done |
| `4161` | Key tone | 0 u8: 0 to 9, 10 star, 11 hash | done |
| `5003` | Seek | 0 u32 ms | done |
| `6800`, `6802`, `6803` | HID over iAP2: start, report, stop | 0 u16 part, 4 descriptor or 1 report | decoded as in [section 9](#9-input) |
| `4E03`, `4C00`, `4C03`, `5700`, `DA00` | Other subscriptions | | short fixed answer |

`4156`, `4159`, `4172`, `5002`, `AE02` and `A102` are the "stop" partners. Unknown ids are logged once each.

### 3.4 Messages from the Pi

After `AA05` we send, in this order: `4E0C`, `4E0A`, `4E09`, `4E0E`, `FFFA`, `A100`.

| Id | Name | Fields | Mark |
|---|---|---|---|
| `1D00`, `1D02`, `AA00`, `AA05` | Who are you, accepted, certificate please, done | none | SEEN |
| `AA02` | Question | 0: 20 random bytes | SEEN |
| `4E0C` | Our id | 0 text, a UUID | SEEN |
| `4E0A` | Language | 0 text, the car's own | SEEN |
| `4E09` | Name | 0 text | SEEN |
| `4E0E` | Transport ids | 1 text, USB id. 0 (Bluetooth address) is off | SEEN |
| `4E0B` | Time | 0 u64 Unix seconds, 1 i16 zone in minutes, 2 i8 summer time in minutes. Off | CODE |
| `FFFA` | Position please | flags: 1 GPGGA, 2 GPRMC, 3 GPGSV, 4 PASCD, 5 PAGCD, 6 PAACD, 7 GPHDT. We ask for what the car offers: **1, 2, 4** | SEEN |
| `A100` | Vehicle status please | flags. The car offers **3, 4, 6** | SEEN |
| `AE01` | Power | one field for each message: 0 u16 1000 mA, 1 bool, 4 bool, 5 u8, 6 u16 battery (a fixed 98) | 0, 1, 6 SEEN |
| `5001` | Now playing | 0 media {1 title, 4 u32 length ms, 6 album, 12 artist}. 1 player {0 u8: 0 stopped, 1 playing, 2 paused; 1 u32 position ms; 7 name and 16 bundle id of the app; 12 u16 speed 100, not asked for}. First an empty state, then what was asked, every 500 ms at most | SEEN. Another player tells everything again, also the same song; no artist, album, length or app goes out as empty or 0: CODE. The app is named for Spotify and YouTube, not for the phone: CODE. **The car does not count the position on by itself**: its display stood still at the last one it got: SEEN. So the position goes out alone for every second that is played: CODE. That the car keeps what is left out: ASSUMED |
| `4155` | Call | 0 number, 1 name, 2 u8: 0 ended, 1 dialing, 2 ringing, 3 connecting, 4 active, 5 held. 3 u8: 1 in, 2 out. 4 text call id | "no call" SEEN |
| `4158` | Phone state | 0 u8 signal, 1 u8 network, 4 text carrier, 5 and 6 bool, 10 u8 number of calls. All but 10 are fixed values | SEEN |
| `4171` | Lists | 0 bool, 2 u16 0 | SEEN |
| `1D03` | Identification refused | 6 and 7: ids that we do not want. Only for a car that lists `4301` | CODE |
| `4300` | CarPlay is available | 0 group {0 bool, 1 text USB id} | CODE |
| `5701` | Wi-Fi refused | 0 u8 2 | CODE |

### 3.5 Turns on the car's own displays

On by default. Code: [guidance.rs](../crates/carlink-iap2/src/guidance.rs) for the messages, [directions.rs](../crates/carlinkd/src/directions.rs) for when they may go out.

| What is known | Mark |
|---|---|
| SYNC 4 asks for turns at every start, for the displays 2 and 1 | SEEN |
| It accepted our first turns, and the session ran on | SEEN once |
| The cluster draws them | **open.** Nobody has looked: [E11](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments) |
| The cluster hides its own speed limit sign for them | **open.** The driver missed the sign for a while after a destination had been sent. It came back by itself, and turns were off by then. That is no proof: [E24](SYNC4-RESEARCH.md#3-known-unknowns-and-experiments) |

What each message holds is CODE, except where it says SEEN.

- **Display**, a group in field 30 of `1D01`: 0 u16 id, longest texts in bytes for 2 road, 3 destination, 4 road of a turn, and 6 most turns.
- **`5201` overview**: 0 display, 1 u8 state (0 none, 1 active, 2 arrived, 3 loading, 4 locating, 5 new route), 3 road, 4 destination, 5 u64 arrival, 6 u64 seconds
  left, 7 u32 metres left with 8 text and 9 unit, 10 u32 metres to the turn with 11 text and 12 unit, 13 list of turn numbers, 14 u16 count, 19 name of the app, 20 bool.
- **`5202` one turn**: 0 display, 1 u16 number, 3 u8 kind, 4 road, 5 u32 metres, 6 text, 7 unit.
- **Kinds**: 0 unknown, 1 left, 2 right, 4 U-turn, 5 straight, 6 roundabout, 12 arrive, 22 and 23 exit left and right, 28 to 46 roundabout exit 1 to 19, 47 and 48 sharp left and
  right, 49 and 50 slight left and right. **Units**: 0 km, 1 miles, 2 m, 4 feet.
- We send new turns first, then the overview, once a second at most and ten turns at most. 13 holds only the turn to show now. 14 is one more than the
  highest number so far, because an open source receiver, [LIVI](https://github.com/f-io/LIVI), drops every turn from the count on and every turn
  before the first in the list. It does so at each message, so a count that grows goes out alone before the new `5202`. Whether SYNC 4 does the same is ASSUMED.
- **19 and 20** go out only when the car set flag 1 or 2 in `5200` (SEEN: it sets 1, 2 and 5). We have nothing for 5, the charge of an electric car.
- **State 0** takes a route off the displays: at once when the app stops telling it, 5 s after the last telling, and 10 s after "arrived".
- One message at a time, and only while nothing else waits or is unacknowledged. All other messages go first.

**What the log says** (no roads, no places). In this order: `the car's own displays ask for turns`, `the first turns go to the car's own displays`,
`the car acknowledged the first turns`, and after 30 s `the car took the turns for its displays, and CarPlay still runs`. The last two mean that the messages did no
harm, not that a display drew them: look at the cluster. `want no more turns` soon after the first ones means that the car gave up on them.
`a route runs, but turns for the car's displays are switched off in the settings` stands there in place of the first turns when `iap2.guidance` is off, also when that
was stored long ago in `<data_dir>/settings.json`: the switch is under Vehicle in the settings, and works at once.

---

## 4. Finding each other on the network

Code: [discovery.rs](../crates/carlink-airplay/src/discovery.rs).

**The car's record (SEEN).** Name `carplay`, service `_airplay._tcp`, port 7000. TXT keys: `deviceid`, `pi`, `features`, `flags`, `model`, `srcvers=450.14.3`.
`features=0x4040280,0x61` has the **low** half first. As one number it is `0x6104040280`: bits 7, 9, 18, 26, 32, 37 and 38. Our code uses bit 37 (the car starts the session) and
knows bit 38 (pairing). The others are not decoded.

**Our announcement.** One mDNS answer with SRV and TXT for `<name>._carplay-ctrl._tcp.local`, AAAA, the pointers for the service, and `_device-info`. TXT `id` is our
device id, the same as `deviceID` in the first SETUP. `srcvers` is our version. Lifetime 4500 s.

| Timer (CODE) | Value |
|---|---|
| Wait for the link-local address | 10 s, checked every 100 ms |
| Announcements | the first ones 250 ms apart, then every 1.5 s |
| Question for `_airplay._tcp` | with each announcement until the port is known |
| Ping to all nodes `ff02::1` | with every second announcement until the car's address is known |
| Own attempt without an invite | 3 s after iAP2 is ready |

**The invite (SEEN).** The car connects to our announced port:

```text
GET /ctrl-int/1/connect HTTP/1.1
Host: ...
User-Agent: AirPlay/450.14.3
AirPlay-Receiver-Device-ID: <the car's device id, written as one decimal number>
```

We answer `HTTP/1.1 200 OK` and an empty line, then close. A wrong path or a missing id gets 404.

**What starts our connection**, first match wins (CODE): iAP2 `4301`; an invite when address and port are known; a record that says that the car does not start by itself (once); 3 s without
any of these. The log names it: `source=Iap2Hint`, `Invite`, `SelfInvite` or `LegacyFallback`.

---

## 5. CarPlay session: requests

### 5.1 Form

- `METHOD /path RTSP/1.0`, then `CSeq` (from 1), `User-Agent`, and with a body `Content-Type: application/x-apple-binary-plist` and `Content-Length`.
- The car's answers carry `Server: AirTunes/450.14.3` and `CSeq` (SEEN).
- **Commands from the car on the event connection have no `CSeq`** (SEEN). Do not insist on it. Our answer then has none either.
- Our limits: 16 KiB of header, 1 MiB of body (CODE).

### 5.2 `SETUP /setup` (SEEN)

| We send | Content |
|---|---|
| `deviceID`, `macAddress`, `name`, `model`, `osName`, `osVersion`, `osBuildVersion`, `sourceVersion`, `sessionUUID`, `sessionCorrelationUUID` | texts |
| `timingPort` | our UDP port for clock questions |
| `statsCollectionEnabled`, `updateSessionRequest`, `keepAliveLowPower`, `isScreenMirroringSession` | bools, the last one false |
| `features` | a list, empty or with `viewAreas` |
| `et` | 1: without pairing |

The car answers with `eventPort` (TCP), `keepAlivePort` (UDP), `timingPort` (UDP) and `enabledFeatures`. The ports are near 65535 and go **down** with each session. Never write
them into code. The event port and the timing port can have the same number, one is TCP and one is UDP.

### 5.3 `GET /info` (SEEN)

| Key | SYNC 4 |
|---|---|
| `OSInfo` | `QNX 7.0.4 armv7` |
| `name`, `manufacturer`, `model`, `sourceVersion` | `CarPlay`, the maker, the vehicle's name, `450.14.3` |
| `deviceID`, `pi`, `bluetoothIDs` | **private**, never publish them |
| `displays[]` | `type` 110, `uuid`, `widthPixels`, `heightPixels`, `widthPhysical`, `heightPhysical` (mm), `maxFPS` 30, `features` 8, `primaryInputDevice` 1, and `ui...` and `mapAppearance...` with the value 1 |
| in the wide layout also | `viewAreas[]` with a corner and a size each, `initialViewArea`, `adjacentViewAreas` |
| `hidDevices[]` | `name`, `uuid` ("0", "1", "2"), `displayUUID`, `hidDescriptor`, product 1 to 3, `hidCountryCode` 0 |
| `audioFormats[]`, `audioLatencies[]` | [section 7.1](#71-what-sync-4-offers). Latency 16 ms in, 30 ms out |
| `modes` | [section 6.3](#63-who-owns-what-at-the-start) |
| `buttonInfo[]` | one entry: `buttonLocation` 0, `buttonPressDuration` 1, `buttonType` 0. Meaning unknown |
| `nightMode` | bool. See [the guide](SYNC4-GUIDE.md#39-finding-each-other-and-the-carplay-session) |
| `rightHandDrive`, `oemIconVisible` | "0" and "0", as **texts** |
| `keepAliveLowPower`, `keepAliveSendStatsAsBody` | true. The second one decides the sign of life in [section 8](#8-video) |
| `statusFlags`, `features`, `extendedFeatures` | 4, the same number as in the mDNS record, `vocoderInfo` |

Only one display is listed. This truck offers no CarPlay picture in the instrument cluster.

### 5.4 Streams

| Request | We send | The car answers |
|---|---|---|
| `SETUP /`, screen (SEEN) | `streams[{type 110, streamConnectionID, latencyMs 25, uuid of the display}]` | `streams[{type 110, dataPort}]` |
| `SETUP /`, sound (SEEN) | `type` 100 or 101, `streamConnectionID` (0 without pairing), `audioFormat` (one bit set), `audioType`, `audioLatencyMs` 50, `input` (microphone), `controlPort`, `dataPort` (with microphone: where the car sends it), `supportsRTPPacketRedundancy` false, `supportsHighAccuracyTimestamps` true | `type`, `streamConnectionID`, `dataPort`. **No `controlPort`**, so there is no RTCP |
| `TEARDOWN /`, one stream (SEEN) | `streams[{type}]` | 200, about 50 ms |
| `TEARDOWN /`, all (CODE) | no body. Before it: every stream, and `modesChanged` with everything to the car. 500 ms in all | never seen in the truck |
| `POST /pair-setup`, `/pair-verify` (CODE) | for cars that ask for pairing | never used here |

### 5.5 `POST /feedback` (SEEN)

No body, every second, one at a time. The **answer has a body** with the clock of the car's sound:

```text
{ streams: [ { type: 100, sr: 48000.0 } ] }                       before the first sound
{ streams: [ { type: 100, sr: 48000.15, sampleTime: <samples played>, timestamp: <32.32 fixed point>,
               timestampRawNs: <ns>, streamConnectionID: <id> } ] }
```

`sampleTime` starts at 0 with each stream and grows by about 48000 a second. `sr` is the rate that the car measures. That could be used against drifting sound. Our code only notes that an answer came.

### 5.6 Clock questions (SEEN)

The car asks our timing port over UDP: 32 bytes, **big-endian**.

| Bytes | Question | Answer |
|---|---|---|
| 0 to 3 | `80 D2 00 07` | `80 D3 00 07` |
| 8 to 15 | 0 | bytes 24 to 31 of the question |
| 16 to 23 | 0 | time received |
| 24 to 31 | the car's time | time sent |

A time is 32 bits of seconds and 32 bits of fraction. A counter that runs evenly is enough, it need not be the real time. So the Pi's wrong clock does no harm here.

---

## 6. Commands and who owns what

### 6.1 Commands from the car

`POST /command` on the event connection. We answer **before** we do the work. Unknown types get 200, an empty or broken body gets 400. Code:
[channel.rs](../crates/carlink-airplay/src/channel.rs).

| `type` | Fields | Mark |
|---|---|---|
| `updateViewArea` | `params`: `viewAreaIndex`, `uuid`, `adjacentViewAreas`, `animationDurationMillis` 1500 | SEEN |
| `changeModes` | `params`: `reasonStr` (always empty here), `resources[]` {`resourceID`, `transferType`, ...}, `appStates[]` {`appStateID`, `state` or `speechMode`}. The answer has a body: `status` 0 and `params` as in `modesChanged` | SEEN |
| `requestSiri` | `params.siriAction` 1, 2 or 3 | SEEN |
| `requestUI` | `params.url`, empty | SEEN |
| `hidSendReport` | `uuid` and `hidReport` **directly beside `type`**, not in `params` | touch SEEN at work, exact form from the CODE |
| `forceKeyFrame`, `setNightMode` {`nightMode`}, `setLimitedUI` {`limitedUI`} | | CODE, never seen. `setLimitedUI` is only logged and limits nothing |

Of 15 `changeModes` on one day, ten left the screen with the car, one left the sound with it, and four neither (SEEN).

### 6.2 Commands from the Pi

| `type` | `params` | Note |
|---|---|---|
| `requestViewArea` | `uuid`, `viewAreaIndex` | 200 only means "accepted". The change comes as `updateViewArea`. We wait 2 s |
| `modesChanged` | see below | after the start, at each change of ours, and after every `changeModes` |

```text
{ type: "modesChanged", params: {
    resources: [ {resourceID 1, entity 1, permanentEntity 1}, {resourceID 2, entity 1, permanentEntity 1} ],
    appStates: [ {appStateID 2, entity 0}, {appStateID 3, entity 0}, {appStateID 1, entity 0, speechMode -1} ] } }
```

| Number | Meaning |
|---|---|
| `resourceID` | 1 screen, 2 main sound |
| `entity`, `permanentEntity` | 0 nobody, **1 phone, 2 car**. `entity` owns it now, `permanentEntity` in the long run |
| `appStateID` | 1 speech, 2 phone call, 3 turn-by-turn |
| `speechMode` | -1 none, 1 speaking, 2 listening |
| `transferType` | 1 take, 2 give back, 3 borrow, 4 end of borrowing: back to the permanent owner |

**The double message at the start.** We first send `2, 2` for the screen and then `1, 1`. We do so only when `/info` lists resource 1 with `transferType` 1 and `takeConstraint` 100, as
SYNC 4 does. Otherwise one plain message goes out (CODE).

**A voice turn (SEEN):** TEARDOWN 100, `modesChanged` (sound to phone, speech 1, mode 2), SETUP `speechRecognition`, mode 1 while the answer plays, TEARDOWN, `modesChanged` (speech 0, mode
-1), SETUP `media`. A call does the same with app state 2.

### 6.3 Who owns what at the start

`/info.modes` has `appStates` (with `state` in place of `entity`), `resources` with limits, and `initialPermanentEntity`. Two forms were seen for the sound:

| Sessions | Permanent owner of the sound | `takeConstraint` |
|---|---|---|
| one | the **car** | 500 |
| two | the phone | 100 |

In the first one the car was probably playing something itself (ASSUMED). Our `modesChanged` claimed the sound anyway, the car answered 200, and the music stream was open 0.57 s later (SEEN).

**A gap of ours:** the code never reads `initialPermanentEntity`. So it may end the car's radio at the start.

---

## 7. Sound

### 7.1 What SYNC 4 offers

`audioFormat` is a bit mask. Bits for plain PCM, mono/stereo: 2/3 = 8 kHz, 4/5 = 16, 6/7 = 24, 8/9 = 32, 10/11 = 44.1, 14/15 = 48. All SEEN:

| Stream, `audioType` | To the car | From the microphone | Bits not decoded |
|---|---|---|---|
| 100 `media` | 48 kHz stereo | | |
| 100 `telephony` | 16, 24, 32 kHz mono | the same | 26, 27 |
| 100 `speechRecognition` | **24 kHz mono only** | the same | 27 |
| 100 `default` | 16, 24 kHz mono | the same | 26, 27 |
| 100 `alert` | 48 kHz stereo | | 25, 32 |
| 100 `compatibility` | 8, 16, 24 kHz mono, 48 kHz stereo | 8, 16, 24 kHz mono | |
| 101 `default` | 48 kHz stereo | | 25, 32 |
| 101 `compatibility` | 48 kHz stereo | | |
| 102 `media` | no PCM | | 23. We do not support this stream |

For speech, take a bit that is set in **both** directions. Which formats we use is in [the guide](SYNC4-GUIDE.md#44-sound).

### 7.2 Packets (SEEN)

Byte 0 is `80`, byte 1 the stream type (`64` = 100, `65` = 101), 2 and 3 the packet number, 4 to 7 the time in samples, 8 to 11 zero. Then samples, 16 bit, big-endian. Music:
1420 bytes every 7.33 ms, and the time grows by 352. We send silence when there is nothing to play (CODE).

---

## 8. Video

Every packet has a header of 128 bytes, **little-endian** (the clock packets are big-endian). Code: [screen.rs](../crates/carlink-airplay/src/screen.rs).

| Bytes | Content |
|---|---|
| 0 to 3 | Size of what follows |
| 4 | Kind: 0 picture, 1 video header, 2 sign of life without body, 5 sign of life with body |
| 5 | 0 |
| 6 | `04` on kinds 0 and 1 (SEEN). The flag means "encrypted body", but only kind 0 really is: see below |
| 8 to 15 | Time of the picture, the clock of section 5.6. 0 on other kinds |
| 16 to 47 | Kind 1: sizes as 32-bit floats, below |
| 124 to 127 | Kind 5: size of the body as a float |

- **Kind 1** carries the H.264 parameters as an `avcC` block. **Kind 0** carries NAL units with 4-byte big-endian lengths, 4 MiB at most.
- **Kind 5**, every second (SEEN): a property list with `txUsageAvg`, `encoderCurrentFPS`, `sentFramesAvg`, `queuedFramesAvg` and `lossAvg`. We choose it because `/info` has
  `keepAliveSendStatsAsBody`.
- **The bodies of kind 0 are not sent plainly.** They go through an encryption step first, also without pairing. All headers and the bodies of kinds 1 and 5 stay readable (CODE, accepted by the truck). The code is in [screen.rs](../crates/carlink-airplay/src/screen.rs).
- When our queue is full, pictures are dropped until the next IDR, and one IDR is asked for (CODE).

**Bytes 16 to 47 as test vectors (SEEN).** They hold only sizes:

| Bytes | Meaning | Wide area | Small area of the wide layout | Without areas |
|---|---|---|---|---|
| 16 to 23 | Encoded size | 1920, 886 | 1920, 886 | 1334, 882 |
| 24 to 31 | zero | 0, 0 | 0, 0 | 0, 0 |
| 32 to 39 | Corner of the visible area | 0, 2 | 0, 2 | 0, 0 |
| 40 to 47 | Size of the visible area | 1920, 882 | 1334, 882 | 0, 0 |

```text
wide area:   0000f044 00805d44  00000000 00000000  00000000 00000040  0000f044 00805c44
small area:  0000f044 00805d44  00000000 00000000  00000000 00000040  00c0a644 00805c44
no areas:    00c0a644 00805c44  00000000 00000000  00000000 00000000  00000000 00000000
```

---

## 9. Input

The descriptors are SEEN. Of the two button devices no report was ever recorded, but we hardly looked: normal logs never write reports, and only the first-contact file keeps the first
eight of each device. No device uses report ids.

| Device | Bytes | Layout |
|---|---|---|
| Single-Touch | 5 | bit 0: finger down (usage `0D/33`, **not** the common Tip Switch `0D/42`). Bytes 1 and 2 X, 3 and 4 Y, little-endian, 0 to 32767 |
| PlaybackButtons | 1 | bit 0 play, 1 pause, 2 play/pause, 3 next, 4 previous |
| TelButtons | 1 | bit 0: one key, usage `0B/21` ("flash"). Our code sees it and does nothing with it |

A decoder that only knows Tip Switch sees no touch at all. There is no home, back, voice or rotary device: the voice button comes only as `requestSiri`. Made-up sample, a finger in the
middle that is lifted then: `01 00 40 00 40`, `00 00 40 00 40`. How to convert it: [the guide](SYNC4-GUIDE.md#43-touch-and-buttons). Code: [hid.rs](../crates/carlink-airplay/src/hid.rs).

---

## 10. Vehicle data

### 10.1 Vehicle status

| Field in `A100` and `A101` | Content | Form | SYNC 4 (SEEN) |
|---|---|---|---|
| 3 | Range | u16 | yes, probably km |
| 4 | Outside temperature | i16 | yes, also below zero |
| 5 | Inside temperature | i16 | not offered |
| 6 | Range warning | bool | offered, but **often missing** |
| 9 to 20 | Others, such as range by kind of fuel, and seats | | not offered |

- The first `A101` has every field that the car can tell at that moment. Later ones come **only when a value changes**, with only that field. Between two there can be 50 s or many
  minutes. Silence is no fault: keep the last value.
- Field 6 was there while the range was low (47 to 56) and missing at about 200 and over 500. Read "missing" as "no warning known". Twice it said false while the range was still low, once
  only for 2 s. Do not build an alarm on that change alone.
- The range can also go up by single units while driving.
- We drop range `FFFF`, temperature `7FFF` and implausible values (CODE).

Units: [guide, section 3.8](SYNC4-GUIDE.md#38-reading-the-car-position-speed-gear-range).

### 10.2 `PASCD`, measured on 53 sentences (SEEN)

| Property | Result |
|---|---|
| Time between two sentences | 0.56 to 0.63 s, mostly 0.60 |
| Time offsets | always 0.0 to 0.9 s in steps of 0.1 |
| Filled slots while moving (14 sentences) | six in 12, five in one, four in one |
| All slots zero | 39 sentences. Most of them have gear D: a stop, foot on the brake. **Zero does not mean P** |
| Sensor type, field 4 | always `C`, always 0 |
| Negative speed | never. Gear R was never recorded, so the sign in reverse is open |
| Time field | the same second as `GPRMC` |

**How the unit was found.** The slots were compared with the speed in `GPRMC` (knots times 0.514) at the same time. The middle ratio was 0.99, from only ten pairs. So they are metres per second.

A whole made-up drive of 30 s with checksums is in [samples/made-up-drive.txt](samples/made-up-drive.txt): its place is 0 north, 0 east, in the open sea. One made-up sentence, moving in D, checksum left out. The right speed is 10.350 m/s, the last slot says 0:

```text
$PASCD,43200.000,C,D,0,10,0.0,10.100,0.1,10.150,0.2,10.200,0.3,10.250,0.4,10.300,0.5,10.350,0.6,0.000,0.7,0.000,0.8,0.000,0.9,0.000*hh
```

### 10.3 The other sentences (SEEN)

- `GPGGA`: quality 1 every time, 29 to 32 satellites and an accuracy value of 0.5 to 0.7. Such even numbers say little about the real quality. No tunnel was recorded.
- `GPRMC` has the date. The other two have only the time of day, so watch midnight.
- There is no `GPHDT`. The direction comes only from the course in `GPRMC`, which is noise at low speed.

---

## 11. State machines and time limits

All CODE unless marked. Defaults are in [link.rs](../crates/carlink-core/src/config/link.rs).

### 11.1 USB

| State | Leaves when | Time |
|---|---|---|
| Wait for the controller | it appears | 10 s, then a failed attempt |
| Presented | the car configures us | no limit |
| Configured | `40 51` with value 1 | 3 s after the last of the ten HID questions, so about 12 s after the start of this state; from the ninth time on at least 30 s. Without questions 45 s, later 60 s. Then 1 s unplugged, and present again |
| Role switch | host mode is reported | ACK, teardown (the role flips 10 ms after the ACK at the earliest), then up to 500 ms for the mode, looked at every 2 ms. Only on the way back to device: 150 ms more in which the pull-up is held off |
| Host, no car | the car's interfaces appear | 20 s, looked at every 25 ms |
| Host running | pipe error or car gone | presence looked at every 500 ms |
| Claim again | the same interfaces are back | three times at most, 1.5 s each. The iAP2 link starts from zero |
| Pause after a failure | | 20 s (`attempt_spacing_ms`). **The car sees nothing in that time.** Do not take it for a dead port |

- A bus reset or suspend is not an error. A failed bulk transfer is repeated 5 times, 200 ms apart.
- When the car takes `40 51` back before our ACK, we stay a device and wait on.
- After three starts in a row that ended at the role switch the program waits 5 s first.
- The car's USB ID is stored in `known_cars`, and two kernel quirks are set for it from then on (full-length read of text descriptors, no link power saving). They come from another car. The first
  start in the truck ran without them and worked, so SYNC 4 probably does not need them (ASSUMED).

### 11.2 iAP2 link

The quick way through is SEEN. Everything about repeats was never needed.

| State | Event | Action |
|---|---|---|
| Any | `FF 55 02 00 EE 10` | send the same six bytes back |
| Detecting | SYN | SYN+ACK: the car's content with our window and size, our number 0 |
| Wait for the last ACK | nothing | repeat after the car's repeat time |
| Wait for the last ACK | the same SYN again | the same answer, not counted |
| Wait for the last ACK | a SYN with other values | a new answer. Down after more than 10 such rounds |
| Wait for the last ACK | ACK | open |
| Open | data in order | deliver, ACK at once |
| Open | data out of order | keep up to 32 packets |
| Open | no ACK for 2000 ms | repeat, up to 30 times |
| Open | EAK | repeat everything open. With nothing open: down |
| Open | nothing from the car for 62 s while something is open | down |
| Open | new SYN | start the link and the identification again |
| Detecting | RST, sleep or data before the first SYN | ignored |
| Any after the first SYN | RST, sleep | down |
| Any | a write that hangs for 5 s | down |

The link must be open within 8 s. All reasons for "down" are in `LinkDownReason` in [lib.rs](../crates/carlink-iap2/src/lib.rs).

### 11.3 iAP2 session

| Phase | Ends with | Limit |
|---|---|---|
| Identifying | `1D01` | 5 s |
| Authenticating | `AA03` | 15 s in all. No answer to 20 bytes within 2 s: try 32, then 16 |
| Ready | link down | none |

### 11.4 CarPlay session

| Step | Limit | When it fails |
|---|---|---|
| TCP connect | 2 s | wait 1 s, look for the car again |
| Each request of the start | 10 s | the same |
| Later requests | 1.5 s | depends on the request |
| `/feedback` | warning at 3 s, end at **10 s**. `liveness_timeout_ms` cannot make it shorter | session ends |
| Writing to the screen connection | 2 s | session ends |
| No picture for 120 s after iAP2 was ready | | the USB link starts from the beginning. Later 240 and 480 s |
| Failed sessions in a row with the wide layout: two in which the car answered, or six in which it stayed silent | | the next one without it |

When a session ends, all fingers and buttons are lifted and the players are told.

### 11.5 Sound

Code: [audio_task.rs](../crates/carlink-airplay/src/audio_task.rs).

| Rule | Value |
|---|---|
| Who gets stream 100 | call, then assistant, then ringtone, then music |
| Order of a change | TEARDOWN, `modesChanged`, SETUP, each with its answer. SEEN: 50 ms and 770 ms for the first and the last |
| SETUP without an answer | 1.5 s, then 10 s more in which a late answer still counts |
| Music or ringtone refused | again after 2 s, growing to 60 s |
| Ringtone silent | the stream ends after 0.6 s |
| No microphone packet | the speech stream closes after 2 s |
| Microphone packets out of order | up to three are held, a gap becomes silence |
| Stream 101 refused | no second try in this session. Prompts go into the music |
| The car holds the main sound | no SETUP for music |
| The car takes the sound for less than 1 s | the players are not paused |

### 11.6 Voice button

Code: [voice.rs](../crates/carlink-airplay/src/voice.rs).

| State | Event | Next |
|---|---|---|
| Idle | action 1 | Armed: prepare the microphone |
| Idle or Armed | action 2 | Down: listen |
| Armed | 3 s pass | Idle |
| Down | action 3 | Idle. Held for 600 ms or more counts as "hold to talk" |
| Down | 15 s pass | Idle, as if released |
| Idle | action 3 alone | counts as a tap |

Two presses within 300 ms count as one.

---

## 12. Samples of starts

**Put together by hand, not copies of a recording:** the texts are real log lines of our program, shortened and without identifiers, and the times are typical ones. They count in seconds from "gadget presented".

**Healthy**

```text
+0.00  usb: gadget presented on 1000480000.usb
+0.28  c2 bm=c0 req=53 ... -> data[4] (carplay_capabilities)
+0.37  c2 bm=40 req=51 wValue=0001 ... -> ack (role_switch_request) ROLE SWITCH
+0.57  1000480000.usb is host after 100 ms (forced, the kernel had left it)
+1.37  car found: 042f:0601 ... iap2 if0/alt0 in 0x81 out 0x01 ncm ctl1 data2/alt1
+1.50  NCM bulk OUT transfer error (1 in a row)                    <- harmless when the next lines come
+1.51  iap2 link: car SYN
+1.52  iap2: link up max_payload=4086
+1.70  first network frame sent to the car
+1.80  iap2: ready
+1.85  start trigger ... port=7000 source=Invite
+1.90  SETUP accepted enabled_features=Some("viewAreas") unpaired=true
+2.00  screen of the car width=1920 height=886
+2.10  CarPlay session streaming
+2.40  updateViewArea index=Some(1) adjacent=Some([0])
```

**The kernel did not become host** ([P1](SYNC4-GUIDE.md#p1-the-role-knob-says-host-but-there-is-no-host))

```text
+0.37  ... ROLE SWITCH
+0.67  the knob reads "host", no car on the bus
+1.47  the log ends: power gone 1.1 s after the ACK
```

**No role switch request** ([P2](SYNC4-GUIDE.md#p2-the-car-sees-the-phone-but-does-not-ask-for-the-role-switch))

```text
+0.29  ... req=53 ... (carplay_capabilities)
+0.62  c2 bm=81 req=06 wValue=2200 ... (hid_report_descriptor)
+0.63  c2 bm=21 req=09 wValue=020e ... (hid_set_report)            <- then once a second, ten in all
+13    configured for 12600 ms with no role-switch request, and the car stopped asking; re-presenting (attempt 1)
```

**No invite** ([P6](SYNC4-GUIDE.md#p6-no-invite-from-the-car))

```text
+1.9   iap2: ready
+4.9   start trigger ... source=LegacyFallback
+6.9   CarPlay session ended; backing off error=timed out waiting for TCP connect
+10.9  start trigger ... source=LegacyFallback
+12.5  SETUP accepted
+22.5  CarPlay session ended; backing off error=timed out waiting for GET /info
```

---

## 13. All values in one block

For programs and AI agents. The marks are those of the sections above.

```yaml
scope: one 2022 full-size Bronco, SYNC 4, AirPlay 450.14.3
usb_device_phase: {configuration: 2, capability: "C0 53 -> 01 00 00 00", role_switch: "40 51 value 1"}
usb_slow_start: {hid_questions: 10, within_s: 9, request_when_ready_s: "0.1 to 0.4", request_by_itself_s: "about 5, up to 55", longest_start_s: 93.7, longest_with_our_restart_s: 116}
usb_host_phase: {id: "042f:0601", iap2: "FF/F0/00", ncm_control: "02/0D/00", ncm_data: "0A/00/01 setting 1"}
iap2_link: {window: 16, max_packet: 4096, retransmit_ms: 2000, ack_ms: 200, retries: 30, ack_every: 1}
iap2_sessions: {control: 1, file_transfer: 2, external_accessory: 3}
iap2_challenge_bytes: 20
carplay: {start: "GET /ctrl-int/1/connect from the car", car_port: 7000, pairing: "not asked for"}
screen_small: {stream: 1334x882, fps: 30}
screen_wide: {stream: 1920x886, areas: ["1334x882+0+2", "1920x882+0+2"], needs: viewAreas in the first SETUP}
view_areas: {start_index: "0 or 1, may be corrected by updateViewArea", adjacent: {0: [1], 1: [0]}, resent_after_screen_taken: true}
touch: {fingers: 1, range: "0..32767"}
hid_report_bytes: {touch: 5, playback: 1, telephone: 1}
audio_pcm: {media: 48000/2, prompt: 48000/2, speech: 24000/1, telephony: 16000/1}
microphone_samples_per_packet: 240
siri_prewarm_to_down_ms: 500
position: {interval_s: 0.6, sentences: [GPGGA, GPRMC, PASCD]}
pascd: {slots: 10, step_s: 0.1, filled_while_moving: "4 to 6", speed_unit: "m/s", sensor_type: C}
vehicle_status: {fields: [3, 4, 6], sent: "on change", range_unit: "km (strong, indirect)", temperature_unit: "C (assumed)"}
night_mode: {in_info: true, false_seen: false}
turns: {asked_with: "5200", displays: [2, 1], accepted: true, drawn: unknown}
```
