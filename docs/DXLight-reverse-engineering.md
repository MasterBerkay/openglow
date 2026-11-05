# DX Light 3.11.0 – Reverse-engineering notities

Doel: begrijpen hoe DX Light (Robobloq) de USB-ambilightstrip aanstuurt, zodat er een eigen,
snellere open-source app (eerst Linux/Hyprland, later Windows) gebouwd kan worden.

> Dit document beschrijft het **protocol en de werking**. Herimplementeer het zelf; kopieer geen
> code of assets uit de Robobloq-bundle (die zijn auteursrechtelijk beschermd). Interoperabiliteit
> met je eigen hardware is precies waar zo'n protocolbeschrijving voor dient.

Status: afgeleid uit de code (statische analyse) en **live bevestigd op de strip** (2026-11-04, zie §9).

---

## 1. Wat is DX Light eigenlijk?

| Onderdeel | Bevinding |
|---|---|
| Installatie | `C:\Program Files\DX Light\` |
| Framework | **Electron** (Chromium + Node.js), webpack-bundle in `resources/app.asar` |
| Interne naam | `quiklight-desktop` v3.11.0 – repo `Warren-Robobloq/QuikLight-Desktop` (privé) |
| Relatie met je oude app | Dit **is** QuikLight onder een nieuwe naam (`appId com.robobloq.dxlight`). Zelfde codebasis, zelfde problemen. |
| Native modules | `@warren-robobloq/quiklight` (eigen C++ addon `quiklight.node`, 300 KB), `node-hid`, `serialport`, `usb` |
| Telemetrie | Sentry crash-reporter + `machineId` |
| Updates | `http://static.robobloq.cn/apps/qobo/` (let op: http, geen https) |

### Processen/threads

```
Electron main process
 ├─ Worker "取色线程" (colour capture)  -> quiklight.startCaptureMultiScreens(cb, displays, interval, samplingRate)
 ├─ Worker "鼠标线程" (mouse, optioneel) -> quiklight.startMouseTracking(cb, 100 ms)
 ├─ Worker audio (muziekmodus)          -> quiklight.startStream(cb, 40 ms)   (WASAPI peak meter)
 └─ alle kleurverwerking + HID-writes draaien in de **main process** (JS)
Renderer (React UI) – alleen instellingen, praat via IPC met main
```

---

## 2. Hardware / USB

Jouw strip (gezien in Apparaatbeheer):

```
USB\VID_1A86&PID_FE07            USB Composite Device (serial "0123456789")
 ├─ MI_00  HID vendor-defined     <- hier praat de app mee  (manufacturer string "ROBOBLOQ")
 └─ MI_01  HID keyboard           (waarschijnlijk voor knoppen/hotkeys op de controller)
```

`0x1A86` = WCH (QinHeng), het is dus een WCH-microcontroller (CH32V/CH55x-familie) met HID-firmware.

Alle product-ID's uit de code:

| Naam | VID | PID | Transport |
|---|---|---|---|
| `LIGHT` (jouw strip) | `0x1A86` | `0xFE07` | HID, interface 0 |
| `CDC` (oudere strip) | `0x1A86` | `0xFE0C` | USB-serieel, 115200 8N1 |
| `KEYBOARD` | `0x145F` | `0x0339` | HID, interface 2 (ander protocol) |
| `MOUSE` | `0x145F` | `0x0377` | HID, interface 2 (ander protocol) |
| `DONGLE` | `0xFFAA` | `0x5656` | 2.4 GHz/BLE-dongle |
| `BLE` | `0xFFAA` | `0x5555` | Bluetooth-strip |

Detectie-filter voor jouw type: `vendorId==0x1A86 && productId==0xFE07 && interface==0 && manufacturer=="ROBOBLOQ"`.

---

## 3. Transportlaag (HID)

* Output reports van **64 bytes**, met report-ID `0x00` ervoor (dus 65 bytes naar `hid_write`).
* Is een pakket langer dan 64 bytes, dan knipt de app het op in brokken van 64 en stuurt die
  achter elkaar (elk met `0x00` ervoor). Het laatste brok is korter, en dat accepteert node-hid/hidapi
  gewoon (de driver vult het aan).
* Antwoorden komen binnen als input reports die beginnen met `"RB"` of `"SC"`. Byte 3 is het
  sequence-ID waarmee de app een antwoord aan een request koppelt.
* `write()` wacht **200 ms** op een antwoord; `writeWithoutResponse()` wacht niet. Voor de
  screen-sync wordt `writeWithoutResponse` gebruikt.
* Een unsolicited report met byte 4 = `0xF1` (241) betekent "sync-screen status": byte 6 = aan/uit
  (bijvoorbeeld als je op de knop van de controller drukt).

