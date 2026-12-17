# ITE IT87xx Super I/O + Gigabyte EC fan control: research notes

Target: **Gigabyte B850 AORUS ELITE WIFI7, BIOS F7b, Ryzen 9 9950X3D** (confirmed on this machine through
`Win32_BaseBoard` and `Win32_BIOS`: Product = `B850 AORUS ELITE WIFI7`, Manufacturer = `Gigabyte Technology Co., Ltd.`,
BIOS `F7b` from 2025-09-05). The FCH LPC/ISA bridge is present at **PCI 00:14.3, `1022:790E`, subsystem `1458:5001`**
(read-only PnP query).

Researched 2026-12-15. Primary source:

* **LibreHardwareMonitor (LHM)** master @ `920c78236589abfe7431eb077495ffc7603424bd` (2026-12-10). **MPL-2.0.**
  Base URL for the links below: `https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/920c78236589abfe7431eb077495ffc7603424bd/`

Secondary sources, used for cross-checking only:

* **PawnIO.Modules** main @ `b232c3aa73273dd5c5674a31719f309569a6ff15` (2026-12-01), **LGPL-2.1-or-later**.
  The repo vendors release `0.2.12` in `vendor/pawnio-modules/`.
* **frankcrawford/it87** out-of-tree Linux driver (`it87.c`, master, fetched 2026-12-15), **GPL-2.0**.
  - Use it only as a source of *facts* (register addresses and behaviour).
  - Do **not** copy its code into our project.

Legend: **[LHM]** = verified in LHM source. **[PawnIO]** = verified in PawnIO module source. **[Linux]** = verified in the
it87 Linux driver only. **[UNCONFIRMED]** = inference or not verified on this board. Never treat this kind as fact.

---

## 0. TL;DR for this board

1. **The board is not in LHM's model table.** `Identification.GetModel("B850 AORUS ELITE WIFI7")` returns `Model.Unknown`.
   - Manufacturer still resolves to `Manufacturer.Gigabyte`, because the name starts with "Gigabyte".
   - LHM therefore uses its **generic Gigabyte default labels** ("Fan #1..#n", "Temperature #1..#n").
   - The Gigabyte-EC detection still runs, because it only checks the manufacturer, the port and the chip.
   - (`Identification.cs`, `Model.cs`; the only Gigabyte AM5 800-series entries are `X870_AORUS_ELITE_WIFI7(_ICE)`,
     `X870E_AORUS_PRO(_ICE)` and `X870E_AORUS_XTREME_AI_TOP`.)
2. **Expected chips [UNCONFIRMED for this exact board]:**
   - Primary: **ITE IT8696E** at 0x2E, chip ID `0x8696`.
   - Possibly a secondary: **ITE IT87952E** at 0x4E, chip ID `0x8695`.
   - Evidence: the sibling X870 AORUS ELITE WIFI7 has exactly this pair, in both LHM and Linux it87
     (`/* IT87952E + IT8696E */`). Gigabyte's B850M AORUS ELITE WIFI6E ICE reports IT8696E (OpenRGB issue #4823).
   - The B850 AORUS ELITE WIFI7 has **6 fan headers**: CPU_FAN, CPU_OPT, SYS_FAN1, SYS_FAN2, SYS_FAN3, FAN4_PUMP.
     The IT8696E alone has 6 tach/PWM channels, so a second chip may or may not be populated.
   - **Must probe 0x4E on the real hardware** (§8).
3. **How LHM drives a fan manually** (IT8696E and IT87952E are both "ext-reg" chips):
   - Clear bit 7 of `PWM_CTRL[i]` (0x15/0x16/0x17/0x7F/0xA7/0xAF).
   - Write an 8-bit duty (0–255) to `PWM_DUTY[i]` (0x63/0x6B/0x73/0x7B/0xA3/0xAB).
   - For channels 0–2, also make sure bit `i` of `FAN_MAIN_CTRL` (0x13) is set.
4. **How LHM restores** a channel: it writes back the **exact bytes it saved on the first manual write**, namely
   `PWM_CTRL[i]`, `PWM_DUTY[i]` and bit `i` of 0x13.
   - `PWM_DUTY[i]` doubles as the **auto-mode "start PWM"** of the SmartGuardian curve [Linux].
     Restoring it is mandatory, not cosmetic.
   - The saved state lives **only in memory**, so a crash leaves fans at the last manual duty.
5. **Gigabyte EC (second chip only, per LHM):**
   - Byte **0x947** of the second ITE's H2RAM is the "SmartFan enable": 1 = Gigabyte firmware drives the fans, 0 = off.
   - LHM sets it to 0 before driving any fan **of the 0x4E chip**, and restores it when all of that chip's fans are
     restored.
   - With PawnIO, the access goes through the **IsaBridgeEC** module, which temporarily reprograms AMD
     **D14F3x48/x60/x6C** to decode the EC's RAM as MMIO.
   - The primary IT8696E never touches it in LHM.
6. **Mutex:** `Global\Access_ISABUS.HTP.Method` around every Super I/O access sequence.
   - LHM uses a **10 ms** timeout for update and `SetControl`, and **100 ms** for detection.
   - On timeout LHM **silently skips** the write.

---

## 1. Chip identification and detection

### 1.1 Chip enum / IDs [LHM]
Source: `LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/Chip.cs`, and the chip-ID switch in `LpcIO.DetectIT87`
(`LpcIO.cs` L625–653).

| Chip | Chip ID (config regs 0x20/0x21) | Typical port | Notes |
|---|---|---|---|
| IT8689E | `0x8689` | 0x2E | B650 / X670 AORUS boards |
| **IT8696E** | **`0x8696`** | **0x2E** | X870 / X870E / (likely) B850 AORUS boards |
| IT8698E | `0x8698` | 0x2E | **Not in LHM** (only in PawnIO IsaBridgeEC and Linux) |
| IT8790E | `0x8790` | 0x4E | older Gigabyte second chip |
| IT8792E | **`0x8733`** | 0x4E | ID is *not* 0x8792. Also covers IT8791E/IT8795E (`Chip.cs` L53) |
| **IT87952E** | **`0x8695`** | **0x4E** | ID is *not* 0x8795/0x87952. Linux calls 0x8695 the "early ID for IT87952E" |

