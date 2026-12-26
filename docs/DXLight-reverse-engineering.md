# DX Light 3.11.0 – Reverse-engineering notes

Goal: understand how DX Light (Robobloq) drives the USB ambilight strip, so that a faster
open-source app can be built for it. OpenGlow is that app.

> This document describes the **protocol and how the app works**. Reimplement it yourself; do not
> copy code or assets from the Robobloq bundle (they are protected by copyright). Interoperability
> with your own hardware is exactly what a protocol description like this is for.

Status: derived from the code (static analysis) and **confirmed live on the strip** (2026-11-04, see §9).

"The tested strip" below is a DX Light "PC SYNC Backlight" (device ID `000603`) on a 27" monitor.

---

## 1. What is DX Light?

| Part | Finding |
|---|---|
| Installation | `C:\Program Files\DX Light\` |
| Framework | **Electron** (Chromium + Node.js), webpack bundle in `resources/app.asar` |
| Internal name | `quiklight-desktop` v3.11.0 – repo `Warren-Robobloq/QuikLight-Desktop` (private) |
| Relation to QuikLight | This **is** QuikLight under a new name (`appId com.robobloq.dxlight`). Same codebase, same problems. |
| Native modules | `@warren-robobloq/quiklight` (their own C++ addon `quiklight.node`, 300 KB), `node-hid`, `serialport`, `usb` |
| Telemetry | Sentry crash reporter + `machineId` |
| Updates | `http://static.robobloq.cn/apps/qobo/` (note: http, not https) |

### Processes and threads

```
Electron main process
 ├─ Worker "取色线程" (colour capture)  -> quiklight.startCaptureMultiScreens(cb, displays, interval, samplingRate)
 ├─ Worker "鼠标线程" (mouse, optional) -> quiklight.startMouseTracking(cb, 100 ms)
 ├─ Worker audio (music mode)           -> quiklight.startStream(cb, 40 ms)   (WASAPI peak meter)
 └─ all colour processing + HID writes run in the **main process** (JS)
Renderer (React UI) – settings only, talks to main over IPC
```

---

## 2. Hardware / USB

The tested strip, as seen in Device Manager:

```
USB\VID_1A86&PID_FE07            USB Composite Device (serial "0123456789")
 ├─ MI_00  HID vendor-defined     <- this is what the app talks to  (manufacturer string "ROBOBLOQ")
 └─ MI_01  HID keyboard           (probably for buttons/hotkeys on the controller)
```

`0x1A86` = WCH (QinHeng), so this is a WCH microcontroller (CH32V/CH55x family) with HID firmware.

All product IDs found in the code:

| Name | VID | PID | Transport |
|---|---|---|---|
| `LIGHT` (the tested strip) | `0x1A86` | `0xFE07` | HID, interface 0 |
| `CDC` (older strip) | `0x1A86` | `0xFE0C` | USB serial, 115200 8N1 |
| `KEYBOARD` | `0x145F` | `0x0339` | HID, interface 2 (different protocol) |
| `MOUSE` | `0x145F` | `0x0377` | HID, interface 2 (different protocol) |
| `DONGLE` | `0xFFAA` | `0x5656` | 2.4 GHz/BLE dongle |
| `BLE` | `0xFFAA` | `0x5555` | Bluetooth strip |

Detection filter for this type: `vendorId==0x1A86 && productId==0xFE07 && interface==0 && manufacturer=="ROBOBLOQ"`.

---

## 3. Transport layer (HID)

* Output reports of **64 bytes**, preceded by report ID `0x00` (so 65 bytes go to `hid_write`).
* If a packet is longer than 64 bytes, the app cuts it into chunks of 64 and sends them one after
  another (each preceded by `0x00`). The last chunk is shorter, which node-hid/hidapi accepts
  (the driver pads it).
* Replies arrive as input reports that start with `"RB"` or `"SC"`. Byte 3 is the sequence ID the
  app uses to match a reply to its request.