Op Linux zie je dit als `/dev/hidrawN`. Je hebt een udev-regel nodig om zonder root te schrijven:

```
# /etc/udev/rules.d/70-dxlight.rules
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1a86", ATTRS{idProduct}=="fe07", MODE="0660", TAG+="uaccess"
```

---

## 4. Pakketformaat – "RB" commando's (strip, PID FE07/FE0C)

```
offset  size  veld
0       2     "RB"  (0x52 0x42)
2       1     totale lengte van het pakket (incl. header en checksum)
3       1     sequence-ID (loopt 2..254 en begint dan weer bij 1, gedeeld over alle commando's)
4       1     actie (zie tabel)
5..n-2        payload
n-1     1     checksum = (som van alle voorgaande bytes) mod 256
```

Checksum-voorbeeld in C: `uint8_t cs=0; for(i=0;i<len-1;i++) cs+=buf[i]; buf[len-1]=cs;`

### Actietabel

| Actie | Hex | Payload | Pakketlengte |
|---|---|---|---|
| `setSyncScreen` | `0x80` | zie §5 (ander header-formaat!) | variabel |
| `writeDeviceInfo` | `0x81` | `u16BE a, u8 b, u8 c, u8 1, u16BE lampCount` | 13 |
| `readDeviceInfo` | `0x82` | – | 6 |
| `readDeviceUUID` | `0x83` | – | 6 |
| `setLedEffect` | `0x85` | `u8 effectType, u8 effectIndex` | 8 |
| `setSectionLED` | `0x86` | N × segment van 5 bytes (zie §5) | 6 + 5N |
| `setBrightness` | `0x87` | `u8 brightness` | 7 |
| `setAutoOff` | `0x89` | `u8 enable, u8 minutes` | 8 |
| `setDynamicSpeed` | `0x8A` | `u8 speed` | 7 |
| `setSoundSensitivity` | `0x8B` | `u8 value` | 7 |
| `setExternalAudio` | `0x91` | `u16BE value` | 8 |
| `setOpenUrl` | `0x93` | `u8` (app stuurt 0 na connect) | 7 |
| `setLampsAmount` | `0x95` | `u8 count` (firmware ≥ 1.7.1) | 7 |
| `setWhiteBright` | `0x96` | `u8 mode, u8 value` | 8 |
| `turnOffLight` | `0x97` | – | 6 |
| `setComputerRhythm` | `0x98` | `u8, u8` (muziek vanaf de pc) | 8 |

### Antwoord op `readDeviceInfo` (0x82)

| Bytes | Betekenis |
|---|---|
| 5..7 | device-ID (hex, bijvoorbeeld `000202`; bepaalt welke kleurcorrectie wordt gebruikt) |
| 8 | displaySize (monitorformaat in inch) |
| 11 | aantal LEDs (`lampsAmount`) |
| 12..19 | UUID (8 bytes) |
| 21..23 | firmwareversie `major.minor.patch` |

Na het verbinden stuurt de app `readDeviceInfo`, wacht 80 ms en stuurt `setOpenUrl(0)`.

> **Pas op:** `writeDeviceInfo` (0x81) schrijft configuratie naar de controller. Test daar niet blind
> mee. Lezen en kleuren zetten is veilig.

---

## 5. Kleuren sturen

### 5a. `setSectionLED` (0x86) – statische kleur / oudere firmware

Payload = een lijst segmenten van **5 bytes**:

```
[startLed, R, G, B, endLed]     (LED-indices 1-based, inclusief)
```

Voorbeeld: de hele strip van 60 LEDs rood:

```
52 42 0B <id> 86  01 FF 00 00 3C  <cs>
```

Bij firmware ≤ 1.0.2 en meer dan 57 bytes payload stuurt de app per 55 bytes (11 segmenten) een
apart pakket, met 20 ms pauze ertussen.

### 5b. `setSyncScreen` (0x80) – live ambilight (firmware > 1.0.2)

Dit is het commando voor de schermsync. Let op het **afwijkende header-formaat** ("SC" met een 16-bit lengte):

```
offset  size  veld
0       2     "SC"  (0x53 0x43)
2       2     totale lengte, u16 big-endian
4       1     sequence-ID
5       1     0x80
6..n-2        N × segment [startLed, R, G, B, endLed]
n-1     1     checksum = som mod 256
```

De app maakt voor elke "zone" langs de rand één segment. Het aantal LEDs per zone en de
volgorde (rondom of alleen links/rechts) hangen af van `location`, `edgeNumber` (3 of 4 zijden),
`installationMethod`, `lampsAmount` en het monitorformaat. Elk frame wordt dus als één pakket met
alle segmenten verstuurd (meerdere HID-reports van 64 bytes).

