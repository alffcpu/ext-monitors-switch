# Ext Monitors Switch
![AI Assisted](https://img.shields.io/badge/AI-assisted-brightgreen)

Menu bar app for macOS that turns external displays off and on.

- Apple Silicon, macOS 13 or later (tested on macOS 27)
- English and Russian UI (follows the system language)
- State is kept across restarts and reboots
- Written in Rust, ~400 KB binary

## Install

Download `ExtMonitorsSwitch-<version>-macos-arm64.zip` from
[Releases](https://github.com/alffcpu/ext-monitors-switch/releases), unpack it and move
`ExtMonitorsSwitch.app` to Applications.

The app is not signed with an Apple Developer ID, so macOS blocks the first launch:

1. Open the app. macOS says it can't be opened; click Done.
2. Open System Settings → Privacy & Security, scroll down and click "Open Anyway"
   next to ExtMonitorsSwitch.
3. Confirm with your password, then click "Open Anyway" once more.

Or remove the quarantine flag in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/ExtMonitorsSwitch.app
```

## Build

Requires Rust stable and Xcode Command Line Tools.

```sh
./scripts/build.sh            # dist/ExtMonitorsSwitch.app
./scripts/build.sh --zip      # also dist/ExtMonitorsSwitch-<version>-macos-arm64.zip
./scripts/build.sh --install  # also copies the app to ~/Applications
```

`scripts/make-icon.sh` regenerates the icon from `icon/AppIcon.icon` (needs Xcode 26+).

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
/Applications/ExtMonitorsSwitch.app/Contents/MacOS/ext-monitors-switch --enable-all
```

## License

MIT