* `write()` waits **200 ms** for a reply; `writeWithoutResponse()` does not wait. Screen sync uses
  `writeWithoutResponse`.
* An unsolicited report with byte 4 = `0xF1` (241) means "sync-screen status": byte 6 = on/off
  (for example when the button on the controller is pressed).

On Linux this is `/dev/hidrawN`. Writing without root needs a udev rule:

```
# /etc/udev/rules.d/70-openglow.rules
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1a86", ATTRS{idProduct}=="fe07", MODE="0660", TAG+="uaccess"
```

---

## 4. Packet format – "RB" commands (strip, PID FE07/FE0C)

```
offset  size  field
0       2     "RB"  (0x52 0x42)
2       1     total packet length (including header and checksum)
3       1     sequence ID (runs 2..254, then starts again at 1; shared by all commands)
4       1     action (see table)
5..n-2        payload
n-1     1     checksum = (sum of all previous bytes) mod 256
```

Checksum example in C: `uint8_t cs=0; for(i=0;i<len-1;i++) cs+=buf[i]; buf[len-1]=cs;`

### Action table

| Action | Hex | Payload | Packet length |
|---|---|---|---|
| `setSyncScreen` | `0x80` | see §5 (different header format!) | variable |
| `writeDeviceInfo` | `0x81` | `u16BE a, u8 b, u8 c, u8 1, u16BE lampCount` | 13 |
| `readDeviceInfo` | `0x82` | – | 6 |
| `readDeviceUUID` | `0x83` | – | 6 |
| `setLedEffect` | `0x85` | `u8 effectType, u8 effectIndex` | 8 |
| `setSectionLED` | `0x86` | N × segment of 5 bytes (see §5) | 6 + 5N |
| `setBrightness` | `0x87` | `u8 brightness` | 7 |
| `setAutoOff` | `0x89` | `u8 enable, u8 minutes` | 8 |
| `setDynamicSpeed` | `0x8A` | `u8 speed` | 7 |
| `setSoundSensitivity` | `0x8B` | `u8 value` | 7 |
| `setExternalAudio` | `0x91` | `u16BE value` | 8 |
| `setOpenUrl` | `0x93` | `u8` (the app sends 0 after connecting) | 7 |
| `setLampsAmount` | `0x95` | `u8 count` (firmware ≥ 1.7.1) | 7 |
| `setWhiteBright` | `0x96` | `u8 mode, u8 value` | 8 |
| `turnOffLight` | `0x97` | – | 6 |
| `setComputerRhythm` | `0x98` | `u8, u8` (music from the PC) | 8 |

### Reply to `readDeviceInfo` (0x82)

| Bytes | Meaning |
|---|---|
| 5..7 | device ID (hex, for example `000202`; decides which colour correction is used) |
| 8 | displaySize (monitor size in inches) |
| 11 | number of LEDs (`lampsAmount`) |
| 12..19 | UUID (8 bytes) |
| 21..23 | firmware version `major.minor.patch` |

After connecting, the app sends `readDeviceInfo`, waits 80 ms and sends `setOpenUrl(0)`.

> **Careful:** `writeDeviceInfo` (0x81) writes configuration to the controller. Do not experiment
> with it blindly. Reading, and setting colours, is safe.

---

## 5. Sending colours

### 5a. `setSectionLED` (0x86) – static colour / older firmware

Payload = a list of segments of **5 bytes**:

```
[startLed, R, G, B, endLed]     (LED indices are 1-based, inclusive)
```

Example: a whole strip of 60 LEDs in red:

```
52 42 0B <id> 86  01 FF 00 00 3C  <cs>
```

With firmware ≤ 1.0.2 and more than 57 bytes of payload, the app sends a separate packet per
55 bytes (11 segments), with a 20 ms pause in between.

### 5b. `setSyncScreen` (0x80) – live ambilight (firmware > 1.0.2)