### Kleurverwerking per frame (in JS, main process)

1. Native capture levert een `Uint8` RGB-buffer van het verkleinde scherm (zie §6).
2. De buffer wordt omgezet naar een **array van `{red,green,blue}`-objecten, één per pixel**.
3. Per zone een gemiddelde of het middelste pixel (instelling `syncColor`), standaard binnen de
   buitenste 20–80 %-band van het beeld; staande monitoren worden 270° geroteerd.
4. `batchColorCalibration` (een witbalans-factor per kanaal, `colorCalibration` r/g/b).
5. `syncMode==1` → **temporal smoothing**: gemiddelde over de laatste **10 frames**, en dan
   `removeBlackEdges` (correctie voor zwarte balken).
6. `convertToBlack`: kanalen onder een drempel (20) gaan naar 0; `ajustColorOrder` voor de
   `wireMap` (RGB/GRB/…); `lowLightForSync` dimt per device-ID.
7. Segmenten bouwen → `setSyncScreen`.

---

## 6. Schermcapture – en waarom je fps zakt

De native addon `quiklight.node` exporteert:

```
getMonitors()                    -> [{displayId,width,height,widthMM,heightMM,isPrimary,aspectRatio,...}]
startCaptureMultiScreens(cb, displays, intervalMs, samplingRate)   / stopCaptureMultiScreens()
startCaptureScreen(...)          / stopCaptureScreen()
startMouseTracking(cb, ms)       / stopMouseTracking()
startStream(cb, ms)              / stopStream()      (WASAPI IAudioMeterInformation peak)
shutdownHandler(cb)
```

Geïmporteerde Win32-API's voor capture: `CreateDCW/CreateDCA`, `CreateCompatibleDC`,
`CreateCompatibleBitmap`, `SetStretchBltMode`, **`StretchBlt`**, **`BitBlt`**, `GetDIBits`,
`EnumDisplayMonitors`. **Geen** DXGI, D3D11 of Windows.Graphics.Capture.

Instellingen (hardcoded in main):

```
syncInterval = 10 ms   (+ instelbare "syncSpeed")  -> standaard ~100 captures per seconde
samplingRate = 10      -> beeld wordt met StretchBlt verkleind tot breedte/10 × hoogte/10
audioInterval = 40 ms
```

### Oorzaken van de performancedrops in games

1. **GDI-capture van de desktop met ~100 Hz.** `BitBlt`/`StretchBlt` op een scherm-DC dwingt DWM
   om het gecomponeerde frame van de GPU terug te lezen naar het CPU-geheugen (een GPU→CPU-sync).
   Dat geeft stalls in de GPU-pipeline van de game, dus frametime-spikes en stotteren, vooral
   met VRR/G-Sync en bij hoge fps. Bij exclusive-fullscreen games ziet GDI vaak zelfs alleen zwart.
2. **Veel te hoge capture-frequentie.** 100 Hz is zinloos voor een LED-strip; 30–60 Hz is ruim
   voldoende, en het oog ziet het verschil op een strip niet.
3. **Zware JS-verwerking in de Electron main process.** Per frame (2560×1440 → 256×144 =
   ~37.000 pixels) wordt een object per pixel aangemaakt. Bij 100 fps zijn dat ~3,7 miljoen
   objecten per seconde, dus constante garbage collection en CPU-load. Daarnaast nog `postMessage`
   van de hele buffer tussen worker en main.
4. **De "FPS optimization"-optie is een pleister.** Die start een muis-thread die elke 100 ms rapporteert;
   bij activiteit worden frames gewoon **overgeslagen** (`$e`-vlag). Het capture-probleem zelf blijft.
5. Electron zelf (Chromium + Node) draait altijd mee op de achtergrond, met 250 MB op schijf.

---

## 7. Aanbevolen architectuur voor je eigen app

**Taal:** Rust (of C++). Eén klein native binary, geen Electron. UI optioneel apart (Tauri, GTK4/libadwaita, of Qt).

```
capture  ->  GPU-downscale naar bv. 64×36  ->  zones middelen  ->  smoothing  ->  HID write
(30–60 Hz, eigen thread)                        (alles in een vaste buffer, geen allocaties per frame)
```