Chip *version* is read from config register **0x22** and LHM keeps `revision & 0x0F`. `LpcIO.cs` L673 and L726.

### 1.2 Config ports and order [LHM]
`LpcIO.cs` L940–942:

```csharp
REGISTER_PORTS = { 0x2E, 0x4E };
VALUE_PORTS    = { 0x2F, 0x4F };
```

For each port in that order LHM tries Winbond/Nuvoton/Fintek first, then ITE, then SMSC (`Detect`, L82–99). The
Winbond probe writes `0x87 0x87` to the index port, which is harmless on ITE. **For our service, skip the
non-ITE probes entirely.**

Linux it87 has a related warning:
> "the second Super-IO chip (IT8792E) needs to be in configuration mode before accessing the first due to a bug in
> IT8792E which otherwise results in LPC bus access errors" ... "ChipIDs 0x8733, 0x8695 (early ID for IT87952E) and
> 0x8790 are initialised and left in configuration mode, and entering and/or exiting configuration mode is what
> causes the crash. The recommendation is to look up the chipID before doing any mode swap"

That comment is in `it87.c` near L5999–6019. LHM probes 0x2E first, but it never exits 0x4E (see below), so after LHM
or the BIOS has touched it, 0x4E stays in config mode.

### 1.3 Enter / exit key sequences [LHM + PawnIO]
`KernelDriver/PawnIo/LpcPort.cs` L32–70, verbatim:

```csharp
case SuperIoConfigurationMode.IteLegacy:            // enter
    WritePort(_registerPort, 0x87);
    WritePort(_registerPort, 0x01);
    WritePort(_registerPort, 0x55);
    WritePort(_registerPort, _registerPort == 0x4E ? (byte)0xAA : (byte)0x55);
...
case SuperIoConfigurationMode.IteLegacy:            // exit
    // Do not exit config mode for the secondary SuperIO.
    if (_registerPort != 0x4E)
    {
        WritePort(_registerPort, 0x02);
        WritePort(_valuePort, 0x02);
    }
```

* **Enter at 0x2E:** `87 01 55 55` written to 0x2E.
* **Enter at 0x4E:** `87 01 55 AA` written to 0x4E.
* **Exit:** write register 0x02 = 0x02 (index 0x02, then data 0x02 to the data port). **LHM never exits 0x4E.**
* Config register access: write the index to `port`, then read or write data at `port+1`.
  - A word read is big-endian: `(inb(reg) << 8) | inb(reg+1)` (PawnIO `LpcIO.p` `superio_inw`).
* LDN select: config register **0x07**.

**0x4E special case** (`LpcIO.cs` L616–623, verbatim):

```csharp
// Read the chip ID before entering.
// If already entered (not 0xFFFF) and the register port is 0x4E, it is most likely bugged and should be left alone.
// Entering IT8792 in this state will result in IT8792 reporting with chip ID of 0x8883.
if (port.RegisterPort != 0x4E || !port.TryReadWord(CHIP_ID_REGISTER, out ushort chipId))
{
    port.IT87Enter();
    chipId = port.ReadWord(CHIP_ID_REGISTER);
}
```

`TryReadWord` returns false only when the value is `0xFFFF`. So at 0x4E: read the ID first, and send the key sequence
only if it reads 0xFFFF.

### 1.4 Full ITE detect sequence [LHM `LpcIO.DetectIT87`, L609–735]

1. Acquire `Global\Access_ISABUS.HTP.Method` with a 100 ms timeout. The whole of `Detect` runs under it
   (`LpcIO` constructor, L24–29).
2. Enter config mode as in §1.3. Read the chip ID word at **0x20**. Map it with the table in §1.1.
   - If the ID is unknown and not 0/0xFFFF: exit, which is a no-op on 0x4E, and report it.
3. `port.FindBars()` is the PawnIO `ioctl_find_bars` call.
   - It walks LDN 0..0xFE and records base registers 0x60/0x62 that read back stably. Those become the only
     I/O ports PawnIO will let you `inb`/`outb`.
   - **It must be called while in config mode.** It leaves some LDN selected.
4. Select **LDN 0x04** (Environment Controller). Read the base address **word at 0x60/0x61**, sleep 1 ms, read it
   again.
5. Read the chip version from **0x22**.
6. Select **LDN 0x07** (GPIO) and read the GPIO base word at **0x62**, twice. (IT8705F alone uses LDN 5 and 0x60.)
7. `FindGigabyteEC(...)`. This only fires for **Gigabyte + port 0x4E + chip ∈ {IT8790E, IT8792E, IT87952E}** (§3).
8. Exit config mode (only for 0x2E).
9. Validate:
   - Reject if `address != verify || address < 0x100 || (address & 0xF007) != 0`.
   - Apply the same check to the GPIO base.
10. Construct `IT87XX`. Register access (`LpcIO.CreateIteEnvironmentRegister`, L832–855; `RawSuperIoRegister.cs`):
    - **index port = base + 5**, **data port = base + 6**, using plain indexed I/O.
    - `ValidateSelectedRegister = chip != IT8688E`. After writing the index, LHM reads the index port back.
      A read counts as **valid only if the index port reads back the register number** (`IsSelectedRegisterValid`).
      An invalid read leaves that sensor's old value in place.

### 1.5 Constructor checks inside `IT87XX` [LHM `IT87XX.cs` L62–83]

* **Vendor ID register 0x58** must be `0x90` or `0x7F` (`ITE_VENDOR_IDS`). Otherwise the object stays empty, with
  no sensors.
* **Configuration register 0x00 bit 4 (0x10)** must be 1. IT8655E and IT8665E are exempt.

### 1.6 Per-chip capability table [LHM `IT87XX.cs` L85–283]

