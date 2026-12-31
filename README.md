<div align="center">

<img src="app/icons/128x128.png" width="96" alt="">

# OpenGlow

**Open-source ambilight for Robobloq / DX Light / QuikLight USB LED strips.**

A fast, native replacement for the vendor's DX Light app, for Windows 10/11 and Linux (Wayland).
Written entirely in Rust, with a [GPUI](https://gpui.rs) interface.

<img src="docs/images/openglow.png" width="720" alt="The OpenGlow window: a live preview of the LEDs around the screen, with the mode, brightness, style and display below it">

</div>

## Features

* **No frame drops in games.** On Windows, the frame stays on the GPU (DXGI Desktop Duplication), is
  downscaled there, and only a tiny image is read back. DX Light copies the whole desktop through GDI
  up to ~100 times per second, which is what makes games stutter. On Linux, frames come from the
  compositor through PipeWire, at most 60 per second.
* **One colour per LED** instead of one per 16×9 grid cell, averaged in linear light, with smoothing
  that does not depend on the frame rate.
* **Real ambilight colours.** Coloured parts of the picture count for more than shadow and haze, colours
  are converted to what an LED needs, and dim scenes are lifted, so a dark jungle gives a bright green
  glow and a dimly lit face stays warm. New scenes show up at once while movement stays calm. Tune it
  with **Vividness**.
* **White stays white.** A power budget for the whole strip replaces DX Light's per-LED limit that
  turns white into grey, and extra saturation leaves white and grey alone.
* **Ignores black bars**, also in paused videos and with titles or player controls inside the bars.
* **HDR aware.** Windows HDR is tone-mapped against your SDR white level. On Linux, the compositor
  already delivers SDR-mapped frames (tested with KDE Plasma HDR).
* **LEDs off when you are away:** on shutdown, sleep, lock and screensaver, and on Windows when the
  display turns off. They fade back in afterwards.
* **Stays out of the way.** OpenGlow starts at login in the system tray. Closing the window keeps the
  strip in sync.

## Download

Get the latest version from the [releases page](https://github.com/MasterBerkay/openglow/releases/latest):

| System | File |
|---|---|
| Windows 10/11 | `-setup.exe`, installs without admin rights |
| Arch / CachyOS | `.pkg.tar.zst`, install with `sudo pacman -U` |
| Ubuntu 24.04 or newer, Debian 13 | `.deb`, install with `sudo apt install ./<file>` |
| Other Linux distributions with glibc 2.39 or newer | `.AppImage`; also install the [udev rule](#linux) |

The Windows installer is new: the current version has not been confirmed on a real Windows PC yet. It is
not signed, so Windows may warn about an unknown publisher.

## Using it

Quit DX Light first; both apps would fight over the strip.

The window shows what you need every day: **Screen**, **Colour** or **Off**, the brightness, a
**Game** (instant) or **Movie** (calm) style, and the display to follow. Everything else is under
**Advanced**, in four tabs: picture tuning, white balance, the strip's power limit and colour order, and
the LED layout with a test pattern.

### Supported hardware

Tested with the DX Light "PC SYNC Backlight" (device ID `000603`, 63 LEDs, firmware 1.8.2). Other
strips on the same Robobloq platform (USB `1A86:FE07`) should work: set up **Advanced → LED layout**
and check it with **Test pattern**.

### Linux notes

* You need a Wayland session, a Vulkan or OpenGL driver, and a desktop portal with ScreenCast support
  (`xdg-desktop-portal-kde`, `-gnome` or `-wlr`). Developed on CachyOS with KDE Plasma 6; GNOME and
  wlroots compositors should work too.
* The first time, the system asks which screen to share. Pick the one set in OpenGlow; the choice is
  remembered. **Choose again** next to the display shows the picker again. If you share another screen,
  OpenGlow says so and offers to use that one instead.
* If OpenRGB controls your other lights, disable its "Robobloq Monitor Light Strip" detector.
* Turning the screen off through power management without locking does not turn the LEDs off.
* Settings are in `~/.config/dev.openglow.app/`. On Windows they are in `%APPDATA%\dev.openglow.app\`.

## Building

You need stable [Rust](https://rustup.rs). There is no Node.js, web view or other toolkit involved.

```bash
cargo run --release -p openglow
```

### Linux

| Distribution | Packages |
|---|---|
| Arch / CachyOS | `clang pkgconf libpipewire libxcb libxkbcommon libxkbcommon-x11 systemd-libs vulkan-icd-loader wayland` |
| Debian / Ubuntu | `build-essential clang pkg-config libfontconfig1-dev libpipewire-0.3-dev libudev-dev libwayland-dev libxcb1-dev libxkbcommon-x11-dev libvulkan1` |

Your user needs access to the strip. The Arch and Debian packages arrange this; otherwise install the
udev rule yourself:

```bash
sudo install -m 644 packaging/linux/70-openglow.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw
```

Packages:

```bash
cd packaging/arch && makepkg -si     # Arch / CachyOS
cargo deb -p openglow                # .deb, needs: cargo install cargo-deb
packaging/linux/appimage.sh          # AppImage, needs linuxdeploy
```

### Windows

Install the Visual Studio Build Tools with the C++ workload and a Windows SDK, which has the shader
compiler that release builds need. Then create the installer:

```powershell
cargo install cargo-packager --locked
cargo packager --release -p openglow -f nsis
```

It installs per user, without admin rights.

## Development

| Path | What |
|---|---|
| `app/` | The app: GPUI window (`src/ui/`), tray, autostart, single instance and power events |
| `crates/openglow-core` | Protocol, HID device, LED layout, colour pipeline and sync engine |
| `crates/openglow-capture` | Screen capture: DXGI on Windows, PipeWire on Linux |
| `packaging/` | Arch and Debian packages, AppImage script, udev rule and desktop entry |
| `docs/` | Notes on the protocol and on how DX Light works |

```bash
cargo test --workspace
cargo run --release -p openglow-capture --example pattern -- 5   # strip only: test pattern, then white
cargo run --release -p openglow-capture --example sync -- 20     # screen → strip, without the app
RUST_LOG=info cargo run -p openglow                              # with logging
```

The strip takes 64-byte HID reports with packets of the form
`"SC" | len u16BE | seq | 0x80 | [start, R, G, B, end]… | sum mod 256`. The full description is in
[docs/DXLight-reverse-engineering.md](docs/DXLight-reverse-engineering.md). The protocol was
reimplemented from observation for interoperability; this repository contains no vendor code.

## License

[MIT](LICENSE)
