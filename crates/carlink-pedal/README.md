# carlink-pedal

The throttle controller between the gas pedal and the engine computer (a Pedal Commander), over
Bluetooth Low Energy: mode, sensitivity, favourites and names from the car screen and by voice.

**The commands of the real unit are not known yet.** So `wire::real()` gives nothing, the daemon says
"not set up yet", connects to no unit and sends nothing. Everything around it works with a made-up unit
(`made_up.rs`) in the tests and in the simulator. It is a crate of its own because no library crate may
depend on another one, and so that the rules can be tested without Bluetooth.

## Rules

1. Only a tap or a spoken wish changes the unit. A start, a reconnect or a crash sends nothing that changes it.
2. What was asked is shown at once and marked (`PedalStatus::asked`). It counts as set only when the unit says so,
   else the old value comes back with a sentence, which goes when it is not true any more.
3. Quick taps become one wish: the last.
4. A wish never waits for a connection, and ends with one that breaks. The radio must have begun with an order after
   2 s, else it drops it. An order that is not confirmed after 3 s and may still lie in the radio is taken back: the
   connection is ended and made anew.
5. What the unit has not told is not shown (`None`), also after the connection was lost.
6. A button on the unit changes the screen. A level counts only for the mode that was on the screen under the finger,
   and a unit that is off is asked for no mode and no level.
7. No search while a call runs, or while the phone is connecting or being paired. Searches get rarer: 2 s to
   2 minutes apart. While music from the phone plays over the same radio no search begins by itself; the page, its
   button and a spoken wish start one.
8. Bluetooth is never switched here. Away from the car it is off, and this waits.
9. The motion of the vehicle plays no part. The one exception, that the pedal is **locked** only in Park, is in the
   [pedal lock](../../docs/ARCHITECTURE.md#311-the-pedal-lock) and not here.
10. An order of the lock goes out alone, over the connection of that moment, or never. Its permission is asked directly
    before the write. After it the unit is asked whether it is locked, and only that answer counts. Without a
    connection it is unknown.
11. While CruisePlay is shut nothing but unlocking goes to the unit, and the locked unit is searched for by itself, also
    beside music.
12. An order of the lock names its unit, and with curves for each mode its mode too. While another unit is in use it is
    refused. No wish leads to a mode that still has the curve of the lock.
13. Before a lock the list of units has to be on the card, else the unit could not be found again.

## Files

| File | Content |
|---|---|
| `keeper.rs` | The rules, without input or output: time and events in, acts out |
| `wire.rs` | `Wire`: the open place for the bytes |
| `made_up.rs` | A made-up unit with made-up bytes, with a theft protection, one curve, or one for each mode. Nothing in it says anything about a real one |
| `lock.rs` | The unit as the pedal lock sees it (`LockUnit`) |
| `units.rs` | The added units, kept in `pedal.units_path` and a `.copy.json` beside it with mode 0600 |
| `calm.rs` | When the radio belongs to the phone |
| `writes.rs` | What waits to be written, and when it is too late |
| `service.rs` | `start`, `Pedal`, the `Radio` trait |
| `linux/` | BlueZ as a GATT client, and the read-only look |
| `capture.rs` | Reads recorded Bluetooth logs |

The serial number and the address of a unit stand only in the two 0600 files and in one good copy that the root helper
keeps (`/var/lib/carlink-keep/own/pedal.json.db`, of the newest state only). They are never logged or sent to the
screen, and removing the unit deletes them there too, together with its name, favourites and names of modes.

## What is known of a real unit

One unit, looked at with the vehicle on. Nothing was written to it except the wish to be told of changes.

| | |
|---|---|
| Name it sends out | `PDLCommander` (SEEN) |
| Pairing | not needed to connect, read and listen (SEEN) |
| Way in and out | one service `FFE0` with one characteristic `FFE1`: read, write without response, notify (SEEN). A common serial module looks like this (ASSUMED) |
| Reading `FFE1` | gives its own Bluetooth address, no state (SEEN) |
| By itself | it says nothing in 22 s when nobody asks and nobody touches it (SEEN) |
| Orders | the radio does not confirm them, since there is only "without response" (SEEN). So only a word of the unit can (ASSUMED that it gives one) |
| Commands, serial number, lock | not known |

## Finding the commands

Use only your own unit, parked. Recordings and lists can hold the serial number and what the phone said to
other devices: they stay outside of the repository.

1. **Look.** With the vehicle on and no call: `carlinkd --pedal-look`. It lists units by name and strength, and after a
   choice the services and characteristics. It writes nothing, reads no value and listens to nothing (BlueZ itself
   reads general information when it connects). Without a unit in the list, `--pedal-look-all` shows every
   device; then `looks_like_a_unit` in `wire.rs`, which is ASSUMED, needs the real name. It must run as a user that
   may use BlueZ. If the app of the maker holds the connection, close it first.
2. **Record.** Android: developer options, "Bluetooth HCI snoop log" on (complete, not filtered), Bluetooth off and on, use the
   app, make a bug report, take `btsnoop_hci.log` out of it. iPhone: Apple's Bluetooth logging profile and PacketLogger. Do one
   thing at a time and write down when: each mode, each level, the button on the unit.
3. **Read.** `cargo run -p carlink-pedal --example pedal_log -- FILE` lists the connections;
   with a number behind it, what was read, written and told on that one. Other connections are not decoded. It reads btsnoop
   and `.pklg`, and a file that was cut. A message that the phone kept only in part is marked `CUT`, with a warning at
   the end: then a command may be missing, and it is recorded again.
4. **Fill in** `Wire` in a module of its own and return it from `real()`. Only what was seen in a recording; bytes in
   tests are made up. Prefer packets that the unit answers (`answered: true`): only then is it known that an order has
   left the radio.
5. **First command.** Truck parked, foot off the gas: one tap on the mode next to the
   one that is on, then compare the lights on the unit with the screen.

## Open places

| Place | Question |
|---|---|
| `Wire::proof` | Is the serial number sent to the unit at all, and how? Until that is known it is only checked for six digits |
| `Wire::is_likely` | Which name does a unit send out? |
| `Wire::abilities` | Can it set the brightness of its lights and lock its buttons? The page shows these only then |
| `Wire::anti_theft`, `Wire::curves`, `Wire::ask_lock` | Can it be locked, how, and does it say whether it is? Empty: "not known", and nothing is locked. `has_no_lock` is for a unit that certainly cannot. A function that the maker sells is used only if the unit allows it by itself |
| `Curves::by_mode` | Does each mode have a curve of its own? Then the button on the unit leaves the lock and its curve stays in the mode from before; the lock knows that and puts it right. Every packet has to name its mode. A unit that writes only into the mode that is on gets no curves here |
| `linux/mod.rs` | Does it want a Bluetooth pairing? Nothing is paired now |
| `linux/mod.rs` | ASSUMED: BlueZ gives up an order that hangs when the connection is ended. How long that takes was not measured |
| `linux/mod.rs` | ASSUMED: BlueZ lets a new start of the daemon go on with a connection that the last one left |
| `keeper.rs` | What a search does to music from the phone was not measured |

Its page and all that it can show: [style guide, 9b](../../docs/design/STYLEGUIDE.md#9b-pedal).

Not here on purpose: a page for curves of one's own, and updates of the unit's software. Curves are read and written
only for the lock. The made-up unit can be locked, so that the lock can be tried out; that says nothing about a real one.

## Tests

`cargo test -p carlink-pedal` runs on any PC, without Bluetooth. `linux/` was only compiled: it has not met a real
BlueZ or a real unit yet.