| | IT8696E (0x2E) | IT87952E (0x4E) |
|---|---|---|
| Voltages / Temps / Fans / Controls | 10 / 6 / 6 / 6 | 9 / 3 / 3 / 3 |
| `FAN_PWM_CTRL_REG` | `{0x15,0x16,0x17,0x7F,0xA7,0xAF}` | default list, only `0x15,0x16,0x17` used |
| `_hasExtReg` (8-bit duty in 0x63…) | **true** | **true** |
| 16-bit tach | yes | yes |
| Voltage gain | 0.012 V/LSB | 0.011 V/LSB |
| Bank select in LHM | no (`_bankCount=1`, `_requiresBankSelect=false`) | no |
| Linux feature flags | `NEWER_AUTOPWM, 12MV_ADC, 16BIT_FANS, SIX_FANS, NEW_TEMPMAP, SIX_PWM, SIX_TEMP, BANK_SEL, AVCC3, MMIO` | `NEWER_AUTOPWM, 11MV_ADC, 16BIT_FANS, TEMP_PECI, FANCTL_ONOFF, NOCONF, MMIO_H2RAM, H2RAM_EX_ADDR, H2RAM_DIRECT` |

**Bank select.** Linux marks IT8696E as `FEAT_BANK_SEL`, using register **0x06 bits 5–6**. LHM does **not** select
bank 0 for IT8696E.
* **Recommendation [UNCONFIRMED necessity]:** read 0x06. If bits 5–6 are non-zero, write them to 0 before reading
  sensors. LHM's `SelectBank` does `v = (v & 0x9F) | (bank << 5)`.
* Linux also saves and restores the bank around SMBus-related locking. It disables the EC's SMBus master through config
  register `IT87_SPECIAL_CFG_REG` with `smbus_bitmap = BIT(1)|BIT(2)` for IT8696E. LHM does neither.

---

## 2. Environment-controller register map (runtime, via base+5/base+6)

### 2.1 Register table [LHM `IT87XX.cs` L655–679 unless noted]

| Purpose | Register(s) | Notes |
|---|---|---|
| Configuration | `0x00` | bit 4 must be 1 (sanity) |
| Bank select | `0x06` bits 5–6 | IT8689E only in LHM; IT8696E per Linux |
| Fan 4/5/6 enable + 16-bit mode | `0x0C` | LHM: fan idx3 enabled iff bit4; idx4 iff bit5; idx5 iff bit2 (IT8665E uses 0x0B bit3) |
| Tach LSB | `0x0D, 0x0E, 0x0F, 0x80, 0x82, 0x4C` | idx 0..5 |
| Tach MSB (ext) | `0x18, 0x19, 0x1A, 0x81, 0x83, 0x4D` | idx 0..5 |
| Fan main control (on/off vs PWM, fans 1–3) | `0x13` bits 0–2 | bit set = PWM output active [Linux: cleared = on/off (full-speed) mode] |
| Fan control (on/off/polarity) | `0x14` | **LHM never touches it.** Linux sets bit `nr` only for "full speed" mode on FANCTL_ONOFF chips (IT87952E) |
| PWM control | `0x15, 0x16, 0x17, 0x7F, 0xA7, 0xAF` | **bit 7 = 1: automatic (SmartGuardian); 0: software/manual.** In auto mode the low bits select the temperature source [Linux: IT8696E NEW_TEMPMAP bits 3–5; older chips bits 0–1] |
| PWM duty / auto "start PWM" | `0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB` | 8-bit duty 0–255 in manual mode. **Same register is the SmartGuardian start PWM in auto mode** [Linux: `AUTO_BASE[nr]+3`] |
| SmartGuardian curve base | `0x60, 0x68, 0x70, 0x78, 0xA0, 0xA8` [Linux] | +0 fan-off temp, +1 start temp, +2 full-speed temp, +3 start PWM (=duty reg), +4 slope (1/8 PWM units), +5 hysteresis. **LHM never writes these** |
| Temperatures | `0x29 + i` | signed °C. LHM: valid iff `0 < v < 127`, otherwise null |
| Voltages | `0x20..0x28, 0x2F, 0x2C, 0x2D, 0x2E` (index order) | raw × gain |
| Vendor ID | `0x58` | 0x90 / 0x7F |
| Temp offsets | `0x56,0x57,0x59,0x5A,0x90,0x91` [Linux] | not used by LHM |

### 2.2 Fan RPM [LHM `IT87XX.Update` L478–498], verbatim

```csharp
int value = ReadByte(FAN_TACHOMETER_REG[i], out bool valid);          // LSB
value |= ReadByte(FAN_TACHOMETER_EXT_REG[i], out valid) << 8;          // MSB
if (value > 0x3f)
    Fans[i] = value < 0xffff ? 1.35e6f / (value * 2) : 0;
else
    Fans[i] = null;
```

* **RPM = 675000 / count.** A count of 0xFFFF means stopped (0 RPM).
* A count of 0x3F or less is reported as "no reading" (null).
* Skip channels that `0x0C` marks disabled (indices 3–5 only, and only when the chip has 5+ fans).
* The non-16-bit path, with an 8-bit count and a divisor in 0x0B, only applies to IT8705F rev<3 and IT8712F rev<8.
  Ignore it for us.

### 2.3 PWM read-back [LHM `IT87XX.Update` L524–549]

```csharp
byte value = ReadByte(FAN_PWM_CTRL_REG[i], out bool valid);
if ((value & 0x80) > 0)      Controls[i] = null;                 // automatic: LHM reports nothing
else if (_hasExtReg)         Controls[i] = round(ReadByte(FAN_PWM_CTRL_EXT_REG[i]) * 100 / 255);
else                         Controls[i] = round((value & 0x7F) * 100 / 127);
```

For Gigabyte G3 SmartFan on the second chip, Linux reads the *live* firmware PWM from H2RAM `0x911/0x912/0x913` while
the firmware is in charge (§3.5). LHM does not.

### 2.4 Voltages (brief) [LHM]

* `Voltages[i] = gain * raw`, where gain is 0.012 for IT8696E and 0.011 for IT87952E. A value of 0 maps to null.
* `SuperIOHardware.Update` (L6265–6277) then scales it: `V = v + (v - Vf) * Ri / Rf`, with defaults Ri=0, Rf=1, Vf=0.
* X870 AORUS ELITE WIFI7 example (IT8696E, `SuperIOHardware.cs` L2404–2412):
  - `Vcore`(0)
  - `+3.3V`(1, Ri 6.49 / Rf 10)
  - `+12V`(2, 5/1)
  - `+5V`(3, 1.5/1)
  - `CPU NB/SoC`(4), `CPU Misc`(5), `CPU VDDIO`(6), `DRAM VDD`(7), `DRAM VDDQ`(8)

