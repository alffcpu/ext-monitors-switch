# Ext Monitors Switch
![AI Assisted](https://img.shields.io/badge/AI-assisted-brightgreen)

Menu bar app for macOS that turns external displays off and on.

- Apple Silicon, macOS 13 or later (tested on macOS 27)
- English and Russian UI (follows the system language)
- State is kept across restarts and reboots
- Written in Rust, ~400 KB binary

## Install

Requires Rust stable and Xcode Command Line Tools.

```sh
./scripts/build.sh            # dist/ExtMonitorsSwitch.app
./scripts/build.sh --zip      # also dist/ExtMonitorsSwitch-<version>.zip
./scripts/build.sh --install  # also copies the app to ~/Applications
```

The app is ad-hoc signed and not notarized. If macOS blocks it, open
System Settings → Privacy & Security and click "Open Anyway".

## Usage

Click the display icon in the menu bar and flip the switch next to a display.
Enable "Launch at Login" so turned-off displays stay off after a reboot.

The last remaining screen can't be turned off; virtual, AirPlay and similar displays
don't count as a screen. If that screen goes away (unplugged, KVM switched), the
displays that are off come back on.

Quitting the app turns its displays back on; they go off again the next time it starts.

## Notes

The app uses the private `CGSConfigureDisplayEnabled` call, so a macOS update can
break it. Changes last for the login session; logging out turns all displays back on.

If a display stays off, quit the app and run:

```sh
ExtMonitorsSwitch.app/Contents/MacOS/ext-monitors-switch --enable-all
```

## License

MIT