| Laag | Linux (CachyOS/Hyprland) | Windows (later) |
|---|---|---|
| Capture | `wlr-screencopy` / `hyprland-toplevel-export` of xdg-desktop-portal ScreenCast → **PipeWire** (dmabuf, zero-copy) | **DXGI Desktop Duplication** of **Windows.Graphics.Capture** (GPU-texture, geen DWM-readback) |
| Downscale | GPU-shader / Vulkan compute, of mipmap van de dmabuf | D3D11 `GenerateMips` of een compute shader, en alleen de kleine texture naar de CPU kopiëren |
| HID | `hidraw` (crate `hidapi` met de linux-native backend) | `hidapi` |
| Audio-modus | PipeWire monitor-stream | WASAPI loopback |

Belangrijke ontwerpkeuzes:

* Lees nooit het volledige frame naar de CPU, alleen het verkleinde (bijvoorbeeld 64×36) beeld.
* Gebruik een vaste framerate (bijvoorbeeld 30 of 60 Hz) en **stuur alleen als de kleuren echt veranderd zijn**.
* Smoothing met een exponentieel voortschrijdend gemiddelde (`c = c + α·(new−c)`) in plaats van een buffer van 10 frames:
  dat kost minder geheugen en geeft minder vertraging.
* Gamma/kleurcorrectie en wireMap in een lookup-tabel.
* Voorkom dat de capture-thread wacht op de HID-write (een kanaal of ring-buffer met één plek: de nieuwste wint).
* Optioneel: een "game mode" die bij fullscreen de capture-resolutie/-Hz verder verlaagt.

---

## 8. Volgende stappen

1. ~~Live-test van het protocol~~ ✅ gedaan, zie §9.
2. Zone-layout uitzoeken: `getOtherSideProto` / `getBackSideProto` / `borderIndexes` precies
   uitwerken (welke LED-index hoort bij welke schermzone), of zelf een configureerbare layout maken
   zoals Hyperion dat doet.
3. Een minimale Rust-CLI: Wayland-capture → 64×36 → zones → `setSyncScreen` → meten.
4. Optioneel: het USB-verkeer van DX Light opnemen met **Wireshark + USBPcap** als controle (vooral voor
   `setSyncScreen` met het exacte aantal segmenten van jouw strip).

## 9. Live-test (2026-11-04) – bevestigd

Testscript: [`tools/hidtest/rb.js`](../tools/hidtest/rb.js), een eigen implementatie op basis van `node-hid`.
DX Light moet uit staan, anders overschrijft de app je kleuren.

```bash
node rb.js info              # readDeviceInfo
node rb.js color 63 255 0 0  # hele strip rood (setSectionLED)
node rb.js sync 63           # SC-frame met 4 vlakken
node rb.js off               # turnOffLight
```

**Jouw strip:**

| Veld | Waarde |
|---|---|
| HID-pad | interface 0, usagePage `0xFF00`, usage `1`, product `"USBHID"`, manufacturer `"ROBOBLOQ"` |
| deviceId | `000603` |
| displaySize | 27" |
| lampsAmount | **63 LEDs** |
| firmware | **1.8.2** (> 1.0.2, dus `setSyncScreen` wordt gebruikt) |

Ruw antwoord op `readDeviceInfo`:

```
52 42 19 02 82 | 00 06 03 | 1b | 01 00 | 3f | cd ab c6 7b 2b bd be e4 | 7f | 01 08 02 | 00 ...
 RB  len seq act  deviceId   27"   ?     63    uuid (8 bytes)           ?    fw 1.8.2
```

Het antwoord heeft lengte 25 (`0x19`), maar byte 24 is `0x00` en komt **niet** overeen met de
som-checksum. De app controleert de checksum van antwoorden ook niet; negeer hem bij het parsen.

**Bevestigd werkend (visueel gecontroleerd):**

| Test | Pakket | Resultaat |
|---|---|---|
| Hele strip rood | `52 42 0b 02 86 01 ff 00 00 3f 66` | ✅ |
| Groen / blauw | idem met `00 ff 00` / `00 00 ff` | ✅ (kleurvolgorde RGB klopt, geen wireMap-swap nodig) |
| 4 vlakken via `setSyncScreen` | `53 43 00 1b 02 80` + 4 segmenten + checksum | ✅ |

Conclusies: de transportlaag (report-ID `0x00` + 64-byte chunks), de checksum en het segmentformaat
`[start, R, G, B, end]` (1-based, inclusief) kloppen. Een `SC`-frame van 4 segmenten (27 bytes) past
in één HID-report. Een frame met één segment per LED (63 × 5 + 7 = 322 bytes) zou 6 reports kosten.

## 10. Zo werkt de schermsync precies (volledige pipeline)

### 10.1 Overzicht

