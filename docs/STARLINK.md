# Starlink

An app of the shell with two parts: a page of ours with the state of the dish, and the account website
of Starlink. The official Android app cannot be installed here: Google Play offers it only to certified
devices, and Waydroid is none. That is not got around.

CruisePlay is not affiliated with Starlink or SpaceX. The sign of the app is our own drawing.

## The page of the dish

`carlinkd` asks the dish at `192.168.100.1:9200`, only while the page is in front and the screen is connected
(`watch::starlink`, `carlink-apps/src/starlink/dish.rs`). It is gRPC over plain HTTP/2 without a sign-in, one
connection for all questions. **Three requests are sent, and nothing else**: they only read, and nothing here can
change the dish.

| Request | How often | Real answer | Message to the shell |
|---|---|---|---|
| `get_status` | every 2 s | 0.7 kB | `ShellEvent::Starlink` |
| `get_history` | with every second status, about 4 s | 26 kB | `ShellEvent::StarlinkHistory`, about 12 kB |
| `dish_get_obstruction_map` | every 30 s | 60 kB | `ShellEvent::StarlinkMap`, below 1 kB, only when it changed |

SEEN with a real dish, asked from a PC: each answer comes in less than 0.2 s. On the Pi in the truck: not shown yet.

- **Status first.** Two missed answers keep the last numbers; the third says so. A history or a map that does not
  come costs only itself: after three misses it is taken off the page and asked for once a minute.
- **Leaving the page** closes the connection and forgets everything.
- **Private.** Ids, serial numbers, routers, the account and the place are skipped by their number and have no
  place in our messages. Direction and map say something about the place of a dish: they are shown, and never
  logged or stored. Do not put those of a real dish into this repository, an issue or a picture.

| The page says | Meaning |
|---|---|
| Can't reach the dish | Nobody answers: another Wi-Fi, the dish is off, or a router between that has no way to it |
| Can't read the dish | Something answers, but not with a status that this version knows |

