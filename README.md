# vader4ctl

A Linux-first, cross-platform Flydigi Vader 4 Pro onboard memory configurator (`vader4ctl` CLI + `vader4-gui`) for **wired USB** connections (XInput & DInput).

> **Flydigi Apex 4:** Also supported in **wired XInput mode** (USB serial `Flydigi APEX 4`, `DeviceId 84`). The Apex 4 uses a shorter `790`-byte (V3.0) profile layout, which `vader4ctl` detects automatically. `vader4ctl global` shows and changes the Apex 4's own settings: sleep timer (`--sleep 0|1|5|15|60|180`, 0 = never), quick profile switching (`--quick-switch true|false`) and the screen status bar (`--status-bar true|false`). `vader4ctl trigger <left|right|both> <off|race|sniper|recoil|lock|vibration> [...]` applies a force-trigger effect live without saving it (`vader4ctl trigger reset` restores the profile's own trigger settings). `vader4ctl screen upload <png|jpg|gif|bin>` puts a custom image or animation (160x80, up to 35 frames) on the controller's screen; add `--preview out.png --dry-run` to check it first. **Wireless:** through Flydigi's 2.4 GHz dongle (it shows up as `Flydigi VADER3`) you can read and back up profiles, change the sleep timer and quick-switch, and apply live trigger effects. Saving profiles wirelessly is opt-in with `--wireless` (GUI: "Allow profile writes over the dongle"); each wireless write is read back and verified, and takes ~7-13 s instead of ~1 s. The cable is the safer choice: the receiver occasionally resets after a save. The screen status bar and screen uploads need the cable. Wired DInput mode is not yet mapped for it.

Unlike host-side remappers (`input-remapper`, Steam Input), `vader4ctl` reads and writes the Vader 4 Pro's **4 onboard flash profiles** directly so button mappings, stick/trigger tuning, hardware macros, gyro-to-stick, RGB lighting, rumble strength, and global settings run directly on the controller across Linux machines without any background daemon.

> **Disclaimer:** Unofficial community tool for Linux and cross-platform interoperability — **100% written by an AI agent** (with human direction and live hardware testing). Not affiliated with, endorsed by, or supported by Flydigi. Review the code and always keep slot backups before writing to onboard flash.

![vader4-gui screenshot](docs/screenshot-gui.png)

## Features

- **Button Remapping:** A/B/X/Y, LB/RB/LT/RT, LS/RS, D-Pad, Start/Select/Home, **C/Z**, and **M1–M4** paddles -> gamepad buttons, disabled/host-emulation stubs, onboard macros, and turbo (hold/click).
- **Stick Tuning:** Inner/outer deadzones, anti-deadzone, center sensitivity, Radial vs. Square circularity, and multi-point response curves.
- **Trigger Settings:** Analog vs. hair-trigger mode, deadzones, hair-trigger point, response curves, and impulse trigger vibration (`Off` / `SyncGrip` / `Independent`).
- **Onboard Hardware Macros:** Up to 5 timed sequences with `Once`, `HoldLoop`, and `ToggleLoop` trigger modes.
- **Gyro / Motion Mapping:** Off, Left/Right stick emulation (standalone onboard), or Mouse mode *(host-side warning shown)*, with activation button, sensitivity, deadzone, and curve.
- **Lighting, Rumble & Global Settings:** RGB `NewLedConfig` (`Off`, `Static`, `Breathing`, `Rainbow`, `Reactive`), grip & trigger rumble levels, polling rate (`125`–`1000 Hz`), sleep timer, D-Pad 8-way, and Slots `1`–`4`.

> **Host-Emulation Note:** Keyboard/mouse button actions (`KEY:...` / `MOUSE:...`) and gyro-to-mouse (`gyro.output_mode = "mouse"`) are host-side Space Station features. When applied to onboard flash, `vader4ctl` warns clearly on stderr and inside the GUI.

## Safety Guardrails