```
[native thread, quiklight.node]                 [Electron main process, JS]
 elke ronde:                                     Worker -> postMessage(Buffer)
  per monitor:                                    │  (FPS-optimalisatie aan + muis beweegt? -> frame weggooien)
   CreateDCW("DISPLAY")                           ▼
   CreateCompatibleDC + CreateCompatibleBitmap   Buffer -> array {red,green,blue} per pixel
   SetStretchBltMode(COLORONCOLOR)                ▼
   StretchBlt(volledig scherm -> breedte/10 × hoogte/10, SRCCOPY)
   GetDIBits (32-bit, top-down)                  16×9-raster: per vak 1 pixel of een gemiddelde
   per pixel R,G,B één voor één in een std::vector  ▼
   DeleteObject/DeleteDC (alles weer weg)        kleurkalibratie
  napi_call_threadsafe_function(Buffer-kopie)     ▼
  sleep(10 ms + syncSpeed)                       [Movie mode] gemiddelde over 10 frames + zwarte balken wegwerken
                                                  ▼
                                                 vakken -> LED-segmenten -> drempel/boost -> USB-stroomlimiet
                                                  ▼
                                                 "SC"-pakket 0x80 -> HID (64-byte reports)
```

### 10.2 De native capture (disassembly van `quiklight.node`)

Volledig gedecompileerd met **Ghidra 12.2** (headless, alle 1007 functies, 0 fouten) en
gecontroleerd tegen de disassembly met capstone. Functie-adressen bij ImageBase `0x180000000`:

| Adres | Functie |
|---|---|
| `0x1800067b0` | thread-body van `startCaptureMultiScreens` (de lus hieronder) |
| `0x180004fd0` | `startCaptureScreen` (één scherm, `BitBlt` zonder verkleinen) |
| `0x180008843` | muis-tracker-lus |
| `0x1800023e0` / `0x1800021b0` | `getMonitors`: `EnumDisplayMonitors`, `GetMonitorInfoA`, `GetDeviceCaps` (HORZRES/VERTRES = pixels, HORZSIZE/VERTSIZE = mm); de beeldverhouding komt uit de ggd van breedte en hoogte |
| `0x180005d80` | argumenten van `startCaptureMultiScreens` inlezen; doelgrootte = **`ceil(breedte / samplingRate)` × `ceil(hoogte / samplingRate)`** |
| `0x1800037af` / `0x1800035a0` | shutdown-handler: subclasst het Electron-venster (`SetWindowLongPtrA`). Bij `WM_QUERYENDSESSION` roept hij JS aan (lampen uit), bij `WM_ENDSESSION` doet hij `Sleep(4000)` zodat het uit-commando nog verstuurd kan worden |
| `0x18000c7f0` e.v. | `startStream`: WASAPI `IAudioMeterInformation` op het standaard afspeelapparaat; de **piekwaarde** gaat elke 40 ms naar JS (muziekmodus) |

Bij de start wordt **één keer** een buffer van 4 MB (`0x400000`) gealloceerd en hergebruikt.
Daarna gebeurt dit **per ronde** (buitenste lus):

1. Er wordt een nieuwe `std::map<displayId, vector>` aangemaakt voor de resultaten.
2. **Per monitor** wordt alles opnieuw aangemaakt:
   `CreateDCW(L"DISPLAY", "\\.\DISPLAYn")`, `CreateCompatibleDC`, `CreateCompatibleBitmap(w/10, h/10)`, `SelectObject`.
3. `SetStretchBltMode(..., 3)`: **COLORONCOLOR**. Dat betekent dat er geen filtering plaatsvindt:
   van elk blok van 10×10 pixels blijft er één over, de rest wordt weggegooid.
4. `StretchBlt(..., SRCCOPY 0x00CC0020)`: het volledige scherm wordt via GDI uitgelezen.
   CAPTUREBLT staat niet aan, dus geen overlays/layered windows.
5. `GetDIBits` (BITMAPINFOHEADER 40 bytes, 32 bpp, negatieve hoogte = top-down).
6. Pixellus (`0x180006a60`): per pixel worden R (`>>16`), G (`>>8`) en B **als drie losse
   `push_back`-aanroepen** in een `std::vector<uint8_t>` gezet.
7. `DeleteObject` / `DeleteDC` ×2: alles wordt weer opgeruimd.
8. `napi_call_threadsafe_function`: in de JS-thread wordt van de vector een `Buffer` **gekopieerd**
   (`napi_create_buffer_copy`).
9. `sleep(interval)`, en dan opnieuw zolang de "running"-vlag staat.

Het interval is **10 ms + `syncSpeed`**:

| UI-instelling "sync speed" | `syncSpeed` | Pauze per ronde |
|---|---|---|
| Extreem snel (standaard) | 0 | 10 ms |
| Snel | 10 | 20 ms |
| Normaal | 20 | 30 ms |
| Langzaam | 100 | 110 ms |