### 2.5 "Old" vs "new" PWM [LHM + Linux]

* **New ("ext-reg", NEWER_AUTOPWM) chips:** IT8721F, IT8728F, IT8665E, IT8686E/88E/89E, **IT87952E**, IT8628E, IT8625E,
  IT8620E, IT8613E, IT8792E, IT8655E, IT8631E, IT8638E, **IT8696E**, IT8772E (`IT87XX.cs` L98–114).
  - The duty is **0–255** in `0x63+8n`-style registers.
  - The `PWM_CTRL` register keeps only mode (bit 7) and temperature-map bits.
* **Old chips:** 7-bit duty in `PWM_CTRL` bits 0–6. LHM writes `value >> 1`, giving 0–127.
* LHM's percent-to-byte conversion is `(byte)(percent * 2.55f)`, which truncates (`SuperIOHardware.GetSoftwareValueAsByte`
  L120–125). So 100% maps to 255 and 50% maps to 127.

---

## 3. Taking manual control and restoring (exact LHM semantics)

Source: `IT87XX.cs` L311–366 (`SetControl`), L600–622 (`TrySaveDefaultFanPwmControl`), L624–650
(`RestoreDefaultFanPwmControl`).

### 3.1 SetControl, verbatim

```csharp
public void SetControl(int index, byte? value)
{
    if (!Mutexes.WaitIsaBus(10)) return;                       // NOTE: silently drops the request
    try
    {
        if (!value.HasValue) { RestoreDefaultFanPwmControl(index); return; }

        byte fanMainControl = 0;
        bool needsFanMainControl = index < 3 &&
            (!_restoreDefaultFanPwmControlRequired[index] || !_initialFanOutputModeEnabled[index]);
        if (needsFanMainControl && !_register.TryReadRegister(FAN_MAIN_CTRL_REG, out fanMainControl)) return;

        if (!TrySaveDefaultFanPwmControl(index, fanMainControl)) return;   // first time only

        // Disable the controller when setting values to prevent it from overriding them
        if (_gigabyteController != null) _gigabyteController.Enable(false);

        if (index < 3 && !_initialFanOutputModeEnabled[index])
            WriteByte(FAN_MAIN_CTRL_REG, (byte)(fanMainControl | (1 << index)));

        if (_hasExtReg)
        {
            if (Chip == Chip.IT8689E) WriteByte(FAN_PWM_CTRL_REG[index], 0x7F);
            else WriteByte(FAN_PWM_CTRL_REG[index], (byte)(_initialFanPwmControl[index] & 0x7F));
            WriteByte(FAN_PWM_CTRL_EXT_REG[index], value.Value);
        }
        else WriteByte(FAN_PWM_CTRL_REG[index], (byte)(value.Value >> 1));
    }
    finally { Mutexes.ReleaseIsaBus(); }
}
```

### 3.2 What is saved, and when [LHM]

The save happens lazily, on the **first** manual write to each channel. It is not done at startup. Per channel:

* `_initialFanPwmControl[i]`: the raw `PWM_CTRL[i]` byte, including auto bit 7 and the temperature-map bits.
* `_initialFanPwmControlExt[i]`: the raw `PWM_DUTY[i]` byte, which is the auto-mode start PWM.
* `_initialFanOutputModeEnabled[i]`, for i < 3 only: bit `i` of 0x13.
  - This was fixed in LHM PR #2528 (2026-09-17). Before that LHM stored the whole byte, which was wrong.

All of this lives in **process memory only**. LHM also used to have a "0-initialized control registers array"
special case; it was removed in #2137.

### 3.3 Restore, verbatim

```csharp
private void RestoreDefaultFanPwmControl(int index)
{
    if (_restoreDefaultFanPwmControlRequired[index])
    {
        byte fanMainControl = 0;
        if (index < 3 && !_register.TryReadRegister(FAN_MAIN_CTRL_REG, out fanMainControl)) return;

        WriteByte(FAN_PWM_CTRL_REG[index], _initialFanPwmControl[index]);          // re-arms auto (bit 7)
        if (index < 3)
        {
            bool isEnabled = (fanMainControl & (1 << index)) != 0;
            if (isEnabled != _initialFanOutputModeEnabled[index])
                WriteByte(FAN_MAIN_CTRL_REG, (byte)(fanMainControl ^ (1 << index)));
        }
        if (_hasExtReg) WriteByte(FAN_PWM_CTRL_EXT_REG[index], _initialFanPwmControlExt[index]);

        _restoreDefaultFanPwmControlRequired[index] = false;

        // restore the GB controller when all fans become restored
        if (_gigabyteController != null && _restoreDefaultFanPwmControlRequired.All(e => !e))
            _gigabyteController.Restore();
    }
}
```

**When LHM restores:**
* When a control's mode becomes `Default`, through `ControlModeChanged`, which calls `SetControl(i, null)`.
* In `SuperIOHardware.Close()` (L6333–6342), which loops `SetControl(index, null)` over every control.
* Later in `IT87XX.Close()` (L554–560), which calls `_gigabyteController?.Dispose()` and in turn `Restore()`.

The order is `Motherboard.Close()`: sub-hardware first, then `_lpcIO.Close()` (`Motherboard.cs` L199–209).

**Write order.**
* LHM restores `PWM_CTRL` (auto on) **before** `PWM_DUTY`, which is the start PWM.
* Linux does the opposite: "Restore Start PWM before restoring the automatic-mode control byte." (`it87.c`
  `it87_restore_conventional_pwm`).
* **Recommendation:** use the Linux order. Write the duty/start-PWM, then the control byte, then 0x13.

### 3.4 Safety observations (LHM behaviour, consequences)

1. **No crash safety.** If the process dies, the fans stay at the last manual duty. The 0x947 SmartFan byte also stays
   0 on the second chip. Nothing in LHM persists the saved bytes.