This is the command for screen sync. Note the **different header format** ("SC" with a 16-bit length):

```
offset  size  field
0       2     "SC"  (0x53 0x43)
2       2     total length, u16 big-endian
4       1     sequence ID
5       1     0x80
6..n-2        N × segment [startLed, R, G, B, endLed]
n-1     1     checksum = sum mod 256
```

The app creates one segment for every "zone" along the edge. The number of LEDs per zone and the
order (all around, or only left/right) depend on `location`, `edgeNumber` (3 or 4 sides),
`installationMethod`, `lampsAmount` and the monitor size. So every frame is sent as one packet with
all segments (several HID reports of 64 bytes).

### Colour processing per frame (in JS, main process)

1. The native capture delivers a `Uint8` RGB buffer of the downscaled screen (see §6).
2. The buffer is converted to an **array of `{red,green,blue}` objects, one per pixel**.
3. Per zone, an average or the middle pixel (setting `syncColor`), by default within the outer
   20–80 % band of the picture; portrait monitors are rotated by 270°.
4. `batchColorCalibration` (a white balance factor per channel, `colorCalibration` r/g/b).
5. `syncMode==1` → **temporal smoothing**: average over the last **10 frames**, followed by
   `removeBlackEdges` (correction for black bars).
6. `convertToBlack`: channels below a threshold (20) become 0; `ajustColorOrder` applies the
   `wireMap` (RGB/GRB/…); `lowLightForSync` dims per device ID.
7. Build segments → `setSyncScreen`.

---

## 6. Screen capture – and why the frame rate drops

The native addon `quiklight.node` exports:

```
getMonitors()                    -> [{displayId,width,height,widthMM,heightMM,isPrimary,aspectRatio,...}]
startCaptureMultiScreens(cb, displays, intervalMs, samplingRate)   / stopCaptureMultiScreens()
startCaptureScreen(...)          / stopCaptureScreen()
startMouseTracking(cb, ms)       / stopMouseTracking()
startStream(cb, ms)              / stopStream()      (WASAPI IAudioMeterInformation peak)
shutdownHandler(cb)
```

Imported Win32 APIs for capture: `CreateDCW/CreateDCA`, `CreateCompatibleDC`,
`CreateCompatibleBitmap`, `SetStretchBltMode`, **`StretchBlt`**, **`BitBlt`**, `GetDIBits`,
`EnumDisplayMonitors`. **No** DXGI, D3D11 or Windows.Graphics.Capture.

Settings (hardcoded in main):

```
syncInterval = 10 ms   (+ adjustable "syncSpeed")  -> about 100 captures per second by default
samplingRate = 10      -> StretchBlt shrinks the picture to width/10 × height/10
audioInterval = 40 ms
```

### Causes of the performance drops in games

1. **GDI capture of the desktop at ~100 Hz.** `BitBlt`/`StretchBlt` on a screen DC forces DWM to
   read the composed frame back from the GPU to CPU memory (a GPU→CPU sync). That stalls the game's
   GPU pipeline, which shows up as frame time spikes and stutter, especially with VRR/G-Sync and at
   high frame rates. In exclusive fullscreen games, GDI often sees nothing but black.
2. **A capture rate that is far too high.** 100 Hz is pointless for an LED strip; 30–60 Hz is
   plenty, and the eye cannot see the difference on a strip.
3. **Heavy JS processing in the Electron main process.** Every frame (2560×1440 → 256×144 =
   ~37,000 pixels) creates one object per pixel. At 100 fps that is ~3.7 million objects per second,
   so constant garbage collection and CPU load. On top of that, `postMessage` moves the whole buffer
   between worker and main.
4. **The "FPS optimization" option is a band-aid.** It starts a mouse thread that reports every
   100 ms; during activity, frames are simply **skipped** (the `$e` flag). The capture problem stays.
5. Electron itself (Chromium + Node) is always running in the background, at 250 MB on disk.

---