De pauze komt **na** het werk, dus de echte framerate ligt lager dan 1000/interval.

### 10.3 Het raster en de kleurbepaling (JS)

* Raster (`getColsAndRows`/`getAspectRatio`): bij 16:9 en ≥ 2·(16+9) = 50 LEDs is het **16 kolommen × 9 rijen**.
  Andere verhoudingen: 16:10 → 8×5, 4:3 → 4×3, 21:9 en 32:9 → óók 16×9. Bij minder LEDs: 6×5 of 3×2.
* **Sync area** (`syncArea`, jij: 0)
  * 0 = het raster beslaat het **hele scherm**.
  * 1 = alleen het **middelste stuk** (20 %–80 % van breedte en hoogte).
* **Kleurstijl** (`syncColor`, standaard 0)
  * 0 = **"Vivid"**: per vak wordt **één pixel** genomen, het middelste van het vak in het verkleinde beeld.
    Samen met COLORONCOLOR is dat letterlijk **één schermpixel per vak**, dus gevoelig voor flikkeren
    bij kleine details (HUD, tekst, explosies).
  * 1 = **"Soft"**: het **gemiddelde** van alle pixels in het vak.
* Voor de achterkant van de monitor (location 1) worden alleen de **buitenste rij/kolom** van het
  raster gebruikt: links, boven, rechts (en onder bij 4 zijden). Is de bovenste rij helemaal
  zwart (alle kanalen < 10), dan neemt hij de **tweede rij** (simpele letterbox-correctie, in beide modi).

### 10.4 Game mode vs. Movie mode

`syncMode` per apparaat (0 = Game, 1 = Movie). Het **enige** verschil zit in deze regel van de pipeline:

```js
if (syncMode === 1) { kleuren = gemiddeldeVanLaatste10Frames(kleuren); kleuren = removeBlackEdges(16, 9, kleuren); }
```

| | **Game mode** (0) – jouw instelling | **Movie mode** (1) |
|---|---|---|
| Smoothing | geen: elk frame gaat direct naar de strip | **voortschrijdend gemiddelde over de laatste 10 frames** (per vak, per kanaal) |
| Reactiesnelheid | zo snel als de capture (~10–30 ms vertraging) | traag: bij ~60 rondes/s is dat ~170 ms "naslepen", en snelle flitsen worden uitgesmeerd |
| Flikkeren | meer (zeker met "Vivid" = één pixel per vak) | veel rustiger |
| Zwarte balken | alleen de standaard "bovenste rij zwart → tweede rij" | **`removeBlackEdges`**: herkent letterbox (zwarte rijen boven/onder, bv. 21:9-film) en pillarbox (zwarte kolommen links/rechts, bv. 4:3), en vult die randvakken met de kleur van de dichtstbijzijnde rij/kolom met beeld, zodat de LEDs niet uitgaan |
| Capture-belasting | identiek | identiek, want het schermuitlezen is precies hetzelfde |

Movie mode is dus **niet zwaarder of lichter** voor je pc. Het is alleen nabewerking in JS.
Een iets grotere geheugenbuffer (10 frames) is het enige verschil.

### 10.5 Nabewerking (in beide modi)

| Stap | Wat het doet | Instelling |
|---|---|---|
| Kleurkalibratie | `kanaal × (calibratie/255)` per R/G/B | `colorCalibration` (jij: 255/255/255 = uit) |
| Bijna-zwart → zwart | alle kanalen ≤ 20 → (0,0,0) | vast (drempel 20) |
| "Dominante kleur"-boost | is één kanaal ≥ 200 en zijn de andere twee ≤ 50, dan dat kanaal ×1,5 en de andere op 0 | vast |
| Wire map | kanaalvolgorde (RGB/GRB/…) | `wireMap` (jij: RGB) |
| Saturatie-boost | HSL-verzadiging **×3** | `syncSaturation` (standaard uit) |
| **USB-stroomlimiet** | is **R+G+B > 255**, dan wordt alles geschaald tot de som 255 is. **Wit (255,255,255) wordt dus (85,85,85)** | `isLightCompression`, in de UI "USB Power Optimization", **standaard AAN** |

De USB-stroomlimiet verklaart waarom wit en lichte kleuren in DX Light flets ogen. Hij beschermt de
USB-poort (500 mA bij USB 2.0) tegen te veel stroom. In je eigen app wil je dit ook
(of een globale helderheidslimiet), maar slimmer: bijvoorbeeld een **totaalbudget over de hele strip**
in plaats van per LED.

