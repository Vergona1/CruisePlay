CruisePlay for a Raspberry Pi 5 with Raspberry Pi OS trixie (64 bit). Everything is in one file, nothing is compiled on the Pi.

**Install it at home**, on a good 5 V / 5 A supply and with internet. Download `cruiseplay-pi5.tar.gz` below, copy it to the Pi, then on the Pi:

```sh
tar -xzf cruiseplay-pi5.tar.gz
cd cruiseplay-v*/
sudo bash setup.sh
sudo reboot
```

It installs the programs and sets up the Pi, also so that CruisePlay starts by itself. Then follow [the installation guide](https://github.com/Vergona1/CruisePlay/blob/main/deploy/README.md), first of all the power test in the truck. Waze and Google Maps are a step of their own there; the small app that gives them the position of the truck is inside as source and is built on the Pi, with a key of your own.

- **Tested in one truck only**, a 2022 Ford Bronco with SYNC 4. What was seen there and what was not is marked in [the guide](https://github.com/Vergona1/CruisePlay/blob/main/docs/SYNC4-GUIDE.md).
- `sudo bash deploy/uninstall.sh` takes it off again.
- **License:** free for noncommercial use, see `LICENSE.md`. The licenses of the libraries inside are in `THIRD-PARTY-LICENSES.txt`. The picture encoder is not in the file; the installer fetches it from Cisco: OpenH264 Video Codec provided by Cisco Systems, Inc.