## 7. Recommended architecture for a replacement

These were the recommendations before OpenGlow was written. The README describes what it does now.

**Language:** Rust (or C++). One small native binary, no Electron.

```
capture  ->  GPU downscale to e.g. 64×36  ->  average zones  ->  smoothing  ->  HID write
(30–60 Hz, own thread)                        (all in a fixed buffer, no allocations per frame)
```

| Layer | Linux | Windows |
|---|---|---|
| Capture | `wlr-screencopy` / `hyprland-toplevel-export`, or xdg-desktop-portal ScreenCast → **PipeWire** (dmabuf, zero-copy) | **DXGI Desktop Duplication** or **Windows.Graphics.Capture** (GPU texture, no DWM readback) |
| Downscale | GPU shader / Vulkan compute, or a mipmap of the dmabuf | D3D11 `GenerateMips` or a compute shader, copying only the small texture to the CPU |
| HID | `hidraw` (crate `hidapi` with the native Linux backend) | `hidapi` |
| Audio mode | PipeWire monitor stream | WASAPI loopback |

Important design choices:

* Never read the full frame to the CPU, only the downscaled picture (for example 64×36).
* Use a fixed frame rate (for example 30 or 60 Hz) and **only send when the colours really changed**.
* Smooth with an exponential moving average (`c = c + α·(new−c)`) instead of a buffer of 10 frames:
  it takes less memory and adds less delay.
* Put gamma/colour correction and the wire map in a lookup table.
* Do not let the capture thread wait for the HID write (a channel or ring buffer with one slot: the
  newest wins).
* Optional: a "game mode" that lowers the capture resolution/rate further in fullscreen.

---

## 8. Steps that followed from the analysis

1. Test the protocol live: done, see §9.
2. Work out the zone layout: done, see §10.7. OpenGlow uses a configurable layout, like Hyperion does.
3. Build a minimal screen → zones → `setSyncScreen` pipeline in Rust: done, this became `openglow-core`
   and `openglow-capture`.
4. Optional: record DX Light's USB traffic with **Wireshark + USBPcap** as a cross-check (mainly for
   `setSyncScreen` with the exact number of segments for a strip).

## 9. Live test (2026-11-04) – confirmed

The first tests used small Node.js scripts. The Rust examples now do the same job; quit DX Light
(and OpenGlow) first, otherwise it overwrites the colours:

```bash
cargo run --release -p openglow-capture --example pattern -- 5   # device info, test pattern, then white
```

**The tested strip:**

| Field | Value |
|---|---|
| HID path | interface 0, usagePage `0xFF00`, usage `1`, product `"USBHID"`, manufacturer `"ROBOBLOQ"` |
| deviceId | `000603` |
| displaySize | 27" |
| lampsAmount | **63 LEDs** |
| firmware | **1.8.2** (> 1.0.2, so `setSyncScreen` is used) |

Raw reply to `readDeviceInfo`:

```
52 42 19 02 82 | 00 06 03 | 1b | 01 00 | 3f | cd ab c6 7b 2b bd be e4 | 7f | 01 08 02 | 00 ...
 RB  len seq act  deviceId   27"   ?     63    uuid (8 bytes)           ?    fw 1.8.2
```

The reply has length 25 (`0x19`), but byte 24 is `0x00` and does **not** match the sum checksum.
The app does not check the checksum of replies either; ignore it when parsing.

**Confirmed working (checked by eye):**

| Test | Packet | Result |
|---|---|---|
| Whole strip red | `52 42 0b 02 86 01 ff 00 00 3f 66` | ✅ |
| Green / blue | the same with `00 ff 00` / `00 00 ff` | ✅ (colour order RGB is right, no wire map swap needed) |
| 4 blocks with `setSyncScreen` | `53 43 00 1b 02 80` + 4 segments + checksum | ✅ |

