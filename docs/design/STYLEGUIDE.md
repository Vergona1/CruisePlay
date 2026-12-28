# CruisePlay style guide

The design contract for `carlink-shell`. Exact values are in [tokens.json](tokens.json) and in
`crates/carlink-shell/src/sizes.rs` and `theme.rs`. The prototype [index.html](index.html) shows
another look; this guide wins.

The layout follows CarPlay (a side bar, large app icons, one task per screen) with our own artwork.
Apple's icons, fonts and wallpapers are not used. The icons of Waze, Google Maps, Spotify and YouTube are
our own drawings in the look of those apps; their names and logos belong to their owners.

## 1. Principles

1. **Two sizes, one design.** The car's picture is 1334 or 1920 px wide and 882 px high. The side
   bar, text and controls have the same pixels in both; only the grid and the content differ. From
   1700 px on the wide form is used. Another height scales everything by height / 882.
2. **Read it in a glance.** One main thing per screen. Labels are one or two words.
3. **Every touch answers at once**, in the next frame, even when the app is slow.
4. **Small movement, short, then still.** What moves by itself moves 48 px at most, with a fade; only
   the finger moves a whole page. One exception: the lines of light at the start, which grow across the
   whole picture (section 13a). Nothing is drawn again while nothing changes. See section 13.
5. **Nothing jumps.** The side bar, Home and the clock stay in the same place on every screen.
6. **The app stays.** Home, another app or the assistant never close an app or change its size.

## 2. Text and controls