### 10.6 "FPS optimization in games" ontmaskerd

* Start een extra native thread die elke **100 ms** `GetCursorPos` aanroept en `true` meldt als de
  muispositie **veranderd** is.
* In main: zolang die vlag `true` is, worden binnenkomende capture-frames **weggegooid** (niet verwerkt en niet verzonden).
* **De GDI-capture blijft gewoon doorlopen.** De zware stap (die de game hindert) wordt dus niet
  verminderd. Alleen de JS-verwerking en de USB-writes vallen weg.
* Gevolg in shooters: zolang je richt (de muis beweegt), **bevriest de strip**.

### 10.7 LED-indeling van jouw strip (berekend, en op 2026-11-05 visueel bevestigd)

Getest met [`tools/hidtest/phase.js`](../tools/hidtest/phase.js) (`node phase.js 1|2|3|4|off`):
1–17 rood = links ✅, 18–46 groen = boven ✅, 47–63 blauw = rechts ✅, LED 1 = linksonder ✅,
LED 63 = rechtsonder ✅, overgangen 17↔18 en 46↔47 precies in de bovenhoeken ✅.

Jouw config (`%APPDATA%\quiklight-desktop\config.json`): device `000603` "PC SYNC Backlight",
63 LEDs, `location 1` (achterkant), `edgeNumber 3` (links, boven, rechts), `installationMethod 0`, 27".
Producttabel voor `000603` @ 27": **29 horizontaal, 17 verticaal**. 17 + 29 + 17 = 63 ✓

Volgorde: **LED 1 linksonder → omhoog → bovenrand van links naar rechts → rechts omlaag → LED 63 rechtsonder.**

Restverdeling van de app (vakken die 2 of 3 LEDs krijgen):

| Rand | Vakken (16×9-raster) | LEDs per vak | LED-nummers |
|---|---|---|---|
| Links (rij 8 → 0, onder → boven) | 9 | 1,2,2,2,**3**,2,2,2,1 | 1–17 |
| Boven (kolom 0 → 15) | 16 | 1,1,2,2,2,2,2,2,2,2,2,2,2,2,1,2 | 18–46 |
| Rechts (rij 0 → 8, boven → onder) | 9 | 1,2,2,2,**3**,2,2,2,1 | 47–63 |

Merk op dat de app maar **34 verschillende kleuren** naar 63 LEDs stuurt (één per randvak, als
segment `[start, R, G, B, eind]`). In je eigen app kun je per LED een eigen sample nemen, wat een
veel vloeiender verloop geeft.

### 10.8 Wie is wie?

* **Robobloq** (深圳市魔块智能有限公司, Shenzhen) levert het **platform**: controller-firmware, app, protocol.
* De producttabel in de app bevat **ca. 29 merken/fabrikanten** die hun strips op dit platform verkopen.
* Jouw strip (`000603`) komt van **东莞市大显光照明科技有限公司**, "Dongguan **Da Xian** Lighting".
  Daar komt de naam **"DX" Light** vandaan.

### 10.9 Wat dit betekent voor je eigen app

| DX Light doet | Doe in plaats daarvan |
|---|---|
| GDI `StretchBlt` op het hele bureaublad | DXGI Desktop Duplication / Windows.Graphics.Capture, of PipeWire/wlr-screencopy op Linux |
| Elke ronde DC's, bitmap, map en vectors aanmaken en weggooien | Eén keer alloceren en hergebruiken |
| COLORONCOLOR + één pixel per vak | Op de GPU verkleinen met echte filtering (mipmaps/box filter), en dan per LED middelen |
| Per pixel 3× `push_back`, Buffer-kopie, JS-objecten | Vaste buffer, één memcpy, en alles in native code |
| Movie: gemiddelde over 10 frames | EMA (`c += α·(nieuw−c)`) met een instelbare α, en eventueel "snel omhoog, langzaam omlaag" |
| Muis beweegt → frames weggooien | Gewoon minder vaak capturen (30–60 Hz) en alleen versturen als de kleuren veranderen |
| Som R+G+B ≤ 255 per LED | Een stroombudget over de hele strip, of een globale helderheidslimiet |
| Zwarte-balkdetectie alleen in Movie | Altijd aan, met hysterese (pas omschakelen na een paar seconden stabiel) |

## 11. Alle instellingen in het Settings-venster