Conclusions: the transport layer (report ID `0x00` + 64-byte chunks), the checksum and the segment
format `[start, R, G, B, end]` (1-based, inclusive) are right. An `SC` frame of 4 segments
(27 bytes) fits in one HID report. A frame with one segment per LED (63 × 5 + 7 = 322 bytes) takes
6 reports.

## 10. How screen sync works in detail (the full pipeline)

### 10.1 Overview

```
[native thread, quiklight.node]                 [Electron main process, JS]
 every round:                                    Worker -> postMessage(Buffer)
  per monitor:                                    │  (FPS optimization on + mouse moving? -> drop frame)
   CreateDCW("DISPLAY")                           ▼
   CreateCompatibleDC + CreateCompatibleBitmap   Buffer -> array {red,green,blue} per pixel
   SetStretchBltMode(COLORONCOLOR)                ▼
   StretchBlt(full screen -> width/10 × height/10, SRCCOPY)
   GetDIBits (32-bit, top-down)                  16×9 grid: per cell 1 pixel or an average
   per pixel R,G,B one by one in a std::vector    ▼
   DeleteObject/DeleteDC (everything gone again) colour calibration
  napi_call_threadsafe_function(Buffer copy)      ▼
  sleep(10 ms + syncSpeed)                       [Movie mode] average of 10 frames + hide black bars
                                                  ▼
                                                 cells -> LED segments -> threshold/boost -> USB power limit
                                                  ▼
                                                 "SC" packet 0x80 -> HID (64-byte reports)
```

### 10.2 The native capture (disassembly of `quiklight.node`)

Fully decompiled with **Ghidra 12.2** (headless, all 1007 functions, 0 errors) and checked against
the disassembly with capstone. Function addresses at ImageBase `0x180000000`:

| Address | Function |
|---|---|
| `0x1800067b0` | thread body of `startCaptureMultiScreens` (the loop below) |
| `0x180004fd0` | `startCaptureScreen` (one screen, `BitBlt` without downscaling) |
| `0x180008843` | mouse tracker loop |
| `0x1800023e0` / `0x1800021b0` | `getMonitors`: `EnumDisplayMonitors`, `GetMonitorInfoA`, `GetDeviceCaps` (HORZRES/VERTRES = pixels, HORZSIZE/VERTSIZE = mm); the aspect ratio comes from the GCD of width and height |
| `0x180005d80` | reads the arguments of `startCaptureMultiScreens`; target size = **`ceil(width / samplingRate)` × `ceil(height / samplingRate)`** |
| `0x1800037af` / `0x1800035a0` | shutdown handler: subclasses the Electron window (`SetWindowLongPtrA`). On `WM_QUERYENDSESSION` it calls JS (lamps off), on `WM_ENDSESSION` it does `Sleep(4000)` so the off command can still be sent |
| `0x18000c7f0` ff. | `startStream`: WASAPI `IAudioMeterInformation` on the default playback device; the **peak value** goes to JS every 40 ms (music mode) |

At the start, a buffer of 4 MB (`0x400000`) is allocated **once** and reused. After that, this
happens **every round** (outer loop):

1. A new `std::map<displayId, vector>` is created for the results.
2. **Per monitor**, everything is created again:
   `CreateDCW(L"DISPLAY", "\\.\DISPLAYn")`, `CreateCompatibleDC`, `CreateCompatibleBitmap(w/10, h/10)`, `SelectObject`.
3. `SetStretchBltMode(..., 3)`: **COLORONCOLOR**. This means there is no filtering: one pixel of every
   10×10 block is kept, the rest is thrown away.
4. `StretchBlt(..., SRCCOPY 0x00CC0020)`: the full screen is read through GDI.
   CAPTUREBLT is not set, so no overlays/layered windows.
5. `GetDIBits` (BITMAPINFOHEADER 40 bytes, 32 bpp, negative height = top-down).
6. Pixel loop (`0x180006a60`): per pixel, R (`>>16`), G (`>>8`) and B are added to a
   `std::vector<uint8_t>` **in three separate `push_back` calls**.