What the two views show and how they look is in the [style guide](design/STYLEGUIDE.md#9a-starlink). Three readings of
ours, all **ASSUMED** to be helpful: a direction is named only with 10 or more blocked cells and a map that has seen a
fifth of its cells; "Turn 20° right" comes only when the dish is more than 5 degrees off, is not turned by
motors, does not lie flat and knows its direction to 10 degrees; the energy of a day is the mean of the shown time.

### Field numbers

SEEN: the path `/SpaceX.API.Device.Device/Handle` and the numbers below were compared in December 2026 with the
answers of one real dish and with the description of its messages that the dish itself gives. A value of 0 or
"no" is left out of a message. A missing or strange field costs only itself.

| Field | Number | Field | Number |
|---|---|---|---|
| request status, history, map | 1004, 1007, 2008 | response status, history, map | 2004, 2006, 2008 |

| In the status | Number | In the status | Number |
|---|---|---|---|
| device state (uptime: 1) | 2 | share of lost pings | 1003 |
| obstruction (share: 1, watched seconds: 4, now: 5, share of the time: 9) | 1004 | alerts | 1005 |
| download, upload | 1007, 1008 | latency | 1009 |
| azimuth (can be below 0), elevation | 1011, 1012 | outage (cause: 1) | 1014 |
| GPS (valid: 1, satellites: 2) | 1015 | speed of the cable, Mbps | 1016 |
| signal above the noise, always weak | 1018, 1022 | update (state: 1, progress: 2, wants a restart: 3) | 1026 |
| state of the update, ready for a restart | 1021, 1030 | reason why the service is off | 1024 |
| alignment (motors: 1, tilt: 3, uncertainty: 7, wanted azimuth and elevation: 8, 9) | 1027 | limit of download, upload | 1044, 1045 |
| signal quality, 0 to 1 | 1057 | | |

| Alert | Number | Alert | Number |
|---|---|---|---|
| motors stuck | 1 | too hot, turned off | 2 |
| hot, works slower | 3 | not where it is expected | 4 |
| not upright | 5 | slow cable | 6, 18, 22 |
| update waits | 8 | melts snow | 9 |
| power supply hot | 10 | saves power | 11 |
| signal weaker than predicted | 17 | sky map started anew | 19 |
| water in the dish, in the router | 20, 21 | no contact in the cable | 23 |

More warnings come from the reason why the service is off (not allowed at this place, place not known, too fast for the
plan, the account, or just "The service is off" for any other one) and from the limits (a limited speed). Alerts 14 and
16 are about parts inside the dish and are left out, and so is 7, "roaming" in old versions. Any other alert that this
version does not know is shown as "The dish has a warning", so "No warnings" is only said when there is none. "Wants a
restart" counts only when no update is being loaded or written.

**ASSUMED:** only one of the alerts and none of the outages, limits or updates was seen "on". Their numbers come from
the description; the words on the page are our reading of their names. The progress of an update is read as a share
from 0 to 1.

### History

Each list has 900 samples, one a second. It is a **ring**: field 1 counts all samples since the start, so sample `n`
lies at `n % 900` and the newest is the count less 1. Soon after a start only the samples so far count. Loss is 1001,
latency 1002, download 1003, upload 1004, power 1010 (watts; 1012 is the same and stands in for it).

The daemon makes 180 steps of 5 seconds of it, each with its mean and its peak, so one lost second or a short peak
is still seen. The steps lie on a raster that counts from the start of the dish: a finished step never changes and
only moves on, so the graphs do not tremble. Data, energy, time without internet and the number of breaks are summed
from the single samples of the shown time. A break is one or more seconds in a row with more than half of the
pings lost. The list of outages in the answer (1009) reaches further back than the graphs, and its times are in
GPS time, so it is not used.

### Map of the sky

123 rows and columns, row by row in field 3: -1 was never seen, 0 is blocked, 1 is clear. The middle is
straight up, and the distance from the middle grows evenly with the angle, up to 80 degrees at the edge (field 5).
Field 6 says what the top is: 1 the earth, 2 the dish itself. **For 2 no direction may be written on the map.**

Which way the map lies when the top is the earth's (1):

| Statement | How sure |
|---|---|
| Row 0 is north, column 0 is west | ASSUMED, from public sources: [others](https://arxiv.org/html/2601.13790v1) compared the map with calculated satellites and were right to 1 or 2 cells, and a [widely used tool](https://github.com/sparky8512/starlink-grpc-tools/blob/main/dish_obstruction_map.py) draws the rows and columns as they come |
| The same distance for each degree | ASSUMED: the comparison above would not fit otherwise |

**A dish on a mobile plan** may send the frame 2: the same paper says that fixed plans get 1 and Mobile, Roam and
paused ones get 2, with the *bottom* in the direction the dish looks to. We have not seen such a map. The one in the
truck is likely of this kind, so the page has to look right without a compass on the map.

To the shell the map goes with 16 values for each cell, as runs of letters. The shell makes a picture of it for the dome on
the page, once for each new map and once more for day or night. It does that beside the drawing, so a new map holds
up no picture (CODE), and it forgets the picture together with the map: when the page is left and when the dish is lost.

### Compare with a real dish

`cargo run -p carlink-apps --example starlink_dish` asks a dish with the code of the daemon and prints a summary
without its direction and map. In December 2026 every value was the same as in the raw answers of that moment. With
`--json` it prints all that the screen gets: keep that private.

The example `snapshot` of `carlink-shell` draws the page with made-up data (`starlink`, `starlink-details`, and the
other names with `starlink-` in its list). With `SNAPSHOT_EVENTS=<file of --json>` it draws that dish instead: keep the
picture private too.

## The account

"Open account" starts Chromium with a profile of its own (`/var/lib/carlink/chromium-starlink`) at
`https://starlink.com/account`. YouTube and the Spotify sign-in have other profiles and go on undisturbed.

- **Signing in** is done by the owner on the page. Codes and passwords are typed on our keyboard and go
  straight to the field; they are never logged, and there is no dictation in such a field. A field in the frame
  of a payment always counts as secret.
- **Staying signed in**: the cookies are in the profile. Chromium writes them after up to 30 seconds, so a
  power cut right after signing in can lose it. Cookies that the site sets for one session only are kept too
  (`--restore-last-session`; tried with Chrome on a PC, also after the browser was killed). They are in the same file
  `Cookies`, which gets good copies against a power cut (section 3.10 of `ARCHITECTURE.md`). How long a sign-in
  lasts is up to Starlink.
- **A code in single boxes** is typed at once and spread over them.
- **Back** goes one page back; from the first page to the page of the dish. The bar at the right edge
  has the start page and "load again"; it goes away while the page moves down.
- **Other sites** do not open, and a note says so. New windows open in the same one. A payment may leave the site,
  for a bank too, and Back leads out of it again.
- **Without internet** there is a page of ours; the account loads by itself when the internet is back.
- **Dark**: Chromium asks the site for dark colours. A site without them stays light.
- **Memory**: after ten minutes out of sight the browser is closed (`close_after_min`).
- **While driving** nothing here is limited. Only an owner who switches off "Keyboard while moving" himself cannot type
  then, as on every other page.
- Settings > Apps > Starlink > Restart closes the browser; the sign-in stays.

Settings are in `[apps.starlink]` of `deploy/carlink.example.toml`. `page_scale_pct` makes the page larger,
`enabled = false` takes the app away.

## Tests

The dish and the browser are played by fakes in `cargo test`. One test wants a real Chromium and is ignored
otherwise. It never reaches the internet:

1. Make a certificate: `openssl req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem -subj /CN=test`.
2. `python crates/carlink-apps/src/starlink/account/site.py cert.pem key.pem 18443` plays the site.
3. Start Chromium with an empty profile: `--headless=new --remote-debugging-port=19333
   --user-data-dir=<empty folder> --ignore-certificate-errors
   --host-resolver-rules="MAP starlink.com:443 127.0.0.1:18443,MAP js.stripe.com:443 127.0.0.1:18443" about:blank`.
4. `CARLINK_BROWSER=19333 cargo test -p carlink-apps --lib -- a_real_browser --ignored`.
