# Handoff (state of 2026-12-26)

New here? Read [AGENTS.md](AGENTS.md) for the code map, the commands and the rules, and [docs/SYNC4-GUIDE.md](docs/SYNC4-GUIDE.md) for how the car talks.

## Goal
- A Raspberry Pi 5 (8 GB) stays in a Ford with SYNC 4. The car sees it as an iPhone over one USB cable that also powers it.
- The iPhone pairs to the Pi over Bluetooth for calls. The Pi uses a Wi-Fi in the car for the internet.
- Waze and Google Maps (Waydroid), Spotify, YouTube.
- The voice button opens our own assistant: speech to text, tool calls, web search, spoken reply. The owner supplies the API key on the device.
- Car data is read for the assistant, fuel routing and location.
- Everything in Rust, low RAM use (the Android location helper is the one exception).

## Status
- **CarPlay sessions run in one truck**: picture in both sizes, touch, music, prompts, voice button, one bridged call, position and vehicle status. What exactly was seen, and what was not, is marked in the guide.
- The role switch works with one cable and without a battery, since the program forces the host mode itself.
- Most of [docs/AUDIT-FINDINGS.md](docs/AUDIT-FINDINGS.md) (2026-12-23) is fixed: [the points that matter for the car](docs/SYNC4-RESEARCH.md#2-the-audit-list-today). The independent review of `carlink-assistant` was cut short.
- The design of [docs/design/STYLEGUIDE.md](docs/design/STYLEGUIDE.md) is in the shell.

## Next steps
1. The [experiments](docs/SYNC4-RESEARCH.md#3-known-unknowns-and-experiments), in the order given there.
2. A "SYNC 4" profile for the made-up car ([differences](docs/SYNC4-RESEARCH.md#5-what-the-made-up-car-does-differently)).
3. Confirm in the truck what is newer than the last recordings: good copies and checks of files, and the map quality "Automatic".

## Notes for a development machine
- `.cargo/config.toml` is deliberately not committed (it was a Windows long-path workaround, see [docs/ARCHITECTURE.md, section 9](docs/ARCHITECTURE.md#9-build-rules)).
- `deploy/wifi/*.ps1` read Wi-Fi profiles from the local machine. Their output goes outside the repository and must stay there.