7. `DeleteObject` / `DeleteDC` ×2: everything is cleaned up again.
8. `napi_call_threadsafe_function`: on the JS thread, the vector is **copied** into a `Buffer`
   (`napi_create_buffer_copy`).
9. `sleep(interval)`, and again for as long as the "running" flag is set.

The interval is **10 ms + `syncSpeed`**:

| UI setting "sync speed" | `syncSpeed` | Pause per round |
|---|---|---|
| Extremely fast (default) | 0 | 10 ms |
| Fast | 10 | 20 ms |
| Normal | 20 | 30 ms |
| Slow | 100 | 110 ms |

The pause comes **after** the work, so the real frame rate is lower than 1000/interval.

### 10.3 The grid and picking colours (JS)

* Grid (`getColsAndRows`/`getAspectRatio`): with 16:9 and ≥ 2·(16+9) = 50 LEDs it is **16 columns × 9 rows**.
  Other ratios: 16:10 → 8×5, 4:3 → 4×3, 21:9 and 32:9 → also 16×9. With fewer LEDs: 6×5 or 3×2.
* **Sync area** (`syncArea`, 0 on the tested setup)
  * 0 = the grid covers the **whole screen**.
  * 1 = only the **middle part** (20 %–80 % of width and height).
* **Colour style** (`syncColor`, default 0)
  * 0 = **"Vivid"**: **one pixel** per cell, the middle one of the cell in the downscaled picture.
    Combined with COLORONCOLOR that is literally **one screen pixel per cell**, so it is prone to
    flicker with small details (HUD, text, explosions).
  * 1 = **"Soft"**: the **average** of all pixels in the cell.
* For the back of the monitor (location 1), only the **outermost row/column** of the grid is used:
  left, top, right (and bottom with 4 sides). If the top row is completely black (all channels < 10),
  it takes the **second row** (a simple letterbox correction, in both modes).

### 10.4 Game mode vs. Movie mode

`syncMode` per device (0 = Game, 1 = Movie). The **only** difference is this step of the pipeline
(pseudocode):

```js
if (syncMode === 1) { colors = averageOfLast10Frames(colors); colors = removeBlackEdges(16, 9, colors); }
```

| | **Game mode** (0) | **Movie mode** (1) |
|---|---|---|
| Smoothing | none: every frame goes straight to the strip | **moving average over the last 10 frames** (per cell, per channel) |
| Response | as fast as the capture (~10–30 ms delay) | slow: at ~60 rounds/s it trails by ~170 ms, and quick flashes are smeared out |
| Flicker | more (especially with "Vivid" = one pixel per cell) | much calmer |
| Black bars | only the default "top row black → second row" | **`removeBlackEdges`**: detects letterbox (black rows at the top/bottom, e.g. a 21:9 film) and pillarbox (black columns left/right, e.g. 4:3), and fills those edge cells with the colour of the nearest row/column with picture, so the LEDs do not go out |
| Capture load | identical | identical, because reading the screen is exactly the same |

So Movie mode is **neither heavier nor lighter** for the PC. It is only post-processing in JS, with a
slightly larger memory buffer (10 frames).

### 10.5 Post-processing (in both modes)

| Step | What it does | Setting |
|---|---|---|
| Colour calibration | `channel × (calibration/255)` for R/G/B | `colorCalibration` (255/255/255 = off) |
| Almost black → black | all channels ≤ 20 → (0,0,0) | fixed (threshold 20) |
| "Dominant colour" boost | if one channel is ≥ 200 and the other two are ≤ 50, that channel ×1.5 and the others 0 | fixed |
| Wire map | channel order (RGB/GRB/…) | `wireMap` (RGB on the tested strip) |
| Saturation boost | HSL saturation **×3** | `syncSaturation` (off by default) |
| **USB power limit** | if **R+G+B > 255**, everything is scaled until the sum is 255. **White (255,255,255) becomes (85,85,85)** | `isLightCompression`, "USB Power Optimization" in the UI, **ON by default** |