2. **Lazy capture can save a dirty state.** If a previous crashed run, FanControl, or LHM left a channel in manual mode,
   the "initial" bytes are themselves manual. "Restore" then just re-applies manual.
3. **The duty register is the auto start PWM.** Writing a manual duty overwrites the BIOS curve's start PWM. If you
   restore only `PWM_CTRL` bit 7 and not `PWM_DUTY`, the BIOS curve comes back with a wrong start PWM.
4. **Mutex timeout drops writes.** At 10 ms with no retry, a busy mutex means the write never happens.
5. **Not covered:** `Close()` of `IT87XX` calls `_gigabyteController.Restore()` **without** holding the ISA mutex.
   The IsaBridge path also writes PCI config **without** `Global\Access_PCI`. The pre-PawnIO implementation did take
   `WaitPciBus(10)`.
6. **No resume handling.** Nothing re-checks state after S3/S4. The BIOS may re-initialise the EC, and its cached
   `_enabled` flags in the Gigabyte controller may go stale. Linux it87 explicitly re-applies overrides on resume
   (`it87_reapply_overrides`).

---

## 4. Gigabyte "SmartFan" controller on the second ITE (EC firmware in H2RAM)

### 4.1 What and why [LHM `IsaBridgeGigabyteController.cs` doc comment, L13–18]
> "This is a controller present on some Gigabyte motherboards for both Intel and AMD, that is in custom firmware
> loaded onto the 2nd ITE EC. It can be accessed by using memory mapped IO, mapping its internal RAM onto main RAM via
> the ISA Bridge. This class can disable it so that the regular IT87XX code can drive the fans."

While the Gigabyte firmware is active, it rewrites the second chip's PWM registers. Manual writes get overridden.

### 4.2 When LHM attaches it [LHM `LpcIO.FindGigabyteEC` L737–772, `FindGigabyteEcUsingSmfi` L890–918]

```csharp
// The controller only affects the 2nd ITE chip if present, and only a few
// models are known to use this controller.
if (motherboard.Manufacturer != Manufacturer.Gigabyte || port.RegisterPort != 0x4E ||
    chip is not (Chip.IT8790E or Chip.IT8792E or Chip.IT87952E))
    return null;
```

1. **SMFI check.** Select **LDN 0x0F** (SMFI / H2RAM) on 0x4E and read config register **0x30** (LD active) twice,
   1 ms apart. If the two reads differ, or the value is 0, there is no controller.
2. With the **Hawk** driver backend, the controller is `GigabyteController`, which is driver-internal.
   **With PawnIO, `CreateGigabyteIteController()` returns null** (`KernelDriver/PawnIo/HardwareDriver.cs` L50).
   The code therefore falls back to `IsaBridgeGigabyteController.TryCreate` (below).
3. Otherwise, the ECIO fallback applies **only when the chip is IT8792E on AMD**, not to IT87952E (§4.5).

The controller object is attached **only to the 0x4E chip's `IT87XX`**. The primary chip gets `null`.
**[UNCONFIRMED]** whether the Gigabyte firmware on B850 also overrides IT8696E channels. LHM assumes it does not.

### 4.3 IsaBridgeGigabyteController (PawnIO path) [LHM + PawnIO `IsaBridgeEC.p`]

**Constants:**
* `ControllerFanControlArea = 0x900`, `ControllerEnableRegister = 0x47`, so the **enable byte is at H2RAM offset 0x947**.
* Version bytes sit at 0x900/0x901. Linux reads them as G2/G3 major/minor; LHM's ECIO variant requires `0x900 == 1`.

**TryCreate:**
1. `FindSuperIoMMIO` calls PawnIO `ioctl_find_superio_mmio`. Inside the module:
   - **0x2E:** enter (`87 01 55 55`) and read the ID. If it is IT8688E/89E/96E/98E, read config **0x24**; if bit 5
     is set, `base = ((b|0xF0)<<24)|((b>>6)<<20)` and size 0x2000. Then **exit** 0x2E.
   - **0x4E:** read the ID, and enter (`87 01 55 AA`) only if it is 0xFFFF. **Never exit.**
   - For IT8790E/IT8792E: select LDN 0x0F, read **0xF5, 0xF6**, and compute
     `base = (((F6<<4)|(F5>>4))<<12) | 0xFF000000`, size 0x2000.
   - For **IT87952E:** also read **0xFC**, and compute
     `base = (FC<<24) | (((F6<<4)|(F5>>4))<<12) | 0xF0000000`, size 0x2000.
   - The module runs the whole scan twice, 1 ms apart, and only accepts identical results.
   - LHM uses the **second** mapping (index 1, the 0x4E chip).
2. `GetOriginalState` calls `ioctl_iomem_mmio_get_org_state`.
   - This saves the original AMD bridge config, once per module instance.
   - It first verifies that **PCI 00:14.3** has vendor 0x1022 and class/sub/prog-IF `0x060100`.
3. `EnterMmio`:
   - Calls `ioctl_map_superio_mmio`.
   - If the original state is not already `Enabled4E`, calls `ioctl_iomem_mmio_set_state(2 /*Enabled4E*/)`.
4. Reads 1 byte at offset 0x947. **If the read fails or returns 0xFF, there is no controller.**
5. `ExitMmio` calls `set_state(-1 /*Original*/)`, which restores the saved bridge config, then unmaps.

**AMD bridge registers touched** [PawnIO `IsaBridgeEC.p`, `amd_*`]. All are dword PCI config accesses on **bus 0,
device 0x14, function 3**:

| Reg | Name (module) | Enabled4E value |
|---|---|---|
| `0x48` | IoMemPortDecodeEnable | old value with **bit 5 (0x20)** set, all other bits kept (fixed in module commit `d69cd95c2a`, 2026-07-27, first shipped in **0.2.10**; the vendored **0.2.12** includes it) |
| `0x60` | PCIMemoryStartAddressForLpc | `((start+1) << 16) \| start`, where `start = (mmio_base >> 16) & 0xFFFF` |
| `0x6C` | ROMAddressRange2 | `0xFFFF0000 \| (start+1)` |

