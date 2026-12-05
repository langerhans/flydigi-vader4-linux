# Flydigi Vader 4 Pro — Wired USB & Onboard Memory Protocol (V3.1)

> Clean-room protocol specification reconstructed for **wired USB** operation (XInput and DInput/vendor HID modes).
> **Scope:** Wired USB only (`2.4 GHz` dongle and Bluetooth/BLE transports are intentionally excluded).

---

## 1. Device Identification & Wired USB Modes

### 1.1 Hardware Device IDs

| `DeviceId` (byte) | Internal Code | Model | Config Protocol |
|---:|---|---|---|
| `85` (`0x55`) | `F4` | Flydigi Vader 4 Pro | V3 / V3.1 (`830`–`840` B config, `500` B NewLED) |
| `91` (`0x5B`) | `F4ACC` | Flydigi Vader 4 Pro (Assassin's Creed Edition) | V3 / V3.1 |
| `105` (`0x69`) | `F4_JL` | Flydigi Vader 4 Pro Variant (`F4_JL`) | V3 / V3.1 |
| `84` (`0x54`) | — | Flydigi Apex 4 | V3.0 (`790` B config, `500` B NewLED) — see §7 |

Feature flags active on `F4` (`85`, `91`, `105`):
- `ProtocolVersion = 3` (with V3.1 `PackLengthNewV31 = 83`, i.e., `84` ten-byte packages `0..=83` on read)
- `IsSupportNewLedConfig = true` (`LedPackLengthNew = 49`, i.e., `50` ten-byte packages `0..=49`)
- `IsTriggerVib = true`
- `IsSupportV31Config = true`
- `IsSupportFastChangeConfig = true`
- Four onboard profile slots (`0..=3`), switched via hardware or USB command.

### 1.2 Wired XInput Mode

| Property | Value |
|---|---|
| USB VID / PID | `0x045E` / `0x028E` (Xbox 360 Controller emulation) |
| USB Serial String | `Flydigi VADER4` (USB descriptor) / `FLYDIGI_VADER4` (Windows PnP) |
| Linux USB Endpoints (Interface `0`) | `EP 0x05` Interrupt OUT, `EP 0x81` Interrupt IN (`wMaxPacketSize = 64`) |
| Windows Driver Stack | `XnaComposite` / `IG_00` + Flydigi kernel filter `Xbox360Filter64.sys` (`\\.\XboxFilter`) |
| Packet Sizes | **15-byte** OUT commands (`0xA5` prefix), **32-byte** IN responses |

> **Transport Note (`XInput` vs `DInput`):**
> In wired XInput mode, `0x045E:0x028E` is **not** a generic HID (`MI_02`) interface. On Windows it presents as an Xbox 360 (`IG_00`) device whose vendor packets travel over the Xbox 360 Interrupt OUT/IN pipes (`Xbox360Filter64.sys` / `g_out_pipe_handle`), so `hidapi` filtering on `MI_02` will **not** open it in XInput mode. In addition, Windows `Xbox360Filter64.sys` only captures `g_out_pipe_handle` after an `XInputSetState` vibration knock sequence (`(0xAB00, 0xBA00)` -> `100ms` -> `(0xBA00, 0xAB00)` -> `100ms` -> `(0xAB00, 0xBA00)` -> `100ms` -> `(0, 0)`).
> A Linux userspace tool must either:
> 1. Send `0xA5` 15-byte / 32-byte vendor transfers directly over USB Interrupt endpoints (`rusb` / `libusb` on interface `0`) — optionally issuing `SwitchDInput` (`0xA5 0x17 ...`) to switch into DInput HID mode — or
> 2. Operate in wired **DInput / vendor HID mode** directly (or prompt the user to switch modes).

### 1.3 Wired DInput (Vendor HID) Mode

| Vendor ID (`VID`) | Product IDs (`PID`) | Interface Match |
|---|---|---|
| `0x04B4` (Cypress) | `0x2410`, `0x2411`, `0x2412`, `0x2414` | USB interface `MI_02` (exclude virtual/collection `col02` path) |
| `0x04B5` | `0x2413`, `0x2415` | USB interface `MI_02` (exclude `col02`) |

- Uses standard HID / `hidraw` interrupt I/O (`HidSharp` on Windows, `hidapi`/`hidraw` on Linux).
- OUT commands use **Report ID `0x05`** (`4`–`15` bytes depending on opcode).
- IN responses are **32-byte** reports (Report ID `0x04` at `[0]`).

---

## 2. Wire Framing & Checksums

### 2.1 Checksum Algorithm

Both transports use an 8-bit additive checksum in the trailing byte of fixed command frames (except multi-chunk write data packets in DInput, which end with `0xA0 <pkgIndex>`):

```text
checksum = (sum of bytes[0 .. len - 1]) & 0xFF
packet[len - 1] = checksum
```

### 2.2 Wired XInput Framing (`0xA5` Prefix)

- **Host -> Controller (`15` bytes):**
  ```text
  [0]     = 0xA5 (165)    Command prefix
  [1]     = subCmd        Opcode
  [2..13] = args          Command arguments (zero-padded)
  [14]    = checksum      sum(bytes[0..14]) & 0xFF
  ```
- **Chunked Write Frame (`WriteDataKMPC = 36` or `WriteLed = 41`, `15` bytes):**
  ```text
  [0]     = 0xA5 (165)
  [1]     = 36 (config) or 41 (LED)
  [2..11] = 10-byte payload chunk (0-padded on final chunk)
  [12]    = 0xA0 (160)
  [13]    = pkgIndex (0-based package index)
  [14]    = checksum sum(bytes[0..14]) & 0xFF
  ```
- **Controller -> Host (`32` bytes):**
  - Config / response packets have `readBuffer[14] == 0xA5 (165)`, `readBuffer[15] == subCmd`:
    - `GamePadInfo` (`[15] == 16`):
      - `[16]` = `DeviceId` (`85`, `91`, `105`, ...)
      - `[17..21]` = MAC / unique ID (4 bytes)
      - `[21..22]` = Firmware version in packed BCD nibbles (`fw = (b22 >> 4).(b22 & 0xF).(b21 >> 4).(b21 & 0xF)`, e.g. `[0x59, 0x69]` -> `6.9.5.9`)
      - `[23]` = Battery level
      - `[24]` = `CpuType`
      - `[25]` = Connection mode (`1` = wired)
      - `[26]` = Motion sensor status/type
      - `[27]` = `SelCfgId` (active slot `0..3`)
    - Config/LED read chunk (`[15] == 34` or `39`):
      - `[16]` = `pkgIndex`
      - `[17..27]` = `10` payload bytes
    - `FuncSetConfig` / `ReadAllConfigRandomIds` (`[15] == 80`):
      - `[16] == 7`: `FuncSetConfig`, `[17..27]` = `10` status bytes
      - `[16] == 4`: `ReadAllConfigRandomIds`, `[17..25]` = `4 × u16` BE `ConfigRandom` values (one per slot `0..3`)
    - `ReadRandomInfo` (`[15] == 80, [16] == 2`):
      - `[17..19]` = 16-bit big-endian config random ID
      - `[19]` = `cfgId`
    - `SaveFlashConfig` status:
      - `[17] == 1` indicates success
    - `SwitchConfig` status:
      - `[17] == 0` indicates success

### 2.3 Wired DInput Framing (`0x05` Report ID)

- **Host -> Controller (`4`–`15` bytes, `0x05` Report ID):**
  - Short commands (e.g., `0x50` / `0xF2` / `0xFA` / `0xEF`): `[0] = 0x05`, `[1] = op`, args, trailing checksum `sum(bytes[0..len-1]) & 0xFF` where noted in §3.
  - Chunked Write Frame (`14` bytes):
    ```text
    [0]     = 0x05
    [1]     = 0x22 (34, config) or 0x33 (51, LED)
    [2..11] = 10-byte payload chunk (0-padded on final chunk)
    [12]    = 0xA0 (160)
    [13]    = pkgIndex (0-based)
    ```
- **Controller -> Host (`32` bytes):**
  - `[0] == 0x04`
  - Standard callback discriminator at `readBuffer[15]`:
    - `[15] == 235 (0xEB)`: Config read chunk — `[3] = pkgIndex`, `[5..15] = 10` payload bytes
    - `[15] == 229 (0xE5)`: LED read chunk — `[3] = pkgIndex`, `[5..15] = 10` payload bytes
    - `[15] == 236 (0xEC)`: `GamePadInfo` — `[3] = DeviceId`, `[4] = SelCfgId`, `[5..9] = MAC`, `[9..11] = packed BCD firmware (b10>>4).(b10&0xF).(b9>>4).(b9&0xF)`, `[11] = battery`
    - `[3] == 80 (0x50)`: `FuncSetConfig` / `ReadRandomInfo` / `SaveFlashConfig` / `SwitchConfig`:
      - `FuncSetConfig`: `[5..15]` (`10` status bytes)
      - `ReadRandomInfo`: `[5..7]` (u16 BE random ID), `[7]` (`cfgId`)
      - `SaveFlashConfig`: `[5] == 1` success
      - `SwitchConfig`: `[5] == 0` success
    - Config / LED `Start` & `Write` acks: `readBuffer[15]` echoes the command byte (`234`/`34`/`239` or `231`/`51`/`230`), with `readBuffer[3] == pkgIndex`.

---

## 3. Command Opcodes & Transaction Lifecycles

### 3.1 Configuration & Control Opcodes

| Action | Wired XInput (`[0]=0xA5`, `[14]=chk`) | Wired DInput (`[0]=0x05`) |
|---|---|---|
| Query Device Info | `A5 10 ...` (`16`) | `05 EC ...` (`236`, len 12) |
| Query Active Config Slot | `A5 20 ...` (`32`) | `05 EB A0 ...` (`235, 160`, len 12) |
| Read Config Slot `cfgId` | `A5 21 <cfgId> ...` (`33`) | `05 EB <cfgId> ...` (`235`, len 12) |
| Read Config Chunk Callback | IN `[15] = 34 (0x22)` | IN `[15] = 235 (0xEB)` |
| Start Write Full Config (RAM/apply) | `A5 25 <cnt> A0 <cfgId> ...` (`37`) | `05 EA <cnt> A0 <cfgId> ...` (`234`, len 14) |
| Start Write Flash Config (partial/slot) | `A5 23 <startIdx> <cnt> A0 <cfgId> ...` (`35`) | `05 EF <startIdx> <cnt> A0 <cfgId> ...` (`239`, len 14) |
| Write Config Chunk (10 B) | `A5 24 <10B> A0 <idx> <chk>` (`36`) | `05 22 <10B> A0 <idx>` (`34`, len 14) |
| Read NewLED Slot `cfgId` | `A5 26 <cfgId> ...` (`38`) | `05 E5 <cfgId> ...` (`229`, len 12) |
| Read NewLED Chunk Callback | IN `[15] = 39 (0x27)` | IN `[15] = 229 (0xE5)` |
| Start Write NewLED (apply) | `A5 2A <cfgId> <cnt> ...` (`42`) | `05 E7 <cfgId> <cnt> ...` (`231`, len 14) |
| Start Write Flash NewLED | `A5 28 <startIdx> <cnt> A0 <cfgId> ...` (`40`) | `05 E6 <cfgId> <startIdx> <cnt> ...` (`230`, len 15) |
| Write NewLED Chunk (10 B) | `A5 29 <10B> A0 <idx> <chk>` (`41`) | `05 33 <10B> A0 <idx>` (`51`, len 14) |
| Switch Active Slot (`cfgId`) | `A5 50 05 <cfgId> ...` (`80, 5`) or `subCmd=162` | `05 50 05 <cfgId> <chk>` (or `05 FA A2 <cfgId> <chk>`) |
| Read All 4 Slot Random IDs | `A5 50 04 ...` (`80, 4`) -> `[17..25]` | — |
| Read Flash Random ID (`cfgId`) | `A5 50 02 <cfgId> ...` (`80, 2`) | `05 50 02 <cfgId> ... <chk>` (len 14, chk at `[4]`) |
| Commit / Save Flash Config | `A5 50 03 <randHi> <randLo> ...` (`80, 3`) | `05 50 03 <randHi> <randLo> <chk> ...` (len 15, chk at `[5]`) |
| Toggle Keymap (`1`=stop, `2`=open) | `A5 18 <mode> ...` (`24`) | — |
| Stop Running Macro | `A5 19 ...` (`25`) | `05 E9 ...` (`233`, len 12) |
| Switch XInput -> DInput | `A5 17 ...` (`23`) | — |
| Switch DInput -> XInput | — | `05 ED ...` (`237`, len 12) |
| Rumble Test (`left`, `right`) | `A5 12 <l> <r> ...` (`18`) | `05 0F <l> <r> ...` (`15`, len 12) |
| Joystick Calibration / Reset | `A5 14 <state> ...` (`20`) | `05 E2 <state> ...` (`226`) |

### 3.2 Global Controller Settings (`FuncSetConfig`, Command `80` / `0x50`)

Read all global settings:
- **XInput:** `A5 50 07 ...` (`80, 7`) *(note: `80, 4` reads all 4 slot `ConfigRandom` IDs, not `FuncSetConfig`)*
- **DInput:** `05 50 06 <chk>` (`80, 6`, 4-byte command)

Response contains **10 bytes** starting at offset `17` (XInput) or `5` (DInput):

| Offset (+`17` / +`5`) | Field | Set Command (XInput / DInput) | Decoded Values & Meaning |
|---:|---|---|---|
| `+0` | `GamepadMapConfigStatus` | `80, 6, val` / `05 50 05 val chk` | `1` = enabled |
| `+1` | `TriggerEliminateJitter` | `80, 8, val` / `05 50 07 val chk` | `0` = enabled (inverted boolean) |
| `+2` | `JoyAutoCorrect` | `80, 9, val` / `05 50 08 val chk` | `0` = enabled (inverted boolean) |
| `+3` | `SleepTime` | `A5 30 05 <val>` / `05 F2 02 <val> <chk>` | Standby/sleep interval |
| `+4` | `ShiftConfigSwitch` | — | `1` = enabled |
| `+5` | `ReturnRate` | `80, 10, val` / `05 50 09 val chk` | `1` = `1000 Hz`, `2` = `500 Hz`, `4` = `250 Hz`, `8` = `125 Hz` |
| `+6` | `JSResolution` | `80, 11, val` / `05 50 0A val chk` | `1` = 8-bit, `2` = 10-bit, `3` = 12-bit, `4` = 9-bit, `5` = 11-bit |
| `+7` | `JSLineCenterSensitive` | `80, 13, val` / `05 50 0C val chk` | `14` = Fast, `17` = Middle, `20` = Low |
| `+8` | `JSRebounceAlgorithm` | `80, 14, val` / `05 50 0D val chk` | `0` = enabled (inverted boolean) |
| `+9` | `JSRoundType` | `80, 16, val` / `05 50 10 val chk` | `0` = Radial/Circle (factory default), `2` = Square/Rectangle |

### 3.3 Read / Write / Flash-Save Lifecycle

1. **Read Active Slot & Full Config + LED:**
   1. Query `GamePadInfo` (`16` / `236`) and/or `GetCurConfigId` (`32` / `235, 160`).
   2. Send `ReadConfigId(cfgId)`. Collect chunks `pkgIndex = 0..=PackageLength` (`0..=83` for V3.1 = `840` bytes).
   3. Send `ReadLedConfigById(cfgId)`. Collect chunks `pkgIndex = 0..=49` (`500` bytes).
2. **Write & Commit to Onboard Flash:**
   1. Send `StartKMPC` (or `StartFlashDataKMPC(startIdx, count, cfgId)`) and wait for ack (`37` / `35` XInput, `234` / `239` DInput).
   2. Send config 10-byte chunks `0..count-1` (`WriteDataKMPC`), pacing each chunk on its 1-based callback ack (`readBuffer[16] == pkgIndex + 1` in XInput, `readBuffer[3] == pkgIndex + 1` in DInput; retry on timeout).
   3. Wait `500 ms` between config and LED writes so the MCU finishes committing the config block, then send `StartWriteLed` / `StartFlashLed` -> await ack -> send `50` LED chunks (`0..49`, likewise awaiting 1-based `pkgIndex + 1` ACKs).
   4. For full-slot `StartKMPC` (`37`) + `StartWriteLed` (`42`) writes, send `OpenKeyMap` (`A5 18 02`) and `CloseMacro` (`A5 19`) to finalize; for partial `StartFLashDataKMPC` (`35`) writes, call `ReadRandomInfo(cfgId)` -> read `u16` random ID -> send `SaveFlashConfig(randHi, randLo)` (`80, 3`), awaiting `[5]/[17] == 1`.

### 3.4 DO NOT IMPLEMENT — Firmware / Bootloader / Factory Opcodes

> **SAFETY INVARIANT:** The following opcodes enter MCU bootloader/OTA modes, overwrite hardware PIDs/IPs, or trigger firmware flashing. **Never implement or emit these in `vader4ctl`:**

| Opcode Pattern | Function in Vendor Software | Risk |
|---|---|---|
| XInput `A5 30 0B ...` (`48, 11`) | `WCH582UpgradeCmd` / `KZGPUpgradeCmd` | Enters MCU bootloader |
| XInput `A5 30 0C ...` (`48, 12`) | `WCH547UpgradeCmd` | Enters WCH547 firmware upgrade |
| XInput `A5 30 0F ...` (`48, 15`) | `XinputToOTACmd` (`SwitchXInput2OTA`) | Switches controller into OTA flasher mode |
| XInput `A5 40 01 ...` (`64, 1`) | `Dongle571UpgradeCmd` | Enters receiver/dongle firmware upgrade |
| XInput `A5 50 0F <id>` (`80, 15`) | `getSwitchIPCommand` | Alters hardware variant / IP identity |
| DInput `05 F5 ...` (`245, *`) | `GetSoftUpgradeCmd` / `SwitchAndroid2OTA` / `SetDeviceIdIP` | Bootloader entry, OTA switch, or device ID overwrite |
| DInput `05 F6 ...` (`246`) | Firmware upgrade / bootloader family | Firmware flash mode |
| DInput `05 F4 ...` (`244`) | `DInputRestartCmd` | Forces controller reboot |

---

## 4. V3.1 Onboard Profile Binary Layout (`830` / `840` Bytes)

All multi-byte fields use little-endian byte order **except** `ConfigRandom` (`225..227`), which is big-endian. Empty padding bytes are filled with `0xFF` (`255`) unless noted.

| Byte Range | Len | Section | Layout & Notes |
|---|---:|---|---|
| `0..2` | 2 | `Version` | Version bytes (`data[1] + "." + data[0]` on decode; **Quirk 1**: verify `[1, 3]` vs `[3, 1]`) |
| `2` | 1 | `PackageLength` | Raw count header; decoder sets `PackageLength = data[2] - 1` (**Quirk 4**: `73` vs `83`) |
| `3..13` | 10 | Legacy `LedBean` | `[Header=32, Mode, Period, Light, R0, G0, B0, R1, G1, B1]` |
| `13..109` | 96 | `KeyMapping` | `32` entries (`KeyId 0..31`) × `3` bytes: `[targetKeyId, turboType, turboRate]` |
| `109..123` | 14 | `JoyMapping` Base Curves | L (`109..116`), R (`116..123`): `[Type, Zero, P0_X, P0_Y, P1_X, P1_Y, End]` |
| `123..137` | 14 | `TriggerMapping` Curves | L (`123..130`), R (`130..137`): `[Type, Zero, P0_X, P0_Y, P1_X, P1_Y, End]` (`0..=255` scale; factory default `[0, 0, 0, 0, 255, 255, 255]`) |
| `137..145` | 8 | `MotionMapping` | `[MapType, OpenKeyId, OpenMapMethod, Zero/DeadZero, SensityX, SensityY, Mode, OpenKeyExtId]` |
| `145..154` | 9 | `Motor` (Rumble) | `[MainSwitch(0=on,1=off), L.Type, L.Min, L.Max, L.Scale, R.Type, R.Min, R.Max, R.Scale]` (factory `[0, 0, 94, 255, 50, 0, 125, 255, 50]`; `Min/Max` are PWM bounds, `Scale` is `0..=100%`) |
| `154..183` | 29 | `TriggerMotor` | `[MainSwitch(0=on,1=off)]` + 4 × 7B: `L.LineGear`, `L.MicrGear`, `R.LineGear`, `R.MicrGear` (`[Type, Min, Max, Filter, Vibrlimit, Scale, TimeLimit]`; factory `LineGear [1,30,80,5,1,50,0]`, `MicrGear [255,40,120,5,0,50,0]`) |
| `183..185` | 2 | `LunpanMapping` | `[Type, Rev]` |
| `185..225` | 40 | `AutoTrigger` (force trigger) | L (`185..205`), R (`205..225`): `[AdapterType, VibFlag, Bind.Filter, Bind.Scale, Bind.Param[5], MixedBorder, Param[10]]` — see §4.2 |
| `225..227` | 2 | `ConfigRandom` | `u16` big-endian `(data[225] << 8) | data[226]` |
| `227..230` | 3 | Reserved | `ConfigRevNum = 3` (`0xFF`) |
| `230..768` | 538 | `MacroGPBean` | `[count (0..5), offset0..offset4, macro_0..macro_{n-1}]`, padded with `0xFF` |
| `768..770` | 2 | Reserved | `MacroRevNum = 2` (`0xFF`) |
| `770..786` | 16 | `ConfigName` | UTF-16LE profile name (up to 8 UTF-16 code units, `0x00`-padded) |
| `786..790` | 4 | Reserved | `ConfigNameRevNum = 4` (`0xFF`) |
| `790..820` | 30 | `JoyMapping` Extra | L (`790..802`), R (`802..814`): `[Type, Points[9], RoundType, Edge]` (factory `Points[9] = [50,62,75,87,100,112,125,137,150]` linear sensitivity ramp; `RoundType = 0` Radial / `2` Square) + `6` B `0xFF` |
| `820..830` | 10 | `MacroRepeat` | `[cycleInterval[0..n-1]]` padded with `0xFF` to 10 bytes (`[3,3,3,3,3,255,255,255,255,255]`) |
| `830..840` | 10 | `MotionCurve` + tail | `830..836`: `[Zero, P0_X, P0_Y, P1_X, P1_Y, End]` (`0..=127` scale, factory `[0, 63, 63, 127, 127, 127]`); `836..840` `0xFF` |

### 4.1 `GamePadKey` Indices (`KeyMapping`, Bytes `13..109`)

Each of the `32` physical key slots (`i = 0..31`) occupies `3` bytes (`[targetKeyId, turboType, turboRate]`):
- Space Station writes: self `[FF, FF, FF]`, remap `[target, 0, 0]`, turbo `[target, EnableType, Freq]`, macro `[32, FF, FF]`, keyboard/host `[254, FF, FF]` (`MappingConfigParserV30.ParseKeyConfigToArray`). Factory slots hold `[FF, 0, 0]`.
- `targetKeyId == 255 (0xFF)` (or `>= 32`, other than `32` / `254`): default self-mapping (`i -> i`).
- `targetKeyId == 32 (0x20)`: trigger onboard hardware macro bound to physical key `i`.
- `targetKeyId == 254 (0xFE)`: suppress native gamepad event (used when host software emulates keyboard/mouse output).
- Turbo only when `turboType` is `1` (Press / hold) or `2` (Click / toggle) and `turboRate` is `1..=254`; `[FF, FF, FF]` is a plain self-mapping, not turbo.

Physical keys present on Vader 4 Pro (`KeyOwnSetsDic[85]`):

| Key ID | Name | Vader 4 Pro? | Key ID | Name | Vader 4 Pro? |
|---:|---|:---:|---:|---|:---:|
| `0` | `UP` (D-Pad Up) | Yes | `16` | `C` | Yes |
| `1` | `RIGHT` (D-Pad Right) | Yes | `17` | `Z` | Yes |
| `2` | `DOWN` (D-Pad Down) | Yes | `18` | `M1` | Yes |
| `3` | `LEFT` (D-Pad Left) | Yes | `19` | `M2` | Yes |
| `4` | `A` | Yes | `20` | `M3` | Yes |
| `5` | `B` | Yes | `21` | `M4` | Yes |
| `6` | `SELECT` | Yes | `22` | `M5` | No |
| `7` | `X` | Yes | `23` | `M6` | No |
| `8` | `Y` | Yes | `24` | `MENU` | Yes |
| `9` | `START` | Yes | `25` | `NULL1` | No |
| `10` | `LB` | Yes | `26` | `NULL2` | No |
| `11` | `RB` | Yes | `27` | `HOME` | Yes |
| `12` | `LT` | Yes | `28` | `BACK` | No |
| `13` | `RT` | Yes | `29..31` | `NULL3..NULL5` | No |
| `14` | `THUMBL` (L3) | Yes | `160..168` | Stick dirs (`JO, JU, JUR, JR, JRD, JD, JDL, JL, JLU`) | Macro steps only |
| `15` | `THUMBR` (R3) | Yes | | | |

### 4.2 Stick & Trigger Curves & Scaling

- Hardware stick and `MotionCurve` coordinate range is `0..=127` (`JoystickDataConvert.GamepadMaxValue = 127`), displayed as `0..=100%` (`round(hw * 100 / 127)` / `round(pct * 127 / 100)`).
- Trigger curves (`123..137`) use full **`0..=255`** range (`0`..`255`, factory `[0, 0, 0, 0, 255, 255, 255]`).
- Each curve header (`7` bytes in main config) is `[Type, Zero, Point0_X, Point0_Y, Point1_X, Point1_Y, End]`.
- Extended `JoyMapping` extra block (`12` bytes per stick at `790..802` L, `802..814` R) stores `[Type, Points[9], RoundType, Edge]`, where factory `Points[9]` defaults to the sensitivity multiplier ramp `[50, 62, 75, 87, 100, 112, 125, 137, 150]`.
- Force-trigger block (`185` L / `205` R), from `ControllerRepository.SaveTriggerAdapterConfig` and verified against Apex 4 factory slots. `AdapterTriggerType`: `0` Normal, `1` Race, `2` Sniper, `3` Recoil, `4` Lock, `5` Vibration. `[+1]` is `2` only for Vibration. Params at `[+10..+15]`:
  - Normal `[0,0,0,0,0]`; Race `[Start, Resistance, 0, 0, 0]`; Sniper `[Start, PressLevel, VibLevel, VibFreq, MatchStart]`; Recoil `[Start, End, Resistance, 0, MatchStart]`; Lock `[Start, 255, 1, 0, 0]`; Vibration `[Stroke, Freq, 1, 90, 0]` with Bind.Param `[Stroke, 1, 1, Freq, 0]`.
  - Bind (`[+2..+9]`, factory `[10, 10, 100, 1, 255, 70, 0]`), MixedBorder and `Param[5..10]` are never written by Space Station. (An older note in this file listed `NONE/TRAVEL/VIBRATION/BREAK`; that is wrong.)
- Trigger curve Type byte (`123`, `130`) and stick `SensitivityType` (`109`, `116`: Default/Quick/Slow/Custom) are kept as read.
- Grip rumble (`145..154`): `[Main, L.Enable, L.Min, L.Max, L.Scale, R.Enable, R.Min, R.Max, R.Scale]`, switches `0` = on, `255` = off. Apex 4 factory `[0,0,60,160,60,0,80,160,60]`.
- Motion (`137..145`): `[MapType, EnableKey0, EnableType (Click 0 / Press 1), DeadZone, Sens, Sens, UseMode (FPS 0 / Racing 1), EnableKey1]`.
- `LunpanMapping` (`183..185`) is copied through unchanged by Space Station.
- Profile name: UTF-16LE in `770..790` (up to 10 units).

### 4.3 Gyro / Motion & Macro Record Encoding

- **`MotionMapping` (`137..145`):**
  - `MapType`: `0 = Off`, `1 = LeftStick`, `2 = RightStick`, `3 = Mouse` *(host-side emulation only, see §6)*.
  - `OpenKeyId`: `GamePadKey` activating gyro (`OpenMapMethod`: `0 = Press/Toggle`, `1 = Hold`); `OpenKeyExtId` in byte `144`.
  - `Zero` (`140`): defaults to `15` if `0` on decode; clamped `<= 100`. Encodes `DeadZero` when `MapType == 3`.
  - `SensityX` (`141`), `SensityY` (`142`): default `25` if `0` on decode; clamped `1..=127`.
- **Onboard Macros (`230..768`):**
  - Header (`6` bytes): `[count (1..=5), offset[0..5]]`. For macro `i`, data starts at relative offset `6 + offset[i] * 4` (`offset[0]` is `0`).
  - Per-macro header (`4` bytes): `[Btn (trigger key ID), Count_l, Count_h, TriggerType]`.
  - Step entry (`4` bytes each): `[time_lo, time_hi, Btn (GamePadKey or 160..168 stick dir), Event]`. **Time is a running total** in 10 ms ticks (`t += Duration / 10`, `ParseMacroConfigToArray`), not a per-step delay. `Event`: Release 0, Press 1, LeftJoystick 2, RightJoystick 3, Hold 5.
  - Macro header `Type` is `MacroEnableType`: None 0, Once 1, Press 2 (repeat while held), Click 3 (toggle). Count is a little-endian `u16`. At most 128 actions across all macros.

---

## 5. `NewLedConfig` Binary Layout (`500` Bytes)

Transferred separately from the 830/840-byte config blob across **`50` chunks × `10` bytes** (`pkgIndex = 0..=49`):

| Byte Range | Len | Field | Notes (Factory Defaults on `F4_JL`) |
|---|---:|---|---|
| `0..2` | 2 | `Version` | 2-byte LED config version header (`[0, 2]`) |
| `2` | 1 | `Type` | LED config type (`0`) |
| `3` | 1 | `Loop_start` | Animation start group index (`0`) |
| `4` | 1 | `Loop_end` | Animation end group index (`5`) |
| `5` | 1 | `Loop_time` | Animation period / speed (`16`) |
| `6` | 1 | `Light_scale` | Brightness scale (`50`) |
| `7` | 1 | `Rgb_num` | Active LED count (`5`) |
| `8` | 1 | `LedMode` | `1 = Flowing`, `2 = Breathing`, `3 = Gradient`, `4 = Feedback`, `5 = Steady`, `6 = Close` |
| `9..20` | 11 | `Reserve` | Reserved bytes (`0xFF`) |
| `20..500` | 480 | `LedGroups[16]` | `16` groups × `10` `LedUnit`s × `3` bytes (`R, G, B`) = `480` bytes |

---

## 6. Host-Emulation Boundary & Hardware Verification Notes

### 6.1 What Runs Onboard vs. Host-Only

| Feature | Native Onboard Flash? | Notes |
|---|---|---|
| Gamepad button remapping (`0..31`) & Turbo (`0..2`) | Yes | Stored directly in `KeyMapping` (`13..109`) |
| Onboard hardware macros (gamepad buttons + stick directions `160..168`) | Yes | Stored in `230..768` (`targetKeyId = 32`) |
| Stick curves, deadzones, anti-deadzone, outer edge, circularity | Yes | Stored in `109..123` + `790..820` + `FuncSetConfig` |
| Trigger curves, trigger motor & auto-trigger haptics | Yes | Stored in `123..137`, `154..183`, `185..225` |
| Gyro -> Left Stick / Right Stick (`MapType 1` / `2`) | Yes | Runs standalone on controller MCU across Linux/console/Windows |
| RGB (`NewLedConfig`), rumble strength, polling rate, sleep timer, 4 slots | Yes | Stored in flash + `FuncSetConfig` |
| Keyboard / Mouse button remaps & Gyro-to-Mouse (`MapType 3`) | **No (host-side)** | Firmware sends raw native bits (`254` suppresses gamepad press) + 12-bit gyro deltas for host OS injection; not standalone on Linux without a userspace daemon |

### 6.2 Live Hardware Verification Notes (`DeviceId=105`, `FW 6.9.5.9`)

Live wired XInput (`0x045E:0x028E`) reads across all 4 slots (`840`B config + `500`B LED each) and live Linux `libusb` read/write/flash-commit round-trips (including onboard macro write/read-back on `FW 6.9.5.9`) verified the following protocol details directly on hardware:

1. **Version Byte Order (`0..2`) — VERIFIED:** Hardware stores `[1, 3]` across all 4 slots (`data[1] + "." + data[0]` -> `"3.1"`). Note that `GetConfigVersionList("3.1")` would swap `[3, 1]` on raw serialize, so `vader4-core` always writes `[1, 3]`.
2. **Macro Step Time Unit (`4B` entries in `230..768`) — VERIFIED ON LIVE ROUND-TRIP:** Onboard macros written at `10 ms` tick resolution (`50 ms` wait step encoded cleanly and read back identically via `vader4ctl dump` and `validate`).
3. **`MotionCurve` Tail (`830..836`) — VERIFIED PRESENT:** Live hardware returns valid `0..=127` curve data at `[830..836]` (`[0, 63, 63, 127, 127, 127]`, `0xFF`-padded `836..840`), all within `84` ten-byte packages (`840` bytes). Both `vader4-core` transports transmit `84` chunks (`840`B) when encoding/writing full profiles.
4. **`PackageLength` (`[2]`) & `RoundType` (`800`, `812`) — VERIFIED:** Live slots store `byte[2] = 83` or `84` while returning all `84` packages (`0..=83`). Factory `RoundType` is `0` (Radial) with `Edge = 0`; `2` represents Square/Rectangle. Also verified from live probing: XInput `GetAllFuncSetConfig` is subcommand **`80, 7`** (whereas `80, 4` returns all 4 slot `ConfigRandom` values).

---

## 7. Flydigi Apex 4 (V3.0 Layout) — Live Hardware Notes (`DeviceId=84`, `FW 6.8.3.7`)

Verified read-only over wired XInput on Linux:

| Property | Value |
|---|---|
| USB VID / PID | `0x045E` / `0x028E` (same as Vader 4 Pro) |
| USB Manufacturer / Product / Serial | `Flydigi` / `Flydigi APEX 4` / `Flydigi APEX 4` |
| Endpoints | Interface `0`, `EP 0x05` Interrupt OUT, `EP 0x81` Interrupt IN (`64` B) |
| `GamePadInfo` (`A5 10`) | Same framing; `[16] = 84`, `[24] CpuType = 2`, `[26]` motion = `2` |
| Config read (`A5 21 <cfgId>`) | **`79`** packages (`0..=78`) = **`790` bytes** |
| NewLED read (`A5 26 <cfgId>`) | `50` packages = `500` bytes, same layout as §5 |
| `FuncSetConfig` read (`A5 50 07`) | **No response.** Apex 4 settings use the commands below |
| Read sleep + quick-switch (`A5 30 04`) | Reply `[15]=0x30 [16]=04`: `[17]` sleep minutes, `[18]==1` quick-switch on |
| Read screen settings (`A5 30 02`) | Reply `[15]=0x30 [16]=02`: `[17]==0` status bar always on |
| Set sleep (`A5 30 05 <min>`) | Space Station offers `0` (never), `1`, `5`, `15`, `60`, `180`; no ack, verify by re-reading |
| Set quick-switch (`A5 A2 <0/1>`) | No ack. Does not change the active slot (verified) |
| Set status bar (`A5 30 03 <0/1>`) | **Inverted**: `0` = always on, `1` = auto-hide. No ack |
| Live force trigger (`A5 30 06 <apply> <side> <mode> <params…>`) | `ForceTriggerControllerCommandXInput`; side `1` L / `2` R; `apply = 0` (preview). Params: Off `[]`, Race `[stroke, resistance≥1, match]`, Sniper `[stroke, pressure≥1, strength≥1, freq≥1, match]`, Recoil `[stroke, recoilStroke, strength≥1, 0, match]`, Lock `[stroke, strength, match]`, Vibration like Sniper. Verified: the effect is written into the **working copy** of the active slot's force-trigger block (same layout as §4.2) and is discarded when a slot is (re-)selected with `A5 50 05`; flash is not changed |
| `ReadAllConfigRandomIds` (`A5 50 04`) | Responds, all `0xFF` |

Config layout: bytes `0..790` match the V3.1 table in §4 field-for-field (key mapping, stick/trigger
curves, motion, motors, auto-trigger, macros, UTF-16LE name). The V3.1 tail (`790..840`: extra stick
curves, `MacroRepeat`, `MotionCurve`) is absent. Header bytes on factory slots are `[0, 3, 77]`
(version `"3.0"`); `vader4-core` preserves them from the slot it overwrites and writes exactly `79`
packages. Profile writes reuse the Vader 4 Pro `A5 25` / `A5 24` / `A5 2A` / `A5 29` sequence and
are verified on hardware (byte-identical rewrite and a profile-name change, read back and restored).

Apex 4 differences from Vader 4 Pro, verified live:
- **Reading (`A5 21`) or writing (`A5 25`) a slot makes it the active profile** (`GamePadInfo[27]`
  follows it). `vader4-core` queries the active slot before each Apex 4 transfer and switches back
  afterwards.
- **`SwitchConfig` (`A5 50 05 <cfgId>`) reports success as `[17] == 1`**, not `0`.

LED handling (from Flydigi Space Station 4.2.0.9, `Flydigi.ControllerSdk.dll` /
`Flydigi.SharedResources.dll`, static analysis only):
- `MappingConfigParserV30.ParseConfigToArray` copies the legacy LED block (`3..13`, `OldLedConfig`)
  back **verbatim** from what it read; Space Station never re-encodes it. Rewriting it (for example
  as mode `6` with a colour) leaves an Apex 4 showing a static colour. `vader4-core` therefore leaves
  bytes `3..13` untouched whenever the slot has a `NewLedConfig` payload.
- `NewLedConfig` (`RgbConfigParserV30`): `[0..2]` version, `[2]` ClickFeedback (`1` = on),
  `[3]` LoopStart, `[4]` LoopEnd, `[5]` LoopTime, `[6]` Brightness, `[7]` RgbNum, `[8]` LedMode,
  `[9]` GripSync (`1` = on), groups of `RgbNum × RGB` from `[20]`.
- `LedType` enum: `1` Flow, `2` Breath, `3` Gradient, `4` Feedback, `5` On, `6` Close, `7` Default.
- **Lights off** (`SpaceStationService` `ControllerDataMapper.ConvertLedConfigToBean`, Close
  defaults from `GetDefaultLedConfigsByDevice`): LedMode `6`, LoopEnd `0`, LoopTime `1`,
  ClickFeedback `0`, and **every active LED unit black** (first `RgbNum` units of each group).
  Mode `6` with the colours left in place keeps the Apex 4 lit in that colour. Verified on an
  Apex 4: lights fully off. Units beyond `RgbNum` are never written by Space Station.
- On (static) also uses LoopEnd `0`.

### 7.1 Apex 4 Screen Image Upload (verified on hardware)

From `UploadPicCommandK2Factory` and the `UploadPic2K2*CommandXInput` classes; implemented in
`vader4-core/src/protocol/screen.rs`.

- **Frame:** 25 604 bytes = LVGL v8 header `04 80 02 0A` (true colour, 160×80) + 160×80 RGB565,
  **high byte first**, row-major. Up to 35 frames. Factory animation:
  `Configs/Controller/k2/default/default_screen_image_84.bin` (35 frames, the "APEX" logo).
- **Per frame `i` of `n`:** Start `A5 D0 09 01 <n>1> <n> <i> <interval_ms/100> 64 04 <sum[1..10)>`,
  then 985 × Data `A5 D1 <offHi> <offLo> <26 bytes, last zero-padded> <sum[1..30)>` (31-byte OUT
  packets), then End `A5 D2 07 01 <i> 64 04 00 <sum[1..8)>` (commits the frame; vendor timeout 30 s).
- **Once:** Finish `A5 D3 07 01 <n> 64 04 00 <sum[1..8)>`. FW 6.8.3.7 does **not** acknowledge
  Finish; it leaves upload mode and resumes normal input reports.
- **Acks:** `report[14..] = 5A A5 <cmd> <len> <status> [offHi offLo] <sum>`; `status == 0` is
  success; data acks echo the offset. The controller repeats its latest reply continuously, so
  match by command and offset.
- The uploaded image is shown in wireless (dongle) mode; over wired XInput on Linux the screen
  stays on its "XInput connecting" page.

### 7.2 Apex 4 Through the 2.4 GHz Dongle (verified on hardware)

- The receiver enumerates as `045E:028E`, manufacturer `Flydigi`, product/serial **`Flydigi VADER3`**,
  4 vendor interfaces; interface 0 has the same `0x81` IN / `0x05` OUT endpoints as wired XInput.
- It relays the classic `A5` protocol to the paired controller. `GamePadInfo` reports the
  controller (DeviceId 84, same unique ID and firmware) with connection byte `[25] = 0`
  (wired = `1`). The model must come from `GamePadInfo`, never from the receiver's serial.
- `A5 11` returns the receiver's own version (`a5 11 04 15 …`).
- Works: `GamePadInfo`, slot/LED reads (≈0.25 s per slot, occasional lost packets → retry, and
  ignore a repeated last chunk of the previous transfer), `A5 30 04` sleep/quick-switch read and
  writes, slot switching, live force-trigger effects.
- Not relayed: `A5 30 02` (screen settings) gets no reply.
- **Profile writes:** chunk acks arrive in ~6 ms (the final chunk included), but after a slot is
  written the controller stops answering for several seconds while it saves. Commands sent in that
  window are lost, which earlier looked like failed final chunks. `vader4-core` waits until
  `GamePadInfo` is answered again before and after each wireless write, then reads the slot back
  to verify. Separately, the receiver occasionally re-enumerates on USB a few seconds after a save
  (seen 3× in ~15 writes); if that cuts a following write short, the slot stays incomplete until it
  is written again. Wireless profile writes are therefore opt-in (`--wireless`). Screen uploads
  stay cable-only (Space Station does the same). Set `VADER4_TRACE=1` to log write timing.