The USB power limit explains why white and light colours look dull in DX Light. It protects the USB
port (500 mA with USB 2.0) against too much current. A replacement needs this too (or a global
brightness limit), but smarter: for example a **total budget for the whole strip** instead of per LED.

### 10.6 What "FPS optimization in games" really does

* It starts an extra native thread that calls `GetCursorPos` every **100 ms** and reports `true` when
  the mouse position has **changed**.
* In main: while that flag is `true`, incoming capture frames are **thrown away** (not processed and
  not sent).
* **The GDI capture simply keeps running.** So the heavy step (the one that hurts the game) is not
  reduced. Only the JS processing and the USB writes go away.
* The result in shooters: while aiming (the mouse moves), **the strip freezes**.

### 10.7 LED layout of the tested strip (calculated, and confirmed by eye on 2026-11-05)

Checked by lighting one part at a time: 1–17 red = left ✅, 18–46 green = top ✅, 47–63 blue = right ✅,
LED 1 = bottom left ✅, LED 63 = bottom right ✅, transitions 17↔18 and 46↔47 exactly in the top
corners ✅. The **Test pattern** button in OpenGlow shows the same colours per side.

Configuration (`%APPDATA%\quiklight-desktop\config.json`): device `000603` "PC SYNC Backlight",
63 LEDs, `location 1` (back), `edgeNumber 3` (left, top, right), `installationMethod 0`, 27".
Product table for `000603` @ 27": **29 horizontal, 17 vertical**. 17 + 29 + 17 = 63 ✓

Order: **LED 1 bottom left → up → top edge from left to right → down the right → LED 63 bottom right.**

How the app divides the remainder (cells that get 2 or 3 LEDs):

| Edge | Cells (16×9 grid) | LEDs per cell | LED numbers |
|---|---|---|---|
| Left (row 8 → 0, bottom → top) | 9 | 1,2,2,2,**3**,2,2,2,1 | 1–17 |
| Top (column 0 → 15) | 16 | 1,1,2,2,2,2,2,2,2,2,2,2,2,2,1,2 | 18–46 |
| Right (row 0 → 8, top → bottom) | 9 | 1,2,2,2,**3**,2,2,2,1 | 47–63 |

Note that the app only sends **34 different colours** to 63 LEDs (one per edge cell, as a segment
`[start, R, G, B, end]`). Taking a separate sample per LED gives a much smoother gradient.

### 10.8 Who is who?

* **Robobloq** (深圳市魔块智能有限公司, Shenzhen) supplies the **platform**: controller firmware, app, protocol.
* The product table in the app contains **about 29 brands/manufacturers** that sell their strips on
  this platform.
* The tested strip (`000603`) comes from **东莞市大显光照明科技有限公司**, "Dongguan **Da Xian** Lighting".
  That is where the name **"DX" Light** comes from.

### 10.9 What this means for a replacement

| DX Light does | Do this instead |
|---|---|
| GDI `StretchBlt` on the whole desktop | DXGI Desktop Duplication / Windows.Graphics.Capture, or PipeWire/wlr-screencopy on Linux |
| Create and throw away DCs, bitmap, map and vectors every round | Allocate once and reuse |
| COLORONCOLOR + one pixel per cell | Downscale on the GPU with real filtering (mipmaps/box filter), then average per LED |
| 3× `push_back` per pixel, a Buffer copy, JS objects | A fixed buffer, one memcpy, and everything in native code |
| Movie: average over 10 frames | EMA (`c += α·(new−c)`) with an adjustable α, and possibly "fast up, slow down" |
| Mouse moves → throw frames away | Simply capture less often (30–60 Hz) and only send when the colours change |
| Sum R+G+B ≤ 255 per LED | A power budget for the whole strip, or a global brightness limit |
| Black bar detection only in Movie | Always on, with hysteresis (only switch after a few stable seconds) |