| Name | Size | Use |
|---|---|---|
| Hero | 60 bold | Song, caller, next turn. Too long: two lines of 52, then an ellipsis |
| Title | 52 bold | Screen title |
| Caller | 84, its time 52 | The other side of a call; too long: Hero on two lines, not bold |
| Heading | 40 | Section (bold), artist |
| Control | 38 | Names one decides by: playlist, contact, place, tab, button |
| Body, small | 34 | Values, second lines, app names, times, album |
| Keys | 44 | Keyboard |
| Instrument | 92, 76 or 58 light | Numbers of the [Starlink page](#9a-starlink), and only there. The mode of the [pedal](#9b-pedal): 92, on a wide screen 120 |
| Clock | 38 bold | In a pill of 128 x 52; at most 116 wide, a wider font gets smaller |

- At most three sizes on a screen, besides the side bar and the keys. Only the lyrics have two more: 60 bold for the line
  that is sung and 44 for the others. The Starlink page is the other exception: it is a panel of instruments, and the size
  of a number says which one it belongs to. The first page of the pedal has the mode in one large size of its own.
- No text is smaller than 31 px, in the settings 28. If it does not fit, use fewer words, then an
  ellipsis.
- The figures of a clock or a running time stand in cells as wide as the widest figure.
- No hit area is smaller than 90 px (the drawing may be smaller), a key of the keyboard 87. Main
  controls have 104. 27 px between controls where there is room.
- Content goes from x 168 to 32 px before the right edge. Title centre at y 64, first content at y 136.
  24 between tiles, 32 between groups.
- On another height: at least 20 px for text and 48 px for controls.
- One finger, one tap. The font is Inter, from the package `fonts-inter`, in Medium and Bold. Light
  is for numbers and words of 52 px and more on the Starlink and pedal pages; where its file is missing they are Medium.

## 3. Colour

| Token | Day | Night | Use |
|---|---|---|---|
| `background` | `#E9E9EF` | `#0B0A17` | The page, and the strip beside an app (always the night one there) |
| `surface` | `#FFFFFF` | `#242144` | Rows and cards |
| `key` | `#FFFFFF` | `#2B2752` | Keys and plain buttons, always with an `edge` |
| `surface_hi` | `#D6D6DE` | `#443D86` | What is chosen |
| `edge` | black 10 % | white 14 % | Edge of keys and glass, lines between rows |
| `text` / `text_dim` | `#000000` / `#55555A` | `#FFFFFF` / `#BEBEC4` | Main / second line |
| `accent` | `#5B45D6` | `#A39BFF` | What can be tapped, what is chosen |
| `danger` | `#C21A12` | `#FF6B62` | Red text and signs: missed calls, faults. Not on a key or a chosen tile |
| `danger_fill` | `#C21A12` | `#D92D23` | Red button with white words: ending |
| `call` | `#E9E9EF` | `#0B0A17` | The ground of a call, under the curves |
| `ok` | `#187034` | `#34C759` | Green text and signs |
| `ANSWER` | `#187034` | `#187034` | Green button with white words: answering |
| `warning` | `#825400` | `#F7B731` | Warnings |
| `amber` | `#F7B731` | `#F7B731` | The assistant is at work |
| `badge` | `#E0261C` | `#E0261C` | News, with white numbers |

- `text` on every plain ground: at least 7:1. All other text: at least 4.5:1. Unit tests enforce this.
- Red only for ending, missed calls and faults. Green only for answering. Amber only for the assistant
  and warnings. No coloured text on a chosen tile: plain text and a sign.
- The curves of the home picture are behind every page of ours but Starlink and the pedal: 20 % strong behind lists and small text, 50 %
  behind a call. Cards are solid, so that nothing shows through behind their words.
- Glass is a flat, see-through fill with a thin light edge. There is no live blur.
- Status is never colour alone. Day and night cross over once, in 400 ms: the grounds fade, and words and
  signs change in one picture, when the new colour is the clearer one.
- Night is the default (`shell.theme = dark`), for the Android apps as well. Day, and Auto, which follows the
  car's night signal, are choices in Settings > Display. What the owner chose there stays.

### Under the finger

| Ground | Over it |
|---|---|
| App icons and other bright grounds (luminance above 0.18) | black 28 % |
| The assistant's icon | black 35 % |
| Dark grounds | white 18 % |
| Rows, keys and chosen things by day | black 18 % |
| A sign without a tile | a circle of 112 px, in the side bar 90, white 18 % at night, black 18 % by day |

- Pressed against normal is at least 1.35:1. Where the table would give less, as on the red button and
  on a very dark app icon, the other of black 28 % and white 18 % is used.
- It is there in the picture that hears of the finger and stays for 100 ms at least, also when the finger
  is gone already. Then it fades in 133 ms. The action runs at once.
- A finger that slides off leaves the control normal at once and does nothing. No ripple.
- Controls get this from `widgets::press`.

## 4. App icons

| App | Tile, top to bottom | Glyph |
|---|---|---|
| Destination | red `#F2404E` to `#A80F26` | white pin with a red flag |
| Waze | light blue `#5AD6FF` to `#25B4EC` | white smiling speech bubble on two wheels |
| Google Maps | white to `#E6E9F2` | pin in four colours |
| Spotify | near black `#23262B` to `#0C0D10` | green disc `#1ED760` with three dark waves |
| YouTube | white to `#E6E9F2` | red screen `#FF0033` with a white sign to play |
| Phone | green `#27B25C` to `#0B6E34` | white handset |
| Assistant | purple `#9478F8` to `#4632C8` | two white stars |
| Settings | blue grey `#7F86B4` to `#434871` | white gear |
| Starlink | black `#1B1C22` to `#000000` | white satellite above the earth, no mark of the company |
| Pedal | night blue `#242A52` to `#0B0E22` | white gas pedal under a light blue curve, no mark of the maker. There only while its switch in Settings is on |

- Assistant, Settings, Spotify, Starlink and Pedal have an edge of 1 px, white 22 %, because they are close to the
  colours of the home picture.
- App colours are the same day and night.
- Icon source: a PNG the owner put in the icon folder, else our own drawing. Other Android apps have the icon
  that Waydroid saved. Never download icons.
- 170 px on the home screen, 80 px in the side bar. The form is a superellipse with exponent 5, and what
  lies on it under the finger or around it has the same form.
- The tile gets darker from top to bottom, with a light of 1 px along the top (white
  22 %) and a soft shadow. A plain sign has 54 % of its width; the drawings of Waze, Google Maps,
  Spotify, YouTube, Starlink and Pedal have their own size. An app with its own picture gets a plain tile
  in the colour of the picture's edge.
- Every sign is our own drawing on a grid of 24: stroke 2, round ends, round corners. It is made once per
  size and kept as a texture. No file of a brand is used, and no mark of a standard: Bluetooth is a phone with waves.
- The contact sheets are in `crates/carlink-shell/assets/icons`. After a change draw them again with
  `cargo test -p carlink-shell --lib contact_sheets -- --ignored` and look at them.
- An app that is not there says so when it is tapped ("Waze isn't available yet").

## 5. Side bar

148 px wide, a glass panel with everything centred at x 74. From top to bottom: the arrows for the
other size of the picture (only when the car offers one; they run from top left to bottom right,
outwards in the small size and inwards in the big one), the clock, signal and Wi-Fi, four fixed apps,
the next turn, End or Back, Home. Each has a place of its own on every screen and beside every app: when a
turn, End or Back comes or goes, nothing else moves.

- The clock is the assistant's button. While the assistant works it is an amber pill with a microphone.
- Only what is known is shown. A signal that is not told has no bars, and Wi-Fi moves to the middle; one
  that drops out stays for 30 s. Without a phone there is a small crossed-out phone. Without internet
  Wi-Fi is crossed out.
- The four apps are Waze, Spotify, Phone and Assistant until the owner chooses others. They never move by
  themselves. Icons of 80 px, centres at y 238, 330, 422 and 514, hit areas of 148 x 92.
- The app in front has a mark of 6 x 40 px in the colour of `text` at its left. One without a place in the
  bar shows small (28 px) inside the sign of Home, because it was opened from there; nothing else changes.
- Spotify is the built-in player, as on the home screen. Its icon opens the song of Spotify or the start page,
  also while the phone plays something else; "Phone audio" is behind the small player on those pages. The Android app is an entry of its own and can have
  a place too.
- An app that is not installed leaves its place empty. It is back there when it returns.
- The next turn has the room from y 560 to 676 (see "Next turn"), End or Back the 90 px from 676 to 766, and
  Home, a main control, the 104 px from 778 on. The 12 px between them take no tap, because one tap ends a call.
  The red button of End is drawn 80 px high, clear of the turn. Where one of them is not there its room stays empty.
- Back is there only over an external app. Our own deeper pages have a round Back at the top left.
- Holding Home over an app opens the sheet to type into it.
- The bar stands on what is behind the page beside it: the picture of the home screen, the colour of the song, or
  the quiet curves. Beside an app it stands on the plain ground. Its pills all have the same ground.

An app that is tapped beside another one has its mark at once. End and Back share a place: it takes no tap for
0.6 s after it changed from one to the other. The clock shows "--:--" until the car or the network has set it, and
Wi-Fi is crossed out only when it is known that there is no internet.

### Next turn

It shows only what the navigation app tells, while that app is not in front. Beside every other app it is
there, together with Back, and beside the other map app too.

- **In the side bar**: a ground of 132 x 112 px at y 618, an arrow of 66, the distance in 42 bold with its unit
  in 31. No name of a road: there is no room to read one. The whole room of 148 x 116 takes the tap, which
  opens the map of the route. Not there: beside the map that gives the turn, beside any map while nobody knows
  whose turn it is, and while apps are arranged. During a call it stays, above End.
- **Beside an app** it is there and gone at once, without a fade, and the bar is drawn again only when its arrow,
  number or word changes.
- **On the home screen**: one line above the icons, y 8 to 82, from x 168 to the right margin: the arrow (64),
  the distance (52 bold), the road (38), and at the right what is left of the drive (34). It covers no icon and
  no badge. A card at the top (a call, a destination) takes its place, and so does arranging apps.
- **Arrows**: our own, on the grid of 24, with a stroke of 3.2 so that they are read in a glance. The road
  one leaves is there at 45 %. A roundabout is a closed ring with the way in at the bottom and no
  arrow, because where the exit is on it is not known. The number of the exit is in it (at least 31 bold, up to
  9), and on the home screen "Exit 2" or "Roundabout" stands before the road. The destination and the rest of the drive have the flag.
- **Not known**: no direction, no arrow: "Next" and the distance. No distance: the arrow and "Next". No turn:
  the flag and the rest of the drive. Never guess left or right.
- **Distance**: steps of 50 ft below 1000 ft, then 0.1 mi, from 10 mi on whole miles. Metric: 10 m below
  100 m, 50 m below 1 km, then 0.1 km. "Now" at the turn itself. What the app calls 0.1 mi stays 0.1 mi.
- **Only a time is left**: in the side bar "80 min", from 100 min on "2:05 h", and the clock without AM or PM.
- **Road**: whole, then with short words ("N Demo Blvd"), then only the first of several names, then an
  ellipsis. "then" and the road after it only where both are whole.
- **Without a turn for a moment** the ground stays for 3 s with the icon of the map and no number, because an
  old one is worse than none. Then it fades. After the arrival it goes at once, and a
  route that ended behind its map leaves nothing.
- A new turn or number is simply there; only the ground fades.

## 6. Home

- 5 x 2 icons in the wide size, 4 x 2 in the small one. The name stands below in a dark pill.
- The order is one list for both sizes. More apps make more pages; swipe, or tap a dot.
- A badge at the top right corner counts news, "99+" at most.
- The background is a still picture of our own: large smooth curves in violet and blue.
- No cards beside the grid. The next turn is a line above it.

| Gesture | Result |
|---|---|
| Tap an icon | The app opens, see below |
| Hold an icon 550 ms | Arrange mode; the held icon is already picked up |
| Drag in the grid | Other icons move aside; drop to place |
| Hold at a side edge 600 ms while dragging | Goes to the next page |
| Drag to the side bar | A copy goes there; the grid keeps its icon. In a full bar it replaces the app under the finger |
| Drag inside the side bar | The others make room |
| Drag off the side bar | Takes the app off the bar |
| Tap the minus badge | Hides the app from the grid. In the side bar the whole icon takes it off. Each of the two ignores another tap for half a second |
| Tap a hidden app | Puts it back at the end |

- While an icon is in the hand the side bar looks as it will when it is let go: a pale icon in a line of
  4 px in the accent colour is where it lands, and the words in the top bar say what happens.
- Outside arrange mode a drag on the side bar does nothing, and a tap opens at once.
- A call drops nothing: what was done until then is saved. The assistant leaves the icon in the hand.
- A top bar shows Undo and Done. 20 s without a touch end the mode and save, a call as well.
- Settings and Phone can be moved but not hidden. Settings has "Reset app layout"; until its page is left the same
  row takes that back with "Undo reset".

**While an app opens** our screen stays at first and takes no more taps. If the app is not in front after
150 ms, one picture fades in, the same for every app:

- The icon, 170 px, a little above the middle. It settles in from 90 % within 0.4 s. A quiet light in the
  colour of the app breathes behind it, once in 3.4 s. Below it the name (Heading, bold), and a bar of
  340 x 8 px in the same colour. No spinner, and nothing else.
- The ground is the night `background` with 5 % of that colour. It is dark by day too, like the strip beside
  it. An app from Android gives its colour with its own icon; a colour that is too dark is made lighter until
  the bar has a contrast of 4.5.
- **The bar is honest** (`progress.rs`): it moves on with what is known (asked, Android is there, in front, has
  drawn), and in between with the time that this app usually takes, learned from the last openings. It
  never goes back, slows down softly, and is full only when the app is there. Then the picture fades into the app
  in 0.2 s, while the icon grows a little.
- **While it loads it never complains and never asks.** No "taking longer than usual", for no app. Only while Android
  starts one line below the bar says "It opens by itself".
- When it really failed, light and bar go, and it says "YouTube did not open", the reason if it helps, and
  offers Try again and Home. That is when the daemon says so, or after 45 s (100 s for the start of Android).
- Another app that is tapped meanwhile takes over the picture in 0.24 s, with a new bar, also when the first one is in
  front already and still empty. The same app tapped again changes nothing: its bar and its time go on. Only after
  a failure it begins anew.
- With "Reduce motion" nothing settles, breathes or grows: only the bar moves, and the pictures fade.
- At most 30 pictures a second, 15 while Android starts, and none when the car does not show our screen.

The side bar stays usable all the time: Home, or opening another screen, calls the app off. The picture is the same
when the assistant, the phone page or the last drive opens the app, but it never covers a call: then a note
says that the app is getting ready, and the picture comes when the call is over. An app that starts behind our screens has none.
Once the app is in front, the picture stays for at least another 250 ms, until the compositor has changed the windows. An app that
had to start from nothing keeps it until it has drawn, for about 25 s at most, and a page of the browser (YouTube, the
Starlink account, a sign-in) until one sees something of it, for 12 s at most. One that is ready is never held back.
From one app to another there is a picture only while the new one is in front and still empty. It is there at once then,
without fading in, because our own screen would shine through. Until then the first app stays, and the new one is marked in the side bar.

## 7. Our screens

- **Player**: the words, the buttons and the progress on the left, the cover on the right. Behind it
  one plain dark colour from the cover, dark enough for white text. Dark by day too, and the side bar with
  it. Artist and album are links. A dim line below them says where the sound comes from: "Liked Songs, in the car", "Your queue",
  "Similar songs", "Playing on Kitchen", or "On Kitchen" while it pauses there. "Up next" and, beside it, "More" are round buttons of 104 at the top right. A pill at the
  top left shows a sleep timer that runs. An episode has steps of 15 s beside Play, and the one before, the speed and the next one
  below. While the music plays on another device, one button "Play here" stands in the place of the lower row.
- **What can be done** (More, or the three dots of a song) is a list of rows of 104: a sign, a name, and at the right what holds
  now, or an arrow to a page. The cover and the name of what it is about stay on the left. The player itself gets no more buttons:
  everything else is one tap away here.
- **A control is there only where it works.** The player and Spotify say what they can. What Spotify refuses is said once in
  plain words and is then gone until the next sign-in. Nothing is greyed out for that. Only a song that Spotify does not offer
  any more is faint; the first tap says so, a second one tries it.
- **A page of a list** has its cover and its name at the left, "Play" below them, then up to three signs: shuffle, and radio or
  More; the one that saves stands beside "Play". One or two signs are pills with their words, three stand bare. More comes only for two things or more.
  A line below the cover that is too long goes on two lines, so that its number is never cut, and the cover is a little smaller. The name
  that was tapped stands at the top until the page is there, also when it does not load. The songs are rows of 110 in one card, with a plus for the queue and three dots.
  A long list has a field "Find in this list" and a sign for the order above its songs, and says at its end when the rest did not
  come, with "Try again".
- **Up next** has the queue first, with a cross and a grip on each song, and "Clear" beside its name.
  After "Clear" a message has "Undo" for 8 s, which puts the songs back in their order. The song under the finger
  stands where the finger is, and the others make room. Below it is what the list brings.
- **Lyrics** stand on the ground of the player. The line of now is white and in the middle, all others are equally dim, and the page goes
  on with the song. A tap on a line goes there. The words are never kept.
- **One of several** (sleep timer, speed, order, device, quality) are rows of 104 with a tick at the one that holds. A
  tap moves the tick at once.
- **Music lists**: tabs at the top left (Home, Recents, Search, Library), a small player with the title at
  the top right, tiles in two columns, songs of a start page in two columns in the wide picture and in one in the small one,
  shelves of covers, arrows at the right edge. A cover that is cut has no name, and the line below a name
  is left out when it only repeats the shelf or the kind. A missing cover is a grey tile with a note. Lists follow the finger and roll on; a touch
  that stops a list does nothing else. The accent colour marks what plays, with four bars over its cover
  or in place of its number: of different heights while it plays, low and even while it pauses. They stand still. What is heard of an episode is a short bar
  beside the time that is left. A list that goes on fades into the ground at the lower edge. By day and by night like every other screen. The library has a chip for each kind, and a sign for the order, which has the words of the page "Sort by" and is lighter when
  an order was chosen. The pill of a tab leaves the same room at both sides of its word. Search shows the
  last searches, each with a cross that forgets it.
- **Every list** follows the finger and rolls on like those of the music: calls, contacts, the numbers of a
  contact, places, fuel stops, videos and the apps for the side bar. The arrows stay, and bring the row that was cut
  to the top. Only the pages of the phone have none: a bar of 6 px at the right edge shows how much there is, while
  the list moves and for 0.9 s after that. A finger that moved a list or stopped one taps nothing, and neither does a row of which less
  than 90 px are seen. Back from the numbers the contacts are where they were left.
- **Phone**: four tabs over the width of the content, each with its sign and with the same room around its words: Favorites, Recents, Contacts, Keypad.
  It opens on Favorites, on Recents when the iPhone has no favorites or a call was missed, and else on the tab that was
  tapped last. Nothing stands in boxes: people on the quiet curves, one below the other.
- **People** are a round picture with the first letters of the first and the last name, white and bold on one of
  eight calm colours that run a little darker downwards. A name always has the same colour. None of them is a red or
  the green of Answer, and white has at least 4.5:1 on all. A number, "Office" and other places have a grey picture
  with a person. Where the phone has a photo of somebody it takes the place of the letters, in the same circle: a
  square from its middle, of a tall one nearer to the top. Photos are read after the lists and a few at a time, so
  that the lists stay fast; until one is there the letters stay, and nothing moves when it comes. A changed photo
  comes over the old one. Two who share a number do not share a photo: letters are better than the wrong face. The
  sizes: 76 in lists, 160 or 210 on Favorites, 220 on the page of a contact, 164 in a call (128 above a
  name on two lines), 108 on the card of a call and 96 on the small one over an app.
- **Favorites**: pictures of 160, three beside each other and five in the wide picture, 320 from row to row. Below
  each the name (38), on two lines if it is long, and which phone rings (34, `text dim`). Those that fit in one row have
  pictures of 210. One row and two stand in the middle of the page, more begin at y 180. One tap calls.
- **Recents**: one column, rows of 100 with a picture of 76, the name, and below it the sign for the way of the
  call (36, a line of 4) and which phone it was, or "Incoming", "Outgoing" when that is not known. A missed call has name
  and sign in red, and always says so: "Missed, Home". At the right the time, "Yesterday", the day of the week, or the date after a week. Calls with the same
  person after each other are one row: "Mom (3)". Lines begin where the names do.
- **Contacts**: a round field to search, the same while one types, then with a cursor; then the names under their letters. The letter of the names at the top stays
  in sight until the next one pushes it away; it takes no tap for the name below it. The strip at the right edge is
  110 wide for the finger: a letter for every third, all equally far, with a dot between. The finger slides over it, the list follows
  at once, and a circle of 150 in the colour of `text` beside it shows the letter. The strip lights that letter, or the
  dot where it would be. It never calls. One number is called at once; "2 numbers"
  leads to a page with the picture (220) and the name at the left and the numbers at the right.
- **Keypad**: round `key`s of 130 with their letters in the left half, 170 x 150 from one to the next. In the right half
  the number (52), who has it, the green key (150) and, only with a number, the key (110) that takes a digit away and goes
  on while it is held. 0 becomes a plus after 0.5 s, only as the first sign.
- **Nobody to show**: a sign of 108, a title, one sentence, and one button if something helps, in the middle of the page.
  Pale shapes keep the places while the iPhone is asked, 30 s at most, and what comes stands where they were. For half a second after a page came by a tap, moved by itself, or
  shows somebody else in the same place, a tap calls nobody. After "Ask again" it says "Asking your iPhone" until the
  answer is there, 45 s at most. The title is what is known: "Recents are not shared", "Your iPhone sent no recent calls", or, when the
  list was read, "No recent calls". The sentence names the switch, and the way to it is in Settings > iPhone.
- **Call**: the curves at 50 %, without boxes, the name large in the middle, below it only the running time ("00:10"), or a word
  while it does not run ("Calling…", "Ringing…", "On hold", "Incoming call"). Above the name is the round picture of the other side, photo or letters; the card of a second
  call takes its place, and the words stay. A long name takes two lines, and the time keeps 74 from the second one.
  Below that one row of round buttons of 150 with their names (38), at most 300 apart: End first, filled red, then
  Mute, Keypad and Add Call; with two calls Swap is in its place. Where the phone link cannot add a call, that place
  has Hold, or is not there. They have
  a thin line of 2.5 and no fill; one that is switched on is filled with `text`, its sign in the colour of the ground.
  One that does nothing now stays in its place at 35 %.
- **Below the time of a call** at most one quiet line (34, `text dim`): who is on hold, else "The sound is not coming
  through here" once that lasts 3 s. Where it is instead is not known, so it is not said. The filled pill "Sound to car"
  brings it back. Mute is off (35 %) meanwhile: the microphone that is heard is not ours.
  When the car's own Bluetooth seems to have the call, nothing is wrong: the line is "Your car has the call", and the
  pill is not filled and says "Sound here" ("Here" while a second call waits).
- **A call whose phone is out of reach** stays, up to a minute: "Connecting again…" in the place of the time, "The call
  may continue on your iPhone", and one plain button, Close. It is not red: it ends nothing on the phone. In the side bar
  a plain handset stands in the place of End and opens this page. When it happens beside something else, one note
  says it: "Call connecting again. Check your iPhone".
- **What a call needs less often** stands as thin pills at the top right: where the sound goes, End all,
  and Hold where the phone link can do that.
  "Sound to car" is filled while the sound is on the phone. While a second call waits its card has that place:
  they are in the row then, the sound as "To phone" or "To car", and the keypad is not there.
- **Add Call** opens the pages of the phone while the call goes on. The way back to it is a round button in the
  accent colour at the left of the tabs, as high as they are, and End is in the side bar. Whoever is chosen is called at once, and the first
  call goes on hold. Until the phone has begun with the new one all buttons are off: End could mean the first.
  A call that rings, and the end of the first one, close these pages.
- **A call that rings**: Decline in red at the left, where End is later, and Answer in green at the right, in
  this order on every card too.
- With the keypad open the keys have the left half, and name, End, Mute and Keypad the right one.
- Tabs are always all there, also when a list is empty: nothing moves under a finger.
- Two columns run to the right margin when the list has no arrows. The phone has only one.
- **Fuel stops**: the distance, and "Closed" in the colour of a warning when that is known. Closed ones come
  last. An open page asks again when its list is five minutes old.
- **Settings**: one column, one level per page. A row is 104 high; the first page makes its rows lower, down to
  90, before it moves under the finger. What acts at once on the
  thing a row names has a button of 230 by 76 at the right ("Waze", "Restart"), and only the button takes the tap.
  When something is lost by it, words below the name say what, and the button turns red: "Tap again".
  Display > Side bar is the way without dragging: the four
  places on the left as in the bar, the apps beside them; tap a place, then an app. "Empty" takes
  the app off: the others move up and the free place is chosen. The page of the iPhone tells how the last read of the
  contacts, the favorites and the recents ended, and names the switch of a missing one. "Ask again" reads them
  at once; until the answers are there it says "Asking" and takes no taps.
- **Settings > Wi-Fi**: as on the phone. The switch, and below it the network in use with a check mark; then "My
  networks" and "Other networks", the strongest first; "Other…" is for one that hides its name. A row has a lock,
  the arcs of the Wi-Fi sign as bars and a chevron. The second line says only what is not as usual: "No internet yet",
  "Joining…", "Not in range", "Wrong password". A row leads to the page of its network with Join and Forget, which asks
  for a second tap; a new network with a password leads to the field at once. "Join" is grey for a network that is not
  in range, unless it hides its name. A known one is always tried with its saved password; after "Wrong password" there
  is also "New password". While the car moves there is Join, but
  no keyboard: "Stop the car to type the password."
- **Password**: the field in the bar beside the circle, "Show" next to it, and the words about it below: what is
  missing, that it is joining, or what went wrong. After a wrong password the typed one stays, to be corrected. It is
  gone when the page is left. The key that confirms says "Join"; it is grey until
  the password can be one, and while the network is joined. Meanwhile the waiting sign stands beside "Joining…".
- The first page of the settings and the list of the networks have no arrows; they move under the finger.
- **Search**: a field of 100, three suggestions at most, keys at least 87 high. Chips are Fuel, Home and
  Work; recent destinations are rows with a clock.
- **Set up with your phone**: title and code in the frame of every screen, the steps beside the code. What
  went wrong and the button that helps stand in the place of the code.
- **What was just tapped shows at once**: pause, like, shuffle and repeat, a saved list, a song taken out of the queue,
  the speed, the timer, the device and the sound, before the player has answered; after a failure, or after
  4 s without an answer the truth is back. A finger on the time bar moves the knob, and the song goes there once,
  where the finger is lifted. 160 px above or below the bar nothing happens.
- **Buttons of a call** take no tap for 0.6 s after they changed their meaning; only End and Answer do, not End all.
  End takes none for 0.6 s after one of two calls went away, nor before the phone has said what became of the last
  tap on it: a second tap would end the other call. After a tap that
  moved them, as on Keypad, none does. One tap on Answer or Decline is
  enough. "Calling" is there with the tap, and nobody else can be called until it began or failed. A single call on
  hold says "Resume it on your iPhone", and its Mute is off.
- When the iPhone keeps refusing the link for calls, one calm note says where to look, once. The page of the iPhone
  has "Refused by your iPhone" and, below the list, that the truck's own Bluetooth may hold it and what to do. "Connect"
  at its top right asks at once and says "Asking" for 6 s; while the page is open it is also asked every 12 s, for
  3 minutes. The note does not come again before the link has worked.
- Spotify has "Sound" (quality, same loudness, similar songs) and "Recent searches" with "Clear", each only while there is
  something behind it. A new quality counts from the next song on, and the page says so.
- Driving has "Play music at startup" below "Pick up where I left off". Neither needs the other.
- **Places** has the switches "Suggest places" and "Look up street names" (off at first; it says what is sent, and rests
  while places are not suggested), "Delete learned places" (a second tap) and one row for each place, those
  with the most drives first. What only looks like Home or Work has a question mark and "Confirm". The page of a place
  says what it is, its name, whether it is suggested, from how many drives it is known, and deletes it.
- To forget a phone takes a second tap within 5 s: the button turns red and says "Tap again to forget".
  Below it stands what goes along: "Its contacts, photos and calls are deleted here too.".
- No volume buttons: the car's own knob does that.

## 8. Cards

620 px wide, 16 or 24 px from the edge. An incoming call over our own screens runs to the right margin and
is 176 high, with its buttons beside the name; 210 for a second call. A name that does not fit takes two
lines, and "Incoming call" goes. The picture of the caller stands before the name; over an app it begins where the
button below it does. The phone screen has its own buttons for a first call, so no card. An icon
of the home screen that a card touches is left out with its name.

- **Assistant**: only over our own screens; at the bottom, up to the right margin, three lines at most, with
  Close. A long answer shows its end, after an ellipsis. Over the buttons of a call it has two lines.
- **Incoming call, arrival**: at the top, with buttons of the full width. They may cover an app until
  they are answered.
- **Usual place** ("Going to Work?"): over a map only, in the same place and form. Go, up to two other places beside
  each other in the letters of the second line ("Home?" while that is a guess), and "Not now". The second line says
  why: "As usual at this time" or "On your usual way" with the distance, or that it is a guess and what Go saves. It
  goes by itself after 20 s, and never lies over a route, a call, the assistant or another card. For the first 0.4 s
  it takes no tap: the finger was on its way to the map.
- **Message**: two lines and two messages at most, 4 s (8 s with "Undo"), to the right margin; 620 px over an app, and there only
  when it is a warning or an error. It says what happened and what helps, never why in the words of a program. On the phone
  screen with a call only one, and never over its buttons.

## 9. YouTube

Tapping YouTube opens the real website in its own window, not a control screen of ours.

- Always dark, day and night. The full site, touch enabled, scaled so controls are finger-sized.
- The window fills everything beside the side bar.
- **Full screen** is the picture alone, whole, black around it, for Shorts too. One round button of 104 px
  leads there: in the upper right corner of the picture, beside a Short, moved to where it covers no words and no
  button of the site. The side bar goes at once; a tap on
  the left edge brings it back for five seconds. A tap on the picture shows one row at the bottom for four
  seconds: play or pause, the position, and for a Short the switch "Autoplay". It lies between the two places
  of the side bar.
- **The way out** of it is a round button of 104 px at the upper left (x 168, y 24). It never goes; while the row
  is away it is a little fainter.
- **A Short** follows the finger 1:1 and settles with the spring of a page (section 13): over 30 % of the height,
  or with a fast swipe, on the next or the previous one, else back. At an end of the list it gives way a
  third. The picture beside it is the still one that the site has, else black.
- **Autoplay**, off at first: the next Short comes when one has played to its end, else it repeats. The same
  switch is in Settings > Apps, below YouTube.
- **Back** goes one page back and the list keeps its scroll position. In fullscreen it first leaves
  fullscreen. On the first page it goes to our home screen. Playback continues when leaving with Home.
- Tapping a text box on the page opens the keyboard by itself.
- Sign-in is optional and is done by the owner on the page.

## 9a. Starlink

The page of the dish looks like the screen of a control room: light, thin numbers and scales on black. It has **no cards
and no curves**, and its ground goes on behind the side bar. The code has the exact measures: `ui/starlink/`.

| Part | Night | Day |
|---|---|---|
| Ground | `#04050A` | `#F4F5F9` at the top to `#E3E6EE` |
| Words, second words | `#FFFFFF`, `#AEB5C6` | `#000000`, `#4B5162` |
| Data | `#9CC4FF` | `#1E58D6` |
| Blocked or lost | `#FFB02E` | `#B05A00` |
| Good, and the best aim | `#34C759` | `#187034` |
| Hairlines and ticks | `#BED0FF`, 7 to 85 % | `#141C32`, 7 to 85 % |
| Tabs, button, sign of news | `#12151F`, chosen `#343A4C` | `#FFFFFF`, chosen `#D6D9E2` |

- **Two views**, with the tabs of the phone and the music. Neither scrolls. "Open account" is always there: at the
  right end of the same row, and without the dish as the main button of the page.
- **Warnings** are a round sign between the tabs and the button, and a tap leads to their list. It is amber when
  something is wrong. For mere news it is as quiet as the tabs, with an "i" in a ring. In the small picture it
  has only room for their number: beside the state stands the name of a single one, where that fits, or how many notes
  there are besides the warnings.
- **Overview**: at the left a sign, one word and one sentence for the state, and how long the dish runs. The sign is
  no green point while something is in the way or 20 % of the pings or more get lost. Below stands what the sky is
  like, as a number (92 light) or in a few words (60 light), then where, and for how much of the time. The sky is
  called clear only when the dish has looked at it. The dome is in the middle, the graphs at the right.
- **The dome** is the sky over the dish, seen from the south and from above. It is a flat lens, no half ball, so that no
  place of the sky hides another one. What was seen clear is blue and full of points of light, what is blocked is amber
  with a line in the colour of the ground around it, and what was never seen lets the ground through. One blocked cell
  alone stays a visible point. Less than half blocked is a paler amber, and never one mixed with blue. The words do not
  say "nothing in the way" while there is any amber. The scale around it has an amber arc in the directions that are
  blocked. N, E, S and W, the beam and the ring for the aim are there only when the top of the map is known to be north,
  and only then, and with enough of the map, is a direction named. Without that knowledge all ticks are equal and the
  dish lies flat.
- **Graphs**: one column for each step of five seconds, with nothing put together or smoothed. The column is the mean
  with a bright cap, and the paler part above it the peak, which still has 3 : 1 on the ground by night: with the bursts
  of a usual household the peaks are nearly all there is to see. The delay is a line, and lost pings are amber columns
  in it, as high as the share that was lost: a dropout (more than half) in the full colour, with a glow where the next
  one is not near, a smaller loss (15 % or more) paler. Dropouts are marked on the rulers of download and upload too.
  The words have the same mark. The ruler has a tick for each minute. The top is a round number that suits the highest
  value. All edges lie on whole pixels, and a new step moves all columns by one place; only a new scale glides.
- **Details**: round gauges for power and signal with the ends of their scales, power with its peak and its rate, as
  "1.6 kWh a day". A bad signal has the sign of a warning in its gauge, with a percentage or without. Then a compass and
  the height of the aim, and below them the other numbers and the warnings in columns under hairlines. If there are more
  warnings than room, a tap shows the next ones. In the small picture the numbers are a list with two sides, and a tap
  turns it over.
- **Compass and height**: the white arc on the compass shows how far off the direction may be, and is not there when the
  dish does not tell it. Above 10 degrees the beam on the dome is wide and soft, and its ring is broken. The green arc
  on the edge is the best aim. The same green mark stands before the words for it, and there is no arc without such
  words. What to do is said with verbs, "Turn 20° right, raise 12°": "up" is always the height above the horizon.
- A number that is not known is "–", as pale as its name and never 0. Its gauge is not lit. While the dish is looked for,
  the page stands already. Units stay at one place, so that a new number moves nothing. Speeds are in Mbps, and
  in Gbps only from 1000 on.
- Without the dish: an empty sky, what can be the reason in plain words, and that the account still works.
- **What moves**: needles, the beam and the arcs of the gauges glide for 300 ms, a new map comes in 300 ms, the point
  of now is brighter for 400 ms after a new step, and when the page opens the lights on the dome come from the top to the rim
  in 500 ms. Numbers change at once. Nothing moves without an end, and with less motion nothing of this moves.
- **The account** is the website, as large as YouTube's, dark where the site can be. A bar at the right edge has
  the start page and "load again", both 90 or larger; it goes away while the page moves down.

## 9b. Pedal

The unit at the gas pedal. One idea carries the page: a large, quiet curve that bends when the mode or the level
changes. It is a picture and no measurement, so it has no scale, no numbers and no line for the vehicle without the unit.
The ground, the light letters and the thin lines are those of [Starlink](#9a-starlink). The code: `ui/pedal/`.

| Mode | Night | Day |
|---|---|---|
| Eco | `#46D0C8` | `#006A68` |
| City | `#68A6FF` | `#1254CC` |
| Sport | `#B08CFF` | `#6436C8` |
| Sport+ | `#FF70B2` | `#B21264` |

- The colour of the mode is on the curve, the level, and the mark of what is chosen. Nothing else has it; it never
  stands alone, because the mode is also written.
- **From top to bottom**: name and state, the curve with the mode in its lower corner, the four modes, the nine levels
  between minus and plus, the favourites, the last words. From 1700 px on the favourites stand beside the curve.
- **Asked, not yet confirmed**: a thin curve and a hollow mark, and "Asking" with an open ring at the top. Only what the
  unit confirmed has the thick curve, the filled mark and the full dot. Nothing spins. When the unit does not confirm, all
  goes back, and one amber sentence says so. It goes when it is not true any more, at the latest after 12 s.
- **The unit does not answer**: the curve lies flat, the controls stand there pale and take no tap, and two short sentences say
  why and what to do. Out of reach, or while the search waits for music from the phone, there is "Look for it now"; opening
  the page does the same. No mode is shown that nobody confirmed. The same while the commands of the unit are not known.
- A tap is enough for everything. A finger may also move over the levels; it is asked once, where it is lifted.
  A finger counts for the mode it came down in: when the mode changes under it, nothing is asked.
- The star keeps what is set now, and drops it again. A favourite is one tap. Six have room.
- "Lift off the gas before you change this" is a hint in quiet words, no lock. It stays below an amber sentence.
- **Adding** has three steps: the unit, its six digits on keys like those of the phone, its name. Back keeps what was typed. The
  digits are in no log. Too few of them: how many are missing is said at once.
- Every page behind the first has Back and a cross; the cross leads to the first page. Until there is a unit there is
  no such page, so the cross is not there, and "Add a device" is the first page.
- The lights and the control lock of the unit are listed only when its commands can do them. "Pedal lock" is always
  there with its state in a word, and leads to [its page](#13b-the-pedal-lock); Back leads to the options again. With all seven rows the list just fits.
- **My devices:** a unit that is or may be locked says so, and "Remove" is only an outline that takes no tap. One that may
  still have the curve of a trial or of the lock says "May not have its own curve now" before the second tap.
- **What moves**: the curve and its colour glide for 300 ms, the mark of the mode comes from 48 px away at most. With less
  motion both are there at once.

## 10. Android apps

Waze, Google Maps and Spotify draw themselves. We only give them the room beside the side bar and a
density of 270 dpi at a height of 882, times the size chosen in Settings.

Settings > Display > Map quality has Auto, Sharp, Balanced and Smooth. With Auto the line below its name says where
it is, "Automatic, now 70%", and nothing else tells of it. When the map gets another sharpness while it is in
front, its opening picture is over it for about two seconds. Texts and buttons keep their size.

Android is told to be dark or light like our screen: once at its start, and when day or night has lasted 5 s.
While a route may run it waits, because an app may build its screen anew: Waze then changes when it is in
front with its plain map.

## 11. Microphone for typing

- One microphone button, next to the keyboard wherever text can be typed: YouTube, Destination, contacts,
  Waze and Google Maps.
- Press once: tone, the button turns accent, "Listening". Words appear in the text box as they are spoken.
- It stops after 2 seconds of quiet, on a second press, or on Stop. The text stays for editing and is **not**
  submitted by itself.
- With no text box selected on YouTube, it uses the search box and replaces what was there. In a selected
  box it adds at the cursor.
- This is typing, not the assistant: nothing said is answered or acted on. The assistant button and this
  button are never both active; starting one stops the other. A call stops it.
- Never into a password box. The words are not logged.
- Problems say what to do: "Can't hear you. Check the microphone.", "No internet. Use the keyboard."

## 12. Words

Plain, short, sentence case. Say what happened and what to do: "No internet. Starlink may still be
starting." Never show codes; put them in Settings, under Details. "Android", "daemon" and "backend"
are not words for the driver: an app is getting ready. Buttons keep one name throughout:
Go, Search, Done, Not now, Undo, Close, End (beside a text field End call). The key that confirms says what it does: Go for a
destination and for text typed into an app, Search for music and videos, Done for a name.

## 13. Motion

| Event | What moves | Time |
|---|---|---|
| One level deeper / back | The new content comes 40 px and fades in; the old one is cut. The bar and the ground stay | 200 / 133 ms |
| Tab | The content is cut; the pill of the chosen tab comes from 48 px away at most | 167 ms |
| Card in / out | 32 px from its edge, and a fade | 233 / 133 ms |
| Next turn, comes / goes | A fade, beside an app none; the line on the home screen also comes 32 px from the top. Its numbers never move | 233 / 133 ms |
| Page swipe | 1:1 with the finger, then a spring (response 0.30 s, no bounce) that takes over its speed | about 280 ms |
| Page turned by its dot | A fade | 167 ms |
| Icons that make room, on the home screen and in the side bar | 48 px at most, and a fade. One that lands is at once at its place | 167 ms |
| Icon in the hand that comes over the side bar, or leaves it | Its size, 170 to 80 px | 133 ms |
| List under the finger | 1:1 with it, from where it is no tap any more. It stands still at its ends | |
| List let go | One decay for all, 3.2 per second | to rest |
| Bar beside a list without arrows | It goes with a fade, 0.9 s after the last movement | 300 ms |
| New song | The words change at once; cover and ground cross over | 233 ms |
| Clock's pill, when the assistant begins or ends | Colour only | 167 ms |
| Picture of an app that opens | A fade | 133 ms |
| Photo of somebody that has just come | A fade over the letters, or over the photo before it. One that is known is there at once | 167 ms |
| Scale of a graph, when a higher or lower top is needed | The lines glide to the new height | 233 ms |
| Waiting sign, while a network is joined | Eight spokes, the brightest steps on. Only while the driver waits for an answer, a minute at most | once around in 1 s |
| Day / night | Colours cross over; they wait while a finger is down | 400 ms |

- The values are in `motion.rs`. A place is worked out from the time that has passed, never from counted
  pictures, so a late picture is right too. Something that moves gets a picture every 33.3 ms.
- What is drawn takes its taps at its final place at once. A new touch or change goes on from where things are.
- Over a map nothing moves: cards are there at once, and only the colour of the clock's pill changes. The
  phone screen of a call is always there at once.
- `reduce_motion` leaves the fades only; the waiting sign stands still.
- Never: bounce, live blur, an endless pulse, running text.
- To look at it: with `SNAPSHOT_FILM=8` the example `snapshot` writes the pictures of the way to a card, a
  page or an app that opens.

## 13a. The start

When the car shows its first picture, light draws the ground of the home screen, uncovers the name of the
project, greets the owner by name when there is one, and the side bar and the icons settle into their places.
It takes 1.40 s, with a name 1.97 s. It is drawn live over the real home screen (`ui/intro.rs`,
`background.rs`), so its last picture *is* the home screen, and nothing is ready later because of it.

| Part | Without a name, ms | With a name, ms |
|---|---|---|
| Plain ground, also while the car is awaited | up to 33 | the same |
| Light along the four curves; colour fills up behind it | 0 to 850 | the same |
| Name of the project, uncovered from left to right by the light below it | 190 to 660 | the same |
| It fades out | 900 to 1033 | the same |
| "Welcome, Alex" comes 24 px from below, stays, fades out | not there | 1000, 1500 to 1633 |
| Side bar comes 32 px from the left, with a fade | 833 to 1133 | 1400 to 1700 |
| Icons come 24 px from below, each column and row 20 ms later | from 1000 | from 1600 |
| The normal home screen | 1400 | 1967 |

- **One light, one cause.** The light leaves the line behind it, the line its colour, and the light passes below
  the name. White with a violet shine by night, violet by day. No sound: it would take the place of the radio.
- **Type.** The project 104 px, the greeting 84, in the middle at 35.2 % of the height, at most 46 % (wide) or
  52 % (small) of the width, down to 64 px. A longer name stands below a small "Welcome", down to 52 px, then
  with an ellipsis. All of it stays 24 px clear of the lines. A name that our letters cannot draw rightly is left out ("Welcome"), never shown as boxes.
- **Settling.** Side bar and icons are seen after 133 ms and come to rest after 300 and 333: one sees them arrive.
- **The driver comes first.** Any touch, a button of the steering wheel, a call, the assistant, a card, a map or
  another app ends it with the next picture, and the touch counts as always. A note, a page that opens early or
  a Pi that is too slow let it fade to its end in 133 ms.
- **When.** At the first picture after a start of the Pi, or when the car was away for 2 minutes. Not after a short
  drop, a change of the size, or a restart of the program. With one of our pages open there is a short form
  of 0.9 s without a greeting; the page from the last drive is where it lands. A page fades in with its side bar once
  the words are gone.
- `reduce_motion`: 200 ms from the plain ground to the screen, no lines and no words.
- The brightness of the picture goes towards that of the home screen and swings back by less than 1 %: nothing flashes.
- **Settings > Startup** has the switch, "Your name" and "Play it now".
- To look at it: screens `intro`, `intro-name`, `intro-long`, `intro-other` and `intro-page` of the example `snapshot`,
  one moment with `SNAPSHOT_AT=500`, the film with `SNAPSHOT_FILM=62`.

## 13b. The pedal lock

While the gas pedal is locked one page covers everything: side bar, notices, cards, sheets and the start too. It is
calm, dark by day and by night, and shows nothing that tells something about the owner. Code: `ui/lock.rs`.

| Part | Value |
|---|---|
| Ground | `#04050A`, with one faint light behind the sign |
| Sign | A padlock whose body is a gas pedal with four treads, in a ring of 60 ticks. Our own drawing, `ui/lock/sign.rs` |
| Two columns | 24 % of the width from the middle, at most 400 px. Without a PIN there are no keys, and the sign stands in the middle |
| Words | One title (60, bold) and one sentence (34) of up to three lines of like length |
| Keys | Round, 128 px, 156 px from one to the next; the whole cell takes the tap. Digits 58, light |
| Dots | 24 px, only for digits that were typed. Nothing says how long the PIN is, only "4 to 8 digits" where it is chosen |

- **It never says more than the unit.** "Pedal disabled" needs its word. Without one the page says "CruisePlay locked" and
  "The pedal may be disabled", also after an unlocking that nobody confirmed. "Unlocking" stays until the unit confirms. If it is silent, or another unit is there, the sentence says which, and at most "try the button on the unit".
- **The ring says what goes on.** Faint at rest. In a wait the bright part runs out from tick to tick, and the sentence has
  the time. While the unit is asked a light goes round in 2 s, for a minute at most. It fills green when it opens.
- **A wrong PIN** shakes the dots for 433 ms, 20 px at first, in the colour of danger. No notice, no window.
- **Closing** over an open screen takes 333 ms, and it takes no tap for 400 ms. At a start it is complete in the first picture.
- **Opening:** the shackle rises in 333 ms, "Pedal enabled" stands until 733 ms, and the page fades into the home screen until 1133 ms. A finger does not reach the home screen before it was lifted.
- `reduce_motion`: a fade of 200 ms, no shake, an even ring in place of the moving light.
- **No digit in a log, in `Debug` or in a text for accessibility.** The digits that were typed are wiped.
- **Settings > Pedal lock** has the state of the unit, the PIN, and the button that is held for 1.2 s. When it cannot be
  used it is faint, and the sentence below says why. "Locking…" stands on it only while the pedal is being locked, never during a trial. When the lock left its curve behind in one mode, the row "Curve" has "Put back", and an amber sentence says so. These pages follow day and night. A made-up unit is always called "Simulated".
- To look at it: screens `lock`, `pedal-lock` and those with their endings of the example `snapshot`, and
  `lock-film` with `SNAPSHOT_FILM=250`.

## 14. Check in the truck

Colours in direct sun and at night, sizes at arm's length, the 550 ms hold on a rough road, and whether
250 ms of the opening picture hide the change of windows.