* "Original" writes back the three saved dwords.
* The module's `unload()` also restores the original config if needed, then unmaps.
* The old pre-PawnIO LHM code (`IsaBridgeGigabyteController.cs` at `1704f8c7`) did the same on AMD:
  - It used `memoryRangePortEnableMask = 1<<5` on 0x48, `pciAddressEnd<<16|pciAddressStart` on 0x60, and
    `0xFFFF<<16|pciAddressEnd` on 0x6C.
  - It held `Access_PCI` while doing so, and restored the original values immediately after each access.

**Enable(enabled)** [LHM L91–163]:
* Enter MMIO.
* On the first call, read 0x947: `_restoreEnabled ??= (byte != 0)`, `_enabled = (byte != 0)`.
* If the state differs, write **`Convert.ToByte(enabled)`**, i.e. the whole byte becomes 0x00 or 0x01.
* `Thread.Sleep(500)`.
* Exit MMIO (bridge restored, unmapped).

**Restore():** `Enable(_restoreEnabled)`.

**Caveats:**
* The byte is written whole. If the original was something like 0x03, LHM's restore writes 0x01.
  Linux it87 only toggles **bit 0** of 0x947 and restores the exact saved byte.
* `_enabled` is cached and never re-read, so a firmware re-enable after resume is never noticed.

### 4.4 Linux it87 view of the same firmware [Linux, for cross-checking only]

Linux detects the Gigabyte H2RAM SmartFan generation (`it87_detect_h2ram_smartfan`):

* **G3:** `H2RAM[0x900]==0x01 && [0x901]==0x00` on IT8792E or **IT87952E**. This is likely our second chip
  **[UNCONFIRMED]**.
* **G2:** `0x900==0x00` and `0x901 ∈ {01,03,04}`, IT8792E only.
* **G1:** version at 0xA00/0xA01.

G3 facts:

* `0x947` bit 0 is the SmartFan enable for the whole controller. It also covers the "IT57xx extension" channels, which
  have their version at 0xC00/0xC01 and vectors at 0xC30/0xC60/0xC90/0xCC0.
* Live PWM feedback for the three base channels is at `0x911/0x912/0x913`.
* "**G3 tachometers are authoritative in H2RAM**": `0x916/0x917`, `0x918/0x919`, `0x91A/0x91B` (LSB/MSB).
* Per-channel curve "vectors" start at `0x950 / 0x980 / 0x9B0`:
  - +2 start temp, +3 full-speed temp, +4 duty, +5/+6 slope.
  - Extra vectors have their start temp at `+7 + 4*i`, i < 9. A start temp of 0x64 disables that vector.

**The Linux approach differs from LHM's:**
* For G2/G3, Linux **leaves SmartFan on** (0x947 bit 0 = 1) and "flattens" a channel's vector to a fixed duty:
  start 0, full 0x7F, duty = pwm, slope 0, extra vectors disabled. It saves and restores every byte it touches.
* Only for G1 does Linux hand control to the conventional ITE registers by clearing 0x947.
* LHM instead clears 0x947 for every generation and drives the conventional registers.

Which approach is safer on B850 is **[UNCONFIRMED]**. LHM's approach is what FanControl users run today. On IT8689E,
and on IT8688E revision ≥2, Linux also disables "extra vectors" at `0x212 + nr*0x10 + vec*4` (bit 7) and
`0x31C + nr*0x10` (bits 0–5). It does **not** do this for IT8696E.

**MMIO base discrepancy [UNCONFIRMED which is right].** The two implementations compose the IT87952E H2RAM base
differently:

* **PawnIO** (used by LHM): `0xF0000000 | FC<<24 | F6<<16 | (F5>>4)<<12`. This is a clean 4 KiB-aligned concatenation.
* **Linux:** `0xFC000000 | (FC&0x0F)<<24 | F6<<16 | (F5&0xF0)<<12`. Here the F5 nibble overlaps F6's low nibble,
  and the top byte is forced differently.

The IT8792E formulas differ in the same F5-nibble way. Log the raw F5/F6/FC values and both results on our board.

Linux also marks IT87952E `FEAT_H2RAM_DIRECT` ("H2RAM MMIO needs no ISA bridge"), whereas PawnIO always reprograms
D14F3.

### 4.5 ECIO variant (`EcioPortGigabyteController` + `IT879xEcioPort`) [LHM], not our path

Used only for **IT8792E on AMD** when SMFI is unavailable:
* Ports **0x3F4** (command/status) and **0x3F0** (data). It waits for IBE (`status & 2 == 0`) and OBF
  (`status & 1`), with a 1000 ms timeout.
* Read: command `0xB0`, then offset high byte, then offset low byte, then read data.
* Write: command `0xB1`, offset high byte, offset low byte, then the value.
* Compatibility check: `H2RAM[0x900] == 1`.
* Enable/disable 0x947 exactly as above, with a 500 ms sleep.

PawnIO's LpcIO only allows I/O to ports that `find_bars` discovered, plus 0x25C/0x25D. **[UNCONFIRMED]** whether
0x3F0/0x3F4 would be reachable.

---

## 5. Locking conventions [LHM `Hardware/Mutexes.cs`]

| Mutex name | Guards | LHM timeout |
|---|---|---|
| `Global\Access_ISABUS.HTP.Method` | All LPC / Super I/O config and runtime I/O | 10 ms (`Update`, `SetControl`), 100 ms (detection, `GetReport`) |
| `Global\Access_PCI` | PCI config space | used elsewhere. **Not** taken by the PawnIO IsaBridge path |
| `Global\Access_EC` | ACPI EC (0x62/0x66) | n/a here |
| `Global\RazerReadWriteGuardMutex`, `Global\Access_USB_Sensors` | other | n/a |

* **Creation:** `MutexAcl.Create(false, name, out _, security)`, with the security descriptor granting **Everyone
  (WorldSid) FullControl**.
  - On `UnauthorizedAccessException`, it falls back to `Mutex.OpenExisting(name)`.
  - If both fail, the mutex is null and `Wait*` returns true (no locking).