## 11. All settings in the Settings window

| Setting (UI) | Key | What it really does | Effect on the picture | Effect on PC/game |
|---|---|---|---|---|
| **Auto-start on boot** | (auto-launch) | Adds DX Light to the Windows autostart (`HKCU\...\Run`), where it starts hidden in the system tray | – | DX Light always runs in the background (~250 MB of Electron + capture as soon as sync is on) |
| **Synchronization speed** | `syncSpeed` 0/10/20/100 | Pause between captures: 10 / 20 / 30 / 110 ms | Faster = more direct response, but also more flicker in Game mode | **Largest influence on the load.** "Extremely fast" ≈ up to ~100 GDI captures/s. "Normal" (30 ms) cuts the load to a half or a third, which is barely visible on an LED strip |
| **USB Power Optimization** | `isLightCompression` (on by default) | Per LED: if R+G+B > 255, everything is scaled until the sum is 255 | **Large**: white → (85,85,85), pastels and light colours turn dark and grey. Bright primary colours (pure red/green/blue) stay the same | None. Only protects the USB port against too much current |
| **Synchronization color** | `syncColor` 0 = Vivid, 1 = Soft | Vivid = **1 pixel** per grid cell (16×9). Soft = **average** of the whole cell | Vivid: brighter, but jumpy and flickering colours (HUD, text and small details "win"). Soft: calmer and more realistic, a bit duller | Negligible (only some JS arithmetic) |
| **Synchronization saturation** | `syncSaturation` | Saturation (HSL) **×3**, capped at 100 % | Large: everything turns garish, and skin tones and greys get a colour cast | Negligible |
| **FPS optimization in games** | `fpsOptimization` | An extra thread checks every 100 ms whether the mouse moved; if so, frames are thrown away | The strip **freezes** while the mouse moves (aiming in shooters) | **Practically no gain**: the heavy GDI capture simply keeps running. Only the JS processing and the USB writes go away |
| **Run as administrator** | registry | Sets `~ RUNASADMIN` in `HKCU\...\AppCompatFlags\Layers` for `DX Light.exe` and restarts; from then on there is always a UAC prompt | – | No noticeable effect on sync. GDI can read the desktop without admin rights too. Only relevant for edge cases (e.g. games that run as admin themselves and block overlays) |
| Per device: **Game / Movie mode** | `syncMode` | See §10.4 | Movie: calm and slow (10-frame average), black bars are hidden | Identical |

### Decompiled code

Do **not** put decompiled Robobloq code in this repository. Use it for reference only.

### Source locations in the bundle (for digging further)

After unpacking `app.asar` and running js-beautify on `.webpack/main/index.js` (webpack module IDs):

| Module | Contents |
|---|---|
| `51800` | VID/PID constants |
| `18798` | default device configuration (lampsAmount, wireMap, etc.) |
| `60895` | "RB"/"SC" protocol for the strip (action table, checksum) |
| `5786` | HID transport (64-byte chunks, report ID 0) |
| `5503` | serial transport (115200 baud) |
| `82553` | keyboard/mouse protocol (CRC16, poly 0x5343) |
| `90337` | screen sync pipeline (zones, smoothing, sending) |
| `54790` | zone sampling (average or middle pixel), `getColsAndRows` |
| `2930` | `getAspectRatio` (grid), `borderIndexes` |
| `79539` | `lowLightForSync` (saturation ×3, USB power limit), `removeBlackEdges` |
| `32071` | `convertToBlack` (threshold + dominant colour boost) |
| `42127` | colour calibration, wire map |
| main ≈ line 34398 | product table (device ID → manufacturer, LEDs per monitor size) |
| renderer ≈ line 38690 | UI choice Game mode (0) / Movie mode (1) |
| main ≈ line 34640 | starting the workers, `syncInterval`, `samplingRate` |
