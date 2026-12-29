# carlink-phone

Hands-free calling for carlink: the Pi acts as the Bluetooth Hands-Free unit
and the iPhone as the Audio Gateway (spec `docs/spec/06-apps-phone.md`
section 4, architecture `docs/ARCHITECTURE.md` section 5.6).

The crate provides:

- `Telephony`: call state, dial, answer, hang up, DTMF, mute, contact search.
- `BluetoothPairing`: the pairing window, passkey confirmation, and forgetting
  devices.
- `vcard`: a tolerant vCard 3.0 reader for the phone book.
- `Phones`: what is stored of each phone, apart from the others (`phones`).
- `PhotoStore`: the photos of the contacts of one phone (`photos`, read by `photo_read`).
- `start(cfg, deps, shutdown)`: starts the subsystem. It never fails because
  hardware is missing; the handles answer `Unavailable` instead.

Everything except `src/linux/` is platform-neutral and tested with
`cargo test -p carlink-phone`. The Linux adapters talk to BlueZ, PipeWire
telephony (or oFono), and obexd over D-Bus through `zbus` (pure Rust).

## Usage

```rust
use std::sync::Arc;
use carlink_phone::{start, PhoneDeps};

let phone = start(cfg, PhoneDeps { events, speech, audio, settings }, shutdown).await?;

// Calls
let state = phone.telephony.call_state().await?;
phone.telephony.dial("+1 555 010 2030").await?;
phone.telephony.answer().await?;
phone.telephony.hang_up().await?;
phone.telephony.reject_waiting().await?;         // decline the second call
phone.telephony.swap_calls().await?;             // active <-> held
phone.telephony.hang_up_all().await?;
phone.telephony.send_dtmf("1#").await?;
phone.telephony.set_muted(true).await?;
let hits = phone.telephony.find_contacts("ana", 10).await?;
let mut calls = phone.telephony.watch_calls();   // watch::Receiver<CallState>

// Pairing (the UI drives this from the settings screen)
phone.bluetooth.start_pairing().await?;
phone.bluetooth.confirm_passkey(true).await?;
phone.bluetooth.cancel_pairing().await?;
phone.bluetooth.forget("AA:BB:CC:DD:EE:01").await?;
let mut pairing = phone.bluetooth.watch();       // watch::Receiver<PairingState>
```

`dial` accepts digits, `+`, `*`, `#`, `,` (pause) and after a pause the letters A-D, plus
the spaces and punctuation people type, up to 80 characters. What follows a `;` or the
word for an extension (`x`, `ext`) is not dialled. Other letters are refused: without
them it would be another number. `send_dtmf`
accepts digits, `+`, `*`, `#` and A-D (no pause), up to 32 characters.

With a second call waiting, `answer` holds the current call and takes the new
one, `reject_waiting` declines it, and `swap_calls` is refused with `Denied`
(on the phone link a swap would answer the waiting call). `hang_up_all` ends the
waiting call too. PipeWire swaps only an active and a held call and refuses
`swap_calls` with a single one (its 1.4 source); that answer becomes
`NotSupported`. `hang_up` ends the foreground call: active, then outgoing, then
the shown one. A lone held call is ended through the phone link's "hang up all",
because PipeWire refuses `Hangup` on a held call.

Events reach the rest of the system on the `EventBus` as `CoreEvent::Call` and
`CoreEvent::Toast`. This crate does not publish `CoreEvent::MediaInterrupted`:
opening the car telephony stream (call audio) and playing the ringtone on the
alert sink make the `AudioStreamManager` in `carlink-airplay` interrupt and
resume media.

## Configuration