* **Wait:** `WaitOne(timeout)`. `AbandonedMutexException` is treated as **acquired**; `InvalidOperationException`
  is treated as not acquired.
* **Scope:** one lock covers one whole logical transaction:
  - an entire `Update()` (all channels),
  - an entire `SetControl()`, including the Gigabyte EC toggle and its **500 ms sleep**,
  - the entire detection.
* PawnIO's own doc comments on every LpcIO ioctl say:
  > "You should acquire the "\BaseNamedObjects\Access_ISABUS.HTP.Method" mutant before calling this"
* Mutexes are opened only on Windows 8+ (`KernelDriver/HardwareDriver.OpenComputerSession`).

**Recommendations for our service:**
* Use the same name and the same permissive ACL.
* Hold it across *enter config → … → exit* and across each register-transaction batch.
* Use a longer timeout, around 100–500 ms, and **retry or alarm instead of dropping a write**.
* Also take `Global\Access_PCI` around any IsaBridgeEC state change.

---

## 6. Labels / header mapping in LHM

### 6.1 What LHM shows for *this* board (Model.Unknown, Manufacturer.Gigabyte)

* **IT8696E** uses the `GetIteConfigurationsB` Gigabyte default (`SuperIOHardware.cs` L2753–2773):
  - "Voltage #1..#7" (hidden), "+3V Standby" (Ri 10, Rf 10), "CMOS Battery" (10/10)
  - "Temperature #1..#6"
  - "Fan #1..#6"
  - controls "Fan #1..#6"
* **IT87952E**, if present, uses the `GetIteConfigurationsC` Gigabyte default (L3071–3091):
  "Temperature #1..#3", "Fan #1..#3", controls "Fan #1..#3".

### 6.2 Closest siblings (board-specific code, not our board)

**X870 AORUS ELITE WIFI7 / ICE**: IT8696E (L2402–2430) and IT87952E (L3049–3069).

| Chip idx | IT8696E fan/control | IT8696E temp | IT87952E fan/control | IT87952E temp |
|---|---|---|---|---|
| 0 | CPU Fan | System #1 | System Fan #5 / Pump | PCIe x4 |
| 1 | System Fan #1 | PCH | System Fan #6 / Pump | External #2 |
| 2 | System Fan #2 | CPU | System Fan #4 | System #2 |
| 3 | System Fan #3 | PCIe x16 | – | – |
| 4 | CPU Optional Fan | VRM MOS | – | – |
| 5 | (not mapped) | EC | – | – |

**X870E AORUS PRO / PRO ICE / XTREME AI TOP** (and X670E AORUS XTREME on IT8689E):
* IT8696E (L2690–2720) is the same as above, except temperature 5 is "External #1".
* IT87952E (L3026–3047) is the same as above.

**B650 AORUS ELITE family** (IT8689E, L2003–2061):
* Fans: CPU Fan(0), System Fan #1(1), #2(2), #3(3), **System Fan #4 / Pump(4)**, **CPU Optional Fan(5)**.
  B650 EAGLE AX instead has CPU Optional at index 4.
* Temps: System(0), PCH(1), CPU(2), PCIe x16(3), VRM MOS(4), VSoC MOS(5).

### 6.3 Our board's header-to-channel mapping [UNCONFIRMED]

The board has six headers: CPU_FAN, CPU_OPT, SYS_FAN1, SYS_FAN2, SYS_FAN3, FAN4_PUMP. There are two candidate layouts:

* **(a) X870-Elite style:** IT8696E 0=CPU_FAN, 1=SYS_FAN1, 2=SYS_FAN2, 3=SYS_FAN3, 4=CPU_OPT. FAN4_PUMP is then either
  IT87952E idx 2 ("System Fan #4") or IT8696E idx 5.
* **(b) B650-Elite style:** IT8696E 4=FAN4_PUMP, 5=CPU_OPT.

Determine it empirically (§8). On X870 Elite, LHM labels temperature idx 5 as "EC" and idx 1 as "PCH" (the chipset
on B850). Treat all temperature labels as guesses until checked against the BIOS H/W Monitor page.

---

## 7. Recommended sequences for our Rust service (adapted from LHM, MPL-2.0)

These are our recommendations. Steps marked (LHM) mirror LHM; the others are additions.

### 7.1 Detect (once at start and after resume)
1. Lock `Access_ISABUS.HTP.Method`.
2. **0x2E:** PawnIO select slot 0, then enter `87 01 55 55`.
   - Read the ID word at 0x20; expect `0x8696`.
   - Read 0x22 for the version.
   - `find_bars`.
   - Select LDN 4 and read the base at 0x60 twice. Validate: equal, ≥0x100, `& 0xF007 == 0`.
   - Exit (`0x02 → 0x02`).
3. **0x4E:** PawnIO select slot 1.
   - Read the ID at 0x20 **without** entering. Only if it reads 0xFFFF, enter with `87 01 55 AA` and read it again.
   - Expect `0x8695` (IT87952E), or 0xFFFF/garbage, meaning there is no second chip.
   - `find_bars`; select LDN 4; read and validate the base; select LDN 7 / 0x62 is optional.
   - **Do not exit.**
   - Select LDN 0x0F, read 0x30 twice, and log 0xF5/0xF6/0xFC for diagnostics.
4. On the runtime side (base+5 / base+6, with index read-back validation), check `0x58 ∈ {0x90, 0x7F}` and
   `0x00 & 0x10`. Read 0x06 and log it (bank bits).
5. Unlock.

### 7.2 Read (every tick)
Lock, then:
* Tach LSB/MSB, giving `675000 / count`.
* `0x0C` to mask disabled fans.
* Temps `0x29+i`.
* `PWM_CTRL` bit 7 to know auto/manual. In manual mode, also read `PWM_DUTY`.

Unlock.

### 7.3 Take manual control of channel *i* (first time)
1. Lock.
2. **Snapshot and persist to disk before writing anything** (`fsync`):
   - `PWM_CTRL[i]` and `PWM_DUTY[i]`
   - bit `i` of 0x13 (i < 3) and of 0x14
   - the 0x947 byte, if the channel is on the Gigabyte-controlled chip
