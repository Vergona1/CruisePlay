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
   else the old value comes back with a sentence.
3. Quick taps become one wish: the last.
4. A wish lives 5 s. An old one is never sent after a reconnect.
5. What the unit has not told is not shown (`None`), also after the connection was lost.
6. A button on the unit changes the screen.
7. No search while a call runs, or while the phone is connecting or being paired. Searches get rarer: 2 s to
   2 minutes apart.
8. Bluetooth is never switched here. Away from the car it is off, and this waits.
9. The motion of the vehicle plays no part.

## Files

| File | Content |
|---|---|
| `keeper.rs` | The rules, without input or output: time and events in, acts out |
| `wire.rs` | `Wire`: the open place for the bytes |
| `made_up.rs` | A made-up unit with made-up bytes. Nothing in it says anything about a real one |
| `units.rs` | The added units, kept in `pedal.units_path` with mode 0600 |
| `calm.rs` | When the radio belongs to the phone |
| `service.rs` | `start`, `Pedal`, the `Radio` trait |
| `linux/` | BlueZ as a GATT client, and the read-only look |
| `capture.rs` | Reads recorded Bluetooth logs |

The serial number and the address of a unit stand only in the 0600 file. They are never logged or sent to the
screen, and removing the unit deletes them together with its name, favourites and names of modes.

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
   and `.pklg`, and a file that was cut.
4. **Fill in** `Wire` in a module of its own and return it from `real()`. Only what was seen in a recording; bytes in
   tests are made up.

## Open places

| Place | Question |
|---|---|
| `Wire::proof` | Is the serial number sent to the unit at all, and how? Until that is known it is only checked for six digits |
| `Wire::is_likely` | Which name does a unit send out? |
| `Wire::abilities` | Can it set the brightness of its lights and lock its buttons? The page shows these only then |
| `linux/mod.rs` | Does it want a Bluetooth pairing? Nothing is paired now |

Its page and all that it can show: [style guide, 9b](../../docs/design/STYLEGUIDE.md#9b-pedal).

Not here on purpose: anti-theft (it takes the gas pedal away), curves of one's own, and updates of the
unit's software.

## Tests

`cargo test -p carlink-pedal` runs on any PC, without Bluetooth. `linux/` was only compiled: it has not met a real
BlueZ or a real unit yet.