- **Firmware/OTA Command Firewall:** `frame::validate_safe_command` blocks all MCU bootloader, OTA upgrade, restart, and hardware ID overwrite opcodes before any packet reaches USB.
- **Backup Before Write:** `apply` (CLI & GUI) automatically reads and saves the existing slot archive (`840`B config + `500`B `NewLedConfig`) before overwriting flash.
- **Minimal Writes:** `apply`, `map`, and the GUI only re-encode the profile sections you changed; every other byte of the slot (including settings the profile model cannot represent) is written back exactly as read.
- **Dry-Run & Validation:** Validate and inspect encoded bytes before touching controller memory.

## Wired Modes: Linux vs. Windows

- **Linux:** Supports both **Wired DInput HID** (`0x04B4:2410/2411/2412/2414`, `0x04B5:2413/2415` via `hidapi`/`hidraw`) and **Wired XInput** (`0x045E:028E`, USB serial `Flydigi VADER4` / `FLYDIGI_VADER4` via `rusb`/`libusb` Interrupt endpoints on interface `0`).
- **Windows:** Supports **Wired DInput HID** directly via `hidapi` without admin privileges or kernel filter drivers. Wired XInput on Windows uses Microsoft `xusb22` composite drivers (`IG_00`), so switch to wired DInput mode when using `vader4ctl` on Windows.

## Build, Install & Test

### Install from GitHub Releases (`.deb`, `.rpm`, `AppImage`, `.tar.gz`)

Prebuilt `x86_64` Linux packages are attached on the [Releases page](https://github.com/PlepperGuy/flydigi-vader4-linux/releases):

```bash
# Debian / Ubuntu / Pop!_OS / Linux Mint (includes udev rules + desktop launcher)
sudo apt install ./vader4ctl_*_amd64.deb

# Fedora / openSUSE (includes udev rules + desktop launcher)
sudo dnf install ./vader4ctl-*.x86_64.rpm

# Portable AppImage (Steam Deck / Bazzite / any Linux; install udev rules separately below)
chmod +x vader4-gui-*-x86_64.AppImage && ./vader4-gui-*-x86_64.AppImage
```

Unplug and replug the controller after installing udev rules.

### Build from Source (Cargo)

```bash
# Linux system build dependencies (Debian/Ubuntu example)
sudo apt install libudev-dev libhidapi-dev libusb-1.0-0-dev

# Run unit tests (no controller required)
cargo test --workspace

# Check full workspace
cargo check --workspace

# Build & install release binaries to ~/.local/bin (Linux)
./scripts/install-linux.sh
```

### Nix / NixOS Flake

This repository includes [flake.nix](flake.nix) packaging both `vader4ctl` and `vader4-gui` (with desktop entry and GUI runtime library wrapper):

```bash
# Build locally or install into user profile
nix build
nix profile add .

# Or launch directly
nix run .#vader4ctl -- info
nix run .
```

On NixOS, add [udev/99-flydigi-vader4.rules](udev/99-flydigi-vader4.rules) declaratively via `services.udev.extraRules` and rebuild (`sudo nixos-rebuild switch`).

## CLI Quick Reference

```bash
# Inspect connected controller + global settings
vader4ctl info

# Validate a profile & preview encoded archive size + warnings
vader4ctl validate examples/default-profile.toml
vader4ctl apply examples/default-profile.toml --slot 1 --dry-run

# Back up all 4 slots before making edits
vader4ctl backup ./backups

# Dump slot 1 to TOML + raw archive
vader4ctl dump --slot 1 --output slot1.toml --raw slot1.bin

# Quick paddle remap or switch active onboard slot
vader4ctl map --slot 1 M1=A M2=B
vader4ctl slot 2

# Read or update controller-wide settings (polling rate, sleep, stick res)
vader4ctl global
vader4ctl global --polling-rate 1000 --sleep 15 --stick-resolution 12

# Launch the desktop GUI (optionally open a profile or a screen image)
vader4-gui
vader4-gui my-profile.toml
vader4-gui picture.gif
```

## Linux `udev` Setup

Install the udev rules so your user can access both wired XInput and wired DInput USB/HID interfaces without `sudo`:

```bash
sudo install -m 0644 udev/99-flydigi-vader4.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

Unplug and replug your Vader 4 Pro after installing the rules. See [docs/PROTOCOL.md](docs/PROTOCOL.md) for wire framing and onboard memory layout details.