| Instelling (UI) | Sleutel | Wat het echt doet | Effect op beeld | Effect op pc/game |
|---|---|---|---|---|
| **Auto-start on boot** | (auto-launch) | Zet DX Light in de Windows-autostart (`HKCU\...\Run`) en start dan verborgen in het systeemvak | – | DX Light draait altijd op de achtergrond (~250 MB Electron + capture zodra sync aan staat) |
| **Synchronization speed** | `syncSpeed` 0/10/20/100 | Pauze tussen captures: 10 / 20 / 30 / 110 ms | Sneller = directere reactie, maar ook meer flikkeren in Game mode | **Grootste invloed op de belasting.** "Extreem snel" ≈ tot ~100 GDI-captures/s. "Normaal" (30 ms) halveert tot derdeelt de belasting, en op een LED-strip zie je dat nauwelijks |
| **USB Power Optimization** | `isLightCompression` (standaard aan) | Per LED: is R+G+B > 255, dan wordt alles geschaald tot de som 255 is | **Groot**: wit → (85,85,85), pastel en lichte kleuren worden donker en grauw. Felle primaire kleuren (puur rood/groen/blauw) blijven gelijk | Geen. Beschermt alleen de USB-poort tegen te veel stroom |
| **Synchronization color** | `syncColor` 0 = Vivid, 1 = Soft | Vivid = **1 pixel** per rastervak (16×9). Soft = **gemiddelde** van het hele vak | Vivid: fellere, maar springerige en flikkerende kleuren (HUD, tekst en kleine details "winnen"). Soft: rustiger en realistischer, wat fletser | Verwaarloosbaar (alleen wat JS-rekenwerk) |
| **Synchronization saturation** | `syncSaturation` | Verzadiging (HSL) **×3**, begrensd op 100 % | Groot: alles wordt knalkleurig, en huidtinten en grijs krijgen een kleurzweem | Verwaarloosbaar |
| **FPS optimization in games** | `fpsOptimization` | Extra thread checkt elke 100 ms of de muis bewogen is; zo ja, dan worden frames weggegooid | Strip **bevriest** zolang je de muis beweegt (richten in shooters) | **Vrijwel geen winst**: de zware GDI-capture loopt gewoon door. Alleen de JS-verwerking en de USB-writes vallen weg |
| **Run as administrator** | registry | Zet `~ RUNASADMIN` in `HKCU\...\AppCompatFlags\Layers` voor `DX Light.exe` en herstart; daarna altijd een UAC-prompt | – | Geen merkbaar effect op de sync. GDI kan het bureaublad ook zonder admin uitlezen. Alleen relevant voor randgevallen (bv. games die zelf als admin draaien en overlays blokkeren) |
| Per apparaat: **Game / Movie mode** | `syncMode` | Zie §10.4 | Movie: rustig en traag (10-frame gemiddelde), zwarte balken worden weggewerkt | Identiek |

### Ghidra-project en pseudo-C

* Ghidra 12.2: `%LOCALAPPDATA%\Programs\ghidra_12.2_PUBLIC\ghidraRun.bat` (heeft JDK 25 nodig: Temurin 25 is geïnstalleerd).
* Het geanalyseerde project en de export staan in de scratchpad van de Claude-sessie, **buiten deze repo**:
  `ghidra_proj\quiklight` (openen in Ghidra), plus `decomp\quiklight.c` (alle functies) en `decomp\quiklight.index.txt`.
* Zet gedecompileerde Robobloq-code **niet** in je eigen (open-source) repo. Gebruik het alleen als naslag.

### Bronlocaties in de bundle (voor wie verder wil graven)

Na het uitpakken van `app.asar` en js-beautify op `.webpack/main/index.js` (webpack-module-ID's):

| Module | Inhoud |
|---|---|
| `51800` | VID/PID-constanten |
| `18798` | standaard device-config (lampsAmount, wireMap, enz.) |
| `60895` | "RB"/"SC"-protocol voor de strip (actietabel, checksum) |
| `5786` | HID-transport (64-byte chunks, report-ID 0) |
| `5503` | serieel transport (115200 baud) |
| `82553` | keyboard/mouse-protocol (CRC16, poly 0x5343) |
| `90337` | screen-sync-pipeline (zones, smoothing, verzenden) |
| `54790` | zone-sampling (gemiddelde of middelste pixel), `getColsAndRows` |
| `2930` | `getAspectRatio` (raster), `borderIndexes` |
| `79539` | `lowLightForSync` (saturatie ×3, USB-stroomlimiet), `removeBlackEdges` |
| `32071` | `convertToBlack` (drempel + dominante-kleur-boost) |
| `42127` | kleurkalibratie, wireMap |
| main ≈ regel 34398 | producttabel (device-ID → fabrikant, LEDs per monitorformaat) |
| renderer ≈ regel 38690 | UI-keuze Game mode (0) / Movie mode (1) |
| main ≈ regel 34640 | starten van de workers, `syncInterval`, `samplingRate` |