3. If a persisted snapshot from a crashed run already exists, **reuse it** rather than re-capturing.
4. If *i* is on the 0x4E chip and the Gigabyte controller is present:
   - lock `Access_PCI`
   - IsaBridgeEC: map → Enabled4E → read 0x947 → write 0 (or `byte & ~1`) → Original → unmap
   - wait ~500 ms (LHM)
5. For i < 3, if bit `i` of 0x13 is clear, set it (LHM).
6. Write `PWM_CTRL[i] = saved & 0x7F`. This keeps the temperature-map bits and clears bit 7 (LHM). For IT8689E LHM
   writes 0x7F, which does not apply to us.
7. Write `PWM_DUTY[i] = duty` (0–255) (LHM).
8. Unlock.

### 7.4 Write a new duty (steady state)
Lock. Re-assert `PWM_CTRL[i] & 0x7F`, which is cheap and self-heals if the firmware flipped bit 7. Write
`PWM_DUTY[i]`. Unlock.

Optionally, read back `PWM_CTRL` bit 7 and 0x947 periodically to detect firmware takeover (resume, BIOS SMI).

### 7.5 Restore channel *i* (on stop, error, panic, service shutdown, before sleep)
1. Lock.
2. Write `PWM_DUTY[i] = saved_duty`, then `PWM_CTRL[i] = saved_ctrl`, then fix bit `i` of 0x13 (and 0x14) to the saved
   value. This is the Linux order; LHM writes CTRL before DUTY.
3. When **all** channels of the 0x4E chip are restored, write 0x947 back to the **exact saved byte** through
   IsaBridgeEC (LHM writes 0/1).
4. Unlock. Delete the persisted snapshot only after every step has succeeded.

Hook this to the Windows service stop/shutdown/`PBT_APMSUSPEND` handlers and to a panic hook. Re-run detection and
re-apply after `PBT_APMRESUMEAUTOMATIC`.

---

## 8. Open items to verify on the real hardware (read-only first)

1. **Is there a chip at 0x4E?** Read config 0x20/0x21 on 0x4E (non-entering read first). Record the ID, the LDN 4 base,
   LDN 0x0F reg 0x30, and 0xF5/0xF6/0xFC.
2. **Primary chip ID and base.** Expect 0x8696 and a base around 0xA40 (typical, **unconfirmed**). Record 0x06 (bank).
3. **Gigabyte H2RAM**, if a second chip exists:
   - Read 0x900/0x901 (version; G3 if `01 00`) and 0x947 (enable byte, record the exact value) through IsaBridgeEC.
   - Record D14F3 0x48/0x60/0x6C before and after.
4. **Header mapping.**
   - With BIOS Smart Fan running, compare each tach channel's RPM against the BIOS H/W Monitor or Gigabyte Control
     Center per header.
   - Then, one channel at a time, set a manual duty (for example 100%) briefly and watch which physical fan responds.
     Restore immediately.
5. Do second-chip fans respond to conventional PWM writes while 0x947 = 1? This tells you whether the Gigabyte
   controller actually overrides them on this BIOS. Also check whether IT8696E channels are ever overridden.
6. Are IT87952E tach registers (0x0D..) valid while G3 SmartFan is on? Linux reads the tach from H2RAM 0x916.. instead.

---

## 9. Source file index (for MPL-2.0 attribution)

LHM, pinned at `920c78236589abfe7431eb077495ffc7603424bd` (prefix `LibreHardwareMonitorLib/`):

| File | What we take from it |
|---|---|
| `Hardware/Motherboard/Lpc/IT87XX.cs` | Register arrays, RPM formula, manual/restore logic (L40–283, L311–366, L441–552, L600–679) |
| `Hardware/Motherboard/Lpc/LpcIO.cs` | Detection order, chip-ID map, LDN/base reads, validation, Gigabyte EC discovery (L82–99, L609–772, L832–855, L890–942) |
| `Hardware/Motherboard/Lpc/Chip.cs` | Chip enum / IDs |
| `Hardware/Motherboard/Lpc/IsaBridgeGigabyteController.cs` | 0x947 enable logic, enter/exit MMIO pattern |
| `Hardware/Motherboard/Lpc/EcioPortGigabyteController.cs`, `IT879xEcioPort.cs` | ECIO variant (IT8792E/AMD) |
| `Hardware/Motherboard/Lpc/GigabyteController.cs`, `IGigabyteController.cs` | Hawk-driver variant / interface |
| `KernelDriver/PawnIo/LpcPort.cs` | ITE enter/exit key sequences, 0x4E no-exit rule |
| `KernelDriver/PawnIo/IsaBridgeEc.cs`, `KernelDriver/IsaBridgeMmioState.cs` | IsaBridgeEC ioctl usage, state enum (`Original=-1, Disabled=0, Enabled2E=1, Enabled4E=2`) |
| `KernelDriver/RawSuperIoRegister.cs` | index/data access and index read-back validation |
| `Hardware/Mutexes.cs` | Mutex names / ACL / timeouts |
| `Hardware/Motherboard/SuperIOHardware.cs` | Labels (L2003–2061, L2402–2430, L2690–2720, L2753–2773, L3026–3091), Close→restore (L6333–6342), percent→byte (L120–125) |
| `Hardware/Motherboard/Identification.cs`, `Model.cs`, `Motherboard.cs` | Board identification, close order |

PawnIO.Modules @ `b232c3aa` (LGPL-2.1+): `LpcIO.p` (port allow-list, `find_bars`) and `IsaBridgeEC.p` (MMIO
discovery, AMD D14F3 programming).

Linux it87 (frankcrawford/it87, GPL-2.0). Used for **facts only**: auto-PWM register semantics, the H2RAM G1/G2/G3
layout, bank select and 0x4E config-mode warnings.

Other references:
* OpenRGB issue #4823 (B850M AORUS ELITE WIFI6E ICE reports IT8696E): https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/4823
* The FPS Review board review (six fan headers: CPU_FAN, CPU_OPT, SYS_FAN1–3, FAN4_PUMP): https://www.thefpsreview.com/2025/01/06/gigabyte-b850-aorus-elite-wifi7-motherboard-review/