Section `[phone]` of the carlink configuration:

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | `true` | Starts the subsystem. When `false` every call returns `Unavailable`. |
| `backend` | `"auto"` | `"auto"` tries `"pipewire_telephony"`, then `"ofono"`. The two names force one. |
| `adapter` | `"hci0"` | BlueZ adapter used for pairing and reconnects. |
| `alias` | `"CruisePlay"` | Name the Pi shows to the phone while pairing. |
| `pairing_timeout_s` | `180` | How long the pairing window stays open. |
| `auto_accept_pairing` | `false` | Accepts the passkey without a press on the screen. Use only for bench tests. |
| `bluetooth` | `true` | The adapter is on. Can be changed in Settings. |
| `bluetooth_with_car` | `false` | Bluetooth is on only while CarPlay runs, for a minute after, during a call, and while a phone is being paired. |
| `auto_connect` | `true` | Connects the paired phones, the last one connected first. Can be changed in Settings. |
| `play_audio` | `true` | The phone may play its music and videos here (A2DP). Off drops only that profile. Can be changed in Settings. |
| `music_buffer_ms` | `200` | The music of the phone is held back by this much, so that packets that come late are not heard as holes. It grows by itself up to 500 after a hole and gets shorter again (`carlink-media/src/cushion.rs`). `0`: off, else 50 to 500. Calls and the assistant are never delayed by it. |
| `to_spotify` | `true` | Spotify that plays on the phone moves to the player of the car while there is internet, and back to the phone before the loaded songs run out without it (`carlinkd/src/handover.rs`). Can be changed in Settings. |
| `reconnect_interval_s` | `10` | Interval between reconnect attempts after the first two minutes. |
| `pbap_enabled` | `true` | Downloads the phone book, the favourites and the newest 50 calls when the phone connects. |
| `contact_photos` | `true` | Downloads the photos of the contacts too, and shows them. They stay on the Pi. When `false`, the next start removes those that are stored. |
| `contacts_cache_path` | `/var/lib/carlink/contacts.json` | What is stored of the phones is beside this file ([below](#what-is-stored-of-each-phone)). The file itself is from an earlier version and is taken over. |
| `contacts_refresh_min` | `720` | Downloads the phone book again after this many minutes while the phone stays connected, never during a call. `0`: only on connect. |
| `ringtone` | `true` | Plays a ringtone on the local alert sink (`media.alert_sink`) while a call rings. No car stream is opened for it. |
| `bridge_audio` | `true` | Routes call audio between the phone link and the car. |
| `hfp_input_node_pattern` | `""` | PipeWire node with the caller's voice: the first node whose name contains this text. Empty: found automatically. |
| `hfp_output_node_pattern` | `""` | PipeWire node that takes our voice, in the same way. |

Pairing authorises the phone as trusted, so reconnects need no prompt.

Reconnects are driven by the hands-free link, not by BlueZ's "Connected" flag.
While the link is down the Pi asks BlueZ to connect the HFP profile of one
phone at a time: at once, every 3 s for two minutes, then every
`reconnect_interval_s` for ever. The phone that was connected last comes first
(its address is kept in `last-phone` beside `contacts_cache_path`, mode 0600), then
the others in turn. A phone that is away costs about 6 s, one that is
connecting gets 20 s; only one request is in flight, with a pause of at least
1 s after it, because paging shares the antenna with Wi-Fi. Nothing is
attempted while pairing is open or another phone has hands-free. A phone that
refuses our key twice (its owner deleted the pairing) gives one toast and is
asked only every 5 minutes. One that is near and refuses the link five times in a
row (perhaps the truck's own Bluetooth has it) is asked after 30, 60, 120 and then
every 300 s, and one note on the screen says so. The schedule starts over when the car starts (the
CarPlay session comes up after at least a minute without one). A phone that its
owner disconnected is left alone until then, unless it comes back by itself. A
newer BlueZ gives the reason. With 5.82 nobody knows it: when the link ends again within a
minute after it was called back, the phone is called after 30, 60, 120 and then every 300 s,
and one note on the screen says so. A link that ended with the telephony service does not
count. The phone book has its own link
through obexd.

Most phones bring their music profile (A2DP) with hands-free; one that does not
is asked for it three times. `PhoneMusic` follows the transport and the player
(AVRCP) that BlueZ shows and presses its buttons. `carlinkd` passes the sound on.

When the phone starts to stream, the log says once with which codec: `the phone streams codec=SBC
rate_hz=44100 channels=2 most_kbps=328 bitpool=53`. `most_kbps` is the most that the two sides agreed
on, not what is measured. `codec.rs` reads it from what BlueZ shows of the transport
(`MediaTransport1`, `Codec` and `Configuration`). The row "Music" of the iPhone page shows it too.
While music streams, a phone that is away is not paged: each try takes the antenna for seconds.

An adapter that is missing is waited for, and its power follows `bluetooth`.

The pairing agent checks every 5 s that the bluetoothd it registered with is
still the one on the bus and sets everything up again when it was restarted.
Every BlueZ request is bounded to 5 s and the whole set-up to 10 s, so a
wedged daemon gives an error to the caller instead of blocking it. While BlueZ
cannot be reached, the reason is logged at warn once and again when it changes.

When no telephony service can be reached (no session bus, PipeWire older than
1.4, oFono not installed) the reason is logged at warn once, and again when it
changes. The usual cause is `carlinkd` running outside the user session:
`XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` must be set.

Each HFP audio node is taken from the first step that finds it: the configured
name pattern, then the nodes whose `api.bluez5.address` is the phone's (split
by media class), then the built-in name rules. The phone's nodes are opened
before the car stream, so a phone side that fails does not switch the car into
phone mode on every retry, and a call that ends while they open never opens it.

Call audio is bridged while a call is dialing, alerting, active or held. A
bridge that the car preempts is reopened after 10 s (2 s after other failures)
and "The car took the call audio" is shown once per call. When the bridge
cannot start because the phone's address is unknown or the car offers no
telephony stream, the log says which, once per call. With `bridge_audio =
false` no note about the missing sound is shown. The bridge is mono:
stereo chunks from either side are mixed down, with one warning per direction.

PipeWire 1.4.2 does not replace a sound packet that the radio loses. A single one is mostly left out, which
leaves a small jump that is not mended here. When its buffer runs dry it writes silence, and `conceal.rs` lets
the last period of the caller's voice go on over such a hole, quieter and quieter for 60 ms at most. That
delays the voice by 4.5 ms. `holes in the voice of the caller, filled in` in the log says how many there
were. The other direction is not mended.

The codec decides the rate of the bridge: 16 kHz for CVSD (1) and mSBC (2), 32 kHz for LC3 (3), which the
car is then asked for too. PipeWire offers all three and the phone chooses; `audio link of the phone` in
the log has the number. A codec that becomes known during a call counts from the next one on, because a new
stream to the car would cost about a second. A car that refuses 32 kHz is asked for 16.

The phone is not asked for call audio before it has opened it once on this
hands-free link (its codec is known then): PipeWire 1.4.2 can crash otherwise.
It is not asked either while the car's own kit seems to have the call or after
that kit let it go, nor again after a request without an answer. A call that the
phone does not list after a restart of the telephony service gets its sound back
on the phone, because nothing here can play it. `docs/ARCHITECTURE.md` 5.6 has the reasons.

`CallState.battery` and `CallState.signal` use the 0 to 5 scale. With oFono both
come from its `Handsfree` and `NetworkRegistration` interfaces. With PipeWire
the battery comes from BlueZ's `Battery1` when BlueZ has it, and the signal is
always `None` because that service does not report one.

The phone book is read 5 s after the phone connects and never during a call: a
call that starts in the middle stops the read, and it begins again 5 s after that
call. obexd takes its bus name before it offers `Client1`, so each read asks every
2 s, for at most 30 s, until that interface is there. The daemon also starts obexd
when it starts itself: while obexd runs, it announces the Pi to phones as a reader
of phone books (service 112E).

| Log `reason` | Cause | Read again after |
| --- | --- | --- |
| `ServiceNotReady` | obexd or its `Client1` is missing. Not counted as a failure. | 5 s, three times, then every 10 min |
| `Refused` | OBEX 0x41, unauthorized | 15 s, from the fifth time 1 min |
| `SwitchOff` | OBEX 0x43, forbidden | 15 s, from the fifth time 1 min |
| `LinkTaken` | errno 111: the phone turned the link down | 5 s, later 15 s, then 30 s |
| `Timeout`, `Other` | no answer; anything else | 15 s, from the ninth time 1 min |
| `NotAsked` | the list before it ended the session and no other one opened. Not a failure of this list. | like `LinkTaken` |

The phone is asked as long as it is connected, so nobody has to press a button once it is
unlocked. "phone book empty" is a result of its own, read again after 1, 5 and 30 min; the
cache is kept. After that only a new connection or `contacts_refresh_min` reads again. The rules are in `pbap`, without a bus. The log holds the error name and
number, never the address. `CallState::contacts` carries how the last read ended, and
`contacts_at_unix_ms` when contacts last came.

One session reads all three lists: `pb`, `fav` and `cch`. Each has a result and pauses
of its own. After anything but `Refused` and `SwitchOff` the next list gets a new session
(`pbap::read_lists`). `cch` is read again 5 s after a call. `Telephony::read_lists` reads
all three at once, the missing ones first; the `_asked` fields of `PhoneLists` say so until
each is there. Nothing is read during a call. Favourites and calls are in memory only
(`Telephony::phone_lists`), for each phone apart from the others.

### Two phones at once

The telephony service can have two phones, and one of them is in use (`choice`): the one with a
call, else the phone of this drive, else the one that was in use, else the first in the list. The phone
of the drive is the one of the last drive as soon as it is here. Another one takes its place when
it was the only one for 20 s (a guess), and a call does not count for that. So a call on the
second phone lends it for that call: its own names are shown, and afterwards contacts, "call Mom"
and `last-phone` are those of the first one again. A request such as `dial` goes to the phone in
use or to nobody. `Telephony::dial_from` also names the phone (`CallState::phone`): the assistant
uses it, so that a yes to "Shall I call ...?" never calls from another phone.

Each list that comes from a phone names it (`HfpEvent::Lists`), and one that comes when another phone is
in use is dropped. What runs for the phone before is stopped before anybody hears of the new one.

The log says for each phone once how long after the first picture it came: "a phone came after the picture" with
`seconds`, and `phone="the same as last time"` or `"another one"`.

### What is stored of each phone

```text
/var/lib/carlink/
    last-phone  phones-told      of the Pi, not of one phone
    phones/index.json            which folder belongs to which phone, the last one first
    phones/<random id>/contacts.json
    phones/<random id>/contact-photos/
```

- Another phone neither shows nor deletes any of it. A phone that comes back has its contacts and
  photos at once, and only photos that are missing are read. While the program runs its
  favourites and calls come back too.
- `index.json` is written before a folder is made, and an entry goes after its folder. A folder
  without an entry is removed at the next start. When the index is damaged, everything comes from the phones again.
- When the card refuses a write and the program goes on, the rest is done before the next work on the card. Until the
  index is written no contacts are stored and no old ones are removed.
- `contacts.json` and `contact-photos/` of an earlier version go to the phone that the photos are from. The
  contacts go along only when that phone was also the last one and at least half of the photos are of people in them.
  Else nobody sees them, and they are removed when a phone has sent new ones or one is forgotten.
- "Forget" in Settings notes the phone as `deleting`, removes the pairing, deletes the folder and then the
  entry. After a power cut the next start goes on there. If the pairing cannot be removed, the phone
  keeps everything. If the card refuses the last step, it is tried again when a phone is paired, connects or sends
  something, and a phone that is paired again is a new one. The screen drops the calls that it has seen of the removed phone
  (`CallState::forgotten`).
- Only a phone that connects gets an entry. A read that comes late does not bring a removed one back.
- 16 phones at most, 32 MiB of photos for each and 128 MiB together. Before more photos are read, the phone that was
  away for longest loses its photos.
- There is no good copy of any of it, and nothing waits for it at the start: the files are read when the
  service runs already. `uninstall.sh --purge` removes them.

Profiles with a setup of their own come later. A profile will name phones, and nothing in here has to move for it.

### Photos of the contacts

The lists come without photos, so that they stay fast. The photos are a job of their own with
the lowest priority (`photo_read`). It begins when the contacts were read and no list is due,
asks for the cards again with `PHOTO`, the favourites first and then the book from the
beginning, and closes its session at the end. A call, a list that is due or a phone that
leaves ends it at once.

| | Cards at once | Pause after them |
| --- | --- | --- |
| Usually | 25 | 2 s, the session stays open |
| While the phone plays music over Bluetooth | 5 | 10 s, without a session |

An iPhone sent photos to the Pi (SEEN once): 4 of 5 favourites and 5 of the first 30 contacts
had one, as JPEG with 13 to 46 kB of base64, and about 100 kB took 1 s. That music has no
holes with the numbers of the table is ASSUMED.

A slice that fails is asked for again after 30 s with fewer cards, and one card that cannot be
read is stepped over and tried once more at the end. A phone that refuses, fails five times in
a row, or sends nothing in the middle of its book is asked again after 5, 15 and then every
60 min. After three times nothing at the same place, or 12 cards that cannot be read, the pass
is given up until the next day. None of this changes `CallState::contacts` or the pauses of
the lists.

After each slice the photos and the place of the next one are on the card, so a start goes on
where the power went. Once all were read, they are read again when somebody in the book is
new, gone or changed, and after a week at the latest: a photo that was changed on the phone
changes nothing in its lists. The end of a pass is one line in the log, "photos of the contacts
read", with counts, bytes and seconds; `all=false` when some cards could not be read.

They are kept in the `contact-photos` of their phone, each under the hash of its file,
and `index.json` says which card (a hash of name and numbers) has which. Only JPEG and PNG up to 150 KiB
are taken, and 32 MiB together. An address in place of a photo is ignored: nothing is ever
fetched.

`Contact`, `CallRecord` and `CallState` carry the address of the photo, and `Phone::phones` has
the file. New ones are shown together, every 30 s at most. A call or favourite gets the photo of
a contact only when name and number fit; a call without a name, by the number.

The download waits for the transfer's `PropertiesChanged` signals.
obexd removes the transfer object as it completes, so a status poll (every
500 ms, the fallback) that finds the object gone counts the transfer as
finished and lets the file decide. Opening the session is bounded to 30 s, every
other request to 5 s and the transfer to 60 s. A download that is cancelled
still closes its obexd session. Each distinct transfer status is logged
once.

`general.runtime_dir` must be mode 0700 and owned by the user that runs obexd
and `carlinkd`. The phone book is written there, and obexd creates the file
with its own umask.

## Not implemented or needing hardware

- The phone's own ringtone is not bridged. Spec 4.6 has the bridge carry it when
  the iPhone opens the audio link for in-band ringing; this crate bridges only
  while a call is dialing, alerting, active or held, and plays its own ringtone
  on `media.alert_sink` while ringing. The WirePlumber rule of spec 4.2
  (`node.autoconnect = false` on the `bluez_*` nodes) is required, or the
  in-band ring also plays on the default sink and the ring is doubled. Set
  `phone.ringtone = false` if the truck test shows the phone's ring reaching
  the car anyway.
- `reject_waiting` ends the waiting call through its own `Hangup` method
  (`AT+CHLD=0` in PipeWire 1.4). That the iPhone then declines it and keeps the
  current call is not confirmed.
- With PipeWire, a waiting call cannot be answered while the only other call is
  on hold (`HoldAndAnswer` needs an active call); `answer` returns `Denied`.
- No signal strength with the PipeWire backend, and its battery level depends on
  BlueZ exposing `Battery1` for the phone (not confirmed for an iPhone).
- While BlueZ does not answer, each PipeWire telephony read waits up to 2 s for
  it before it goes on with the last known phone details.
- `src/linux/` runs in the truck with BlueZ, PipeWire and obexd: the iPhone connects, one call was bridged and
  the phone refused its lists there (SEEN). oFono was never tried. No test here covers that part; the lookups of
  node names are tolerant and the first contact of each session is logged.

## Privacy

- Phone numbers, names and contact data are never logged. Logs carry counts
  and states only.
- The phone book is downloaded to a temporary file in the runtime directory,
  parsed, and deleted. So is each slice with photos. A drop guard deletes it when the download is cancelled
  (phone disconnects, shutdown), and files left by a killed process
  (`pbap-<pid>-<n>.vcf`) are deleted before the next download. The files of
  each phone are written atomically with mode 0600, in folders with mode 0700 whose names say nothing of
  the phone. No photo goes to the assistant or to the car's own displays.
- Only the first 5000 contacts and 8 numbers per contact are kept, and files
  above 8 MiB are rejected.

## Dependencies

- `zbus` with `proxy` and `service` features (Linux target only), pure Rust.
- `futures-util` for the signal streams (Linux target only).
- No C libraries are linked. Call audio uses the existing `LocalAudio`
  service to find PipeWire nodes; the crate does not create PipeWire links
  itself.

## What is tested where

Covered by `cargo test -p carlink-phone` on any platform:

- Number normalisation and DTMF validation.
- The call state machine (`hfp`, `call`): remote states, primary and waiting
  call selection, hold, mute, and the `snapshot()` mapping.
- vCard parsing, including folding, quoted-printable, limits, and malformed
  input.
- Contact cache round trip and search ranking.
- The mending of holes in the voice (`conceal`), from a made-up voice that went through two conversions
  of the rate as in PipeWire.
- Resampler continuity across blocks, the anti-alias low-pass, level meter,
  ringtone timing, and the bridge loop, including the stereo mix-down and a
  full or closed queue on either side.
- The pairing window, passkey timeout, single pending confirmation, and the
  reconnect schedule: density, order, rests, deleted pairings, the remembered
  phone (`reconnect`).
- The phone book (`pbap`): the reason and the pauses of each failure, a service
  that comes late, a call before and during a read, a phone that leaves, one read at
  a time, the empty book, the end of a transfer, and which file names are download
  leftovers.
- What is stored of two and three phones, with a power cut at each step of the take-over and of
  "Forget" (`phones`), and which phone is in use (`choice`).
- The photos: which bytes are one (`vcard`), what is stored, replaced and removed, and where a
  pass goes on (`photos`), the order, calls, music, refusals and broken cards (`photo_read`).
- The log-once rules (`once`) and the level scale (`hfp`).
- When the phone is asked for call audio (`route`), and what the radio says of a call
  (`air`), from made-up packets.
- The service actor: reject waiting, swap and hang up all, ending a held call,
  the order of the HFP node search, no car stream while the phone side fails or
  for a call that ended meanwhile, incoming call naming, answer and hang up,
  waiting call,
  dial validation and refusal, bridge open and close, the phone-stays-on-phone
  toast, the ringtone yielding to call audio, mute, DTMF, phone book
  arrival during a call, immediate audio for a call right after a hang-up,
  the once-per-call preemption toast and its 10 s retry, no toast with
  `bridge_audio = false`, waiting for the phone address and the car stream,
  and shutdown.

Checked by cross-compilation only (`cargo check -p carlink-phone --target
aarch64-unknown-linux-gnu`): the D-Bus adapters in `src/linux/`, including the
bluetoothd restart check, the request time limits, the obexd session clean-up
and the few unit tests in that directory, which need a Linux host.

## Truck test checklist

Run these on the Pi with the iPhone, in this order.

1. Pairing: `start_pairing`, pair from the iPhone, confirm the 6-digit
   passkey on the screen, and check `watch()` reports the passkey and then
   the device in `devices`.
2. Reconnect: power-cycle the car. The phone reconnects a few seconds after
   Bluetooth and PipeWire are up.
3. Incoming call: the ringtone plays on the car speakers, the screen shows
   the caller, and answer from the screen connects the audio.
4. Audio: the car microphone reaches the caller and the caller is heard in the
   car. Check the level in both directions and that echo is acceptable.
5. Hang up from the phone and from the screen; media resumes within about one
   second.
6. Waiting call: a second call during a call is answered with hold and
   answer, and the first call is held. Then swap the two, decline a waiting
   call, and end all calls at once.
7. Dial from the contacts list, then DTMF from the keypad (an automated phone
   menu is a good test).
8. Mute: the far end hears nothing while muted.
9. Phone book: the log says "list of the phone read" with a count, and a contact name
   appears for an incoming call. If not, look up the `reason` above.
   Check that the phone book file is gone from the runtime directory.
10. Photos: the favourites show theirs within a minute after the lists, and the log has one line
   "photos of the contacts read" some minutes later. Play music from the phone meanwhile and
   look for "holes in the sound" in the log.
11. Forget: the device is removed and no longer reconnects.
12. Two paired iPhones: contacts, favourites and calls change with the phone. Call the
   second one while the first is in use: its names are shown, and after the call those of
   the first one are back. Forget one: `phones/` has one folder less.

Assumptions to verify in the truck:

- Holes in a real call look like those of the tests, and are filled in. Whether an iPhone chooses LC3 is not
  known, and calls at 32 kHz have not been tried with the car.
- The phone accepts the Pi as an HFP unit with wideband speech (16 kHz)
  and the car head unit or PipeWire stream accepts a telephony role.
- The phone's "Sync Contacts", "Phone Favorites" and "Phone Recents" are on for the Pi
  (Settings > Bluetooth > (i)). With the first one off it answers 0x41 or an empty book.
- What the phone answers while one of the last two is off is not known: refusals, empty
  lists and plain failures are all shown as "not shared".
- Whether 0x41 also comes from a phone that was paired while obexd did not run, or
  that has not been unlocked, and whether 111 means that the truck's own Bluetooth
  reads the phone book.
- BlueZ treats the Pi as trusted after pairing, so reconnects need no prompt.
- Call state updates arrive within about one second of the phone's change.
- Linear interpolation (after a low-pass when decimating) is acceptable for the resampling
  (tune if the voice sounds dull or harsh).
- The ringtone plays on `media.alert_sink` at 48 kHz mono; PipeWire upmixes it
  to the sink's stereo.
- The HFP node names `bluez_input.<ADDR>` and `bluez_output.<ADDR>` (and the
  fallback that matches any `bluez` node carrying the address) are spec-
  UNCONFIRMED. A miss logs the PipeWire node list once per call at info.
- obexd announces the end of a transfer with a `PropertiesChanged` signal on
  the transfer path (under the session path) and then removes the object. If
  the signal is missed and the object is gone, the file is parsed as it is; a
  transfer that failed that way can yield a shortened phone book.
- The car preempting the telephony stream is rare enough that a 10 s reopen
  pause is right.
- The phone's oFono hands-free modem is powered on by this crate (`Powered`
  set once per modem path), and `HoldAndAnswer` is the call-waiting action.

## REQUESTS

These belong to other crates and are not changed here.

- `carlinkd`: call `carlink_phone::start` with the event bus, speech and audio
  handles, and pass the returned `Phone` to the UI and the IPC layer. The
  pairing window needs the system bus.
- `carlinkd`: map the car's call control and the steering-wheel hook and drop
  keys to `Telephony` (architecture section 6), and route
  `CallCommand::{RejectWaiting, Swap, HangUpAll}` to `reject_waiting`,
  `swap_calls` and `hang_up_all`. For "end the current call and accept", wait
  until `watch_calls` shows the first call gone before calling `answer`: a call
  still listed as active turns it into hold and answer.
- Install files: ship the WirePlumber configuration of spec 4.2, including the
  `node.autoconnect = false` rule.
- `carlinkd` and `carlink-airplay`: when `phone.bridge_audio` is `false`, or the
  car offers no telephony format, no telephony stream opens, so the
  `AudioStreamManager` never interrupts media for a call. The daemon should
  pause media while `CallState.status` is not `Idle` in that case.
