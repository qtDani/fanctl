# PawnIO module research (LpcIO, AMDFamily17, IsaBridgeEC) + LibreHardwareMonitor usage

Researched 2026-12-15.

| Source | Version pinned |
|---|---|
| PawnIO.Modules | tag **0.2.12** (latest release, published 2026-11-17) — https://github.com/namazso/PawnIO.Modules/tree/0.2.12 |
| LibreHardwareMonitor | master @ **920c78236589abfe7431eb077495ffc7603424bd** (2026-12-10) — https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/920c78236589abfe7431eb077495ffc7603424bd |
| PawnIO (driver/lib) | `C:\Program Files\PawnIO\PawnIOLib.h` (installed) + https://github.com/namazso/PawnIO/blob/HEAD/PawnIOLib/PawnIOLib.cpp, `PawnIO/include/pawnio_um.h` |

Below, `MOD/` = `https://github.com/namazso/PawnIO.Modules/blob/0.2.12/` and
`LHM/` = `https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/920c78236589abfe7431eb077495ffc7603424bd/`.

---

## 0. Vendored blobs

`release_0_2_12.zip` (SHA-256 `09698897CE19B92F1043A2E322CFCF0B1FE823E0B576971B178A65244FB0AF9D`) is extracted to
`vendor/pawnio-modules/release_0_2_12/`. It contains 28 `.bin` files plus `COPYING` (LGPL-2.1):

AMDFamily0F, AMDFamily10, **AMDFamily17**, AMDReset, AppleT2Smc, ARMMSR, DellSMM, Echo, IntelMCHBAR, IntelMSR,
IntelOOBMSM, IntelPCHThermal, **IsaBridgeEC**, LedsValve, LpcACPIEC, LpcCrOSEC, **LpcIO**, LpcThinkpadEC, Nvidia,
PcSpeaker, RadeonSMU, RyzenSMU, SmbusI801, SmbusIntelSkylakeIMC, SmbusNCT6793, SmbusPIIX4, XiaomiTm2424Fan, ZhaoxinMSR.

SHA-256 of the three we need:

| Blob | Size | SHA-256 |
|---|---|---|
| LpcIO.bin | 18076 | `B3896A1CAB0D808FCA31FE2EBCAE045D59DAC690DA87B17C858BB8DA357EB45E` |
| AMDFamily17.bin | 10652 | `DAE74615761B78BDF064DFB3E136252DDCC6FC727D88F14738D0E5800D427A91` |
| IsaBridgeEC.bin | 51164 | `2C5EC9D09BA42C980C917F83F528E9643CEEE386C84FFA8765C521CD1BBBA304` |

LHM's embedded copies are from release **0.2.11** (per `LHM/LibreHardwareMonitorLib/Resources/PawnIo/README`). They are
**byte-identical** to 0.2.12 for LpcIO, AMDFamily17 and IsaBridgeEC (and for every other module except IntelMSR).
This was checked by comparing SHA-256 hashes.

---

## 1. PawnIO calling convention (applies to all modules)

From `PawnIOLib.h` (installed):

```c
HRESULT pawnio_open(PHANDLE handle);
HRESULT pawnio_load(HANDLE handle, const UCHAR* blob, SIZE_T size);
HRESULT pawnio_execute(HANDLE handle, PCSTR name,
                       const ULONG64* in, SIZE_T in_size,     // in_size = number of u64s
                       PULONG64 out, SIZE_T out_size,         // out_size = number of u64s
                       PSIZE_T return_size);                  // u64s written
HRESULT pawnio_close(HANDLE handle);
```
(There are also `_win32` (BOOL+GetLastError) and `_nt` (NTSTATUS) variants of each, and `pawnio_execute_async*`.)

- The function **name must be < 32 bytes**. Otherwise you get `STATUS_NAME_TOO_LONG`. On the wire the name is a zero-padded
  32-byte header followed by the u64 input array.
- The HRESULT is `HRESULT_FROM_WIN32(RtlNtStatusToDosError(ntstatus))` of the module's return value. To get the raw
  module NTSTATUS, use `pawnio_execute_nt`.
- **One handle = one loaded module instance with its own globals.** LHM opens a fresh device handle per wrapper object
  (`PawnIo.LoadModuleFromResource` → `CreateFile(\\?\GLOBALROOT\Device\PawnIO)` + `IOCTL_PIO_LOAD_BINARY`). Module state
  such as LpcIO's selected slot and BAR whitelist, or IsaBridgeEC's mappings and saved config, lives per handle.
- `pawnio_load` runs the module's `main()`. AMDFamily17 and IsaBridgeEC return `STATUS_NOT_SUPPORTED` on the wrong
  vendor or family, so the load fails.
- On handle close the driver calls the module's `unload()` if it has one. IsaBridgeEC uses this to restore the bridge config and unmap.
- Size checks come from the `DEFINE_IOCTL_SIZED(name, IN, OUT)` macro (`MOD/include/pawnio.inc`):
  ```pawn
  #define DEFINE_IOCTL_SIZED(%1,%2,%3) \
      forward NTSTATUS:%1(in[%2], in_size, out[%3], out_size); \
      public NTSTATUS:%1(in[%2], in_size, out[%3], out_size) \
          if (((%2) != 0 && in_size != (%2)) || ((%3) != 0 && out_size != (%3))) \
              return STATUS_INVALID_PARAMETER; \
          else
  ```
  A non-zero IN or OUT count must match **exactly**, otherwise the call returns `STATUS_INVALID_PARAMETER`. A count of 0 is not checked.
- **No module takes any lock.** The modules only *document* that the caller should hold the named mutant. Neither the
  driver nor the module enforces this.

Raw IOCTL codes (for reference; LHM uses them directly instead of PawnIOLib):
`DEVICE_TYPE = 41394`, `IOCTL_PIO_LOAD_BINARY = CTL_CODE(41394, 0x821, METHOD_BUFFERED, FILE_ANY_ACCESS)`,
`IOCTL_PIO_EXECUTE_FN = CTL_CODE(41394, 0x841, ...)`, `IOCTL_PIO_VERSION = CTL_CODE(41394, 0x861, ...)`.

---

## 2. Module reference

### 2.1 LpcIO (`MOD/LpcIO.p`) — Super I/O config and runtime port access

`main()`: requires x64 only. It has no vendor check.

Module state: `g_register_port` (0 = not ready), `g_bars[128]`, `g_bars_count`.

| Function | in (u64[]) | out (u64[]) | Errors / notes |
|---|---|---|---|
| `ioctl_select_slot` | `[slot]` (len 1) — 0 ⇒ ports 0x2E/0x2F, 1 ⇒ 0x4E/0x4F | none (0) | **Calls `reset()` first: clears the register port AND the whole BAR list.** Other slot values give `STATUS_INVALID_PARAMETER` (and leave the module not-ready). |
| `ioctl_find_bars` | none (0) | none (0) | `STATUS_DEVICE_NOT_READY` if no slot is selected. `STATUS_NOT_FOUND` if `superio_inb(0x20)` (chip ID high byte) is 0x00 or 0xFF, which means "not in config mode". **The chip must already be in config mode** (you enter it yourself via `ioctl_pio_outb`). Clears and rebuilds the BAR list. Side effect: writes LDN register 0x07 with every value 0x00..0xFE, so **re-select your LDN afterwards**. Busy-waits about 1 ms. |
| `ioctl_pio_inb` | `[port]` (len 1; masked `& 0xFFFF`) | `[byte]` (len 1) | `STATUS_DEVICE_NOT_READY` / `STATUS_ACCESS_DENIED` if the port is not allowed (see below). |
| `ioctl_pio_outb` | `[port, value]` (len 2) | none (0) | Same checks as `pio_inb`. Writes `value` as a byte. |
| `ioctl_superio_inb` | `[reg]` (len 1; `& 0xFF`) | `[byte]` | `outb(regport, reg); inb(regport+1)`. Only check is "slot selected". |
| `ioctl_superio_inw` | `[reg]` | `[word]` | `(inb(reg) << 8) \| inb(reg+1)`, so the result is **big-endian** (hi byte at `reg`). |
| `ioctl_superio_outb` | `[reg, val]` (len 2) | none (0) | `outb(regport, reg); outb(regport+1, val)`. |

Port whitelist (`is_port_allowed`, verbatim):
```pawn
bool:is_port_allowed(port) {
    if (is_port_blacklisted(port))            // 0x0CF8..0x0CFF always denied
        return false;
    if (port == g_register_port || port == g_register_port + 1)
        return true;
    if (port == 0x25C || port == 0x25D)       // ASUS EC fixed ports
        return true;
    // we assume that each BAR is a range of 8 bytes at most
    new port_clamped = port & 0xFFF8;
    ... valid iff port_clamped == g_bars[i] for some i
}
```
BAR discovery (`find_bars`/`check_and_add_bar`) works like this. For every LDN 0..0xFE whose select reads back correctly,
it reads the words at config registers 0x60 and 0x62. It reads them again after 1 ms. A value is accepted only if:
- both reads are equal;
- it is not 0 and not 0xFFFF;
- it is at least 0x100;
- it does not overlap 0xCF8..0xCFF.

If `(val & 7) == 5` (the Fintek quirk), the value is masked with `0xFFF8`. Duplicates are only checked against the last two entries. The list is capped at 128 entries.
**Consequence:** runtime ports `base+0..base+7` of any active LDN become accessible. This covers the ITE EC
index/data at `base+5/+6` and the ITE GPIO block. Anything else (e.g. 0x3F0/0x3F4 ECIO, 0x62/0x66 ACPI EC) is denied
unless some LDN happens to decode it.

Mutex: every ioctl's doc comment says
`@warning You should acquire the "\BaseNamedObjects\Access_ISABUS.HTP.Method" mutant before calling this`
(the same object as Win32 `Global\Access_ISABUS.HTP.Method`).

### 2.2 AMDFamily17 (`MOD/AMDFamily17.p`) — Zen 1..Zen 5 MSR and SMN (this covers family 1Ah)

`main()`: requires x64, an AMD CPU, and **family 0x17..0x1A inclusive**. So a 9950X3D (family 0x1A) loads fine. There is no separate
family-1Ah module. This is the module LHM uses for all of 0x17/0x19/0x1A (`LHM/LibreHardwareMonitorLib/Hardware/Cpu/CpuGroup.cs`
maps `case 0x17: case 0x19: case 0x1A: new Amd17Cpu(...)`).

| Function | in | out | Errors / notes |
|---|---|---|---|
| `ioctl_read_smn` | `[smn_address]` (len 1) | `[value]` (len 1; dword in the low 32 bits) | Checks that PCI 00:00.0 vendor is 0x1022, else `STATUS_NOT_SUPPORTED`. Then `pci_config_write_dword(0,0,0,0x60,addr)` and `pci_config_read_dword(0,0,0,0x64,out)`. **This non-atomic index/data pair is why you need `Access_PCI`.** There is no SMN address whitelist (reads only). |
| `ioctl_read_msr` | `[msr]` (len 1; `& 0xFFFFFFFF`) | `[edx:eax as u64]` | Whitelisted MSRs only, otherwise `STATUS_ACCESS_DENIED`. Runs on the **current CPU**, so pin thread affinity for per-core MSRs. |
| `ioctl_write_msr` | `[msr, value]` (len 2) | none | Write whitelist only. |

Mutex: `ioctl_read_smn` is documented with
`@warning You should acquire the "\BaseNamedObjects\Access_PCI" mutant before calling this`.

MSR read whitelist (exact):
- 0x8B PATCH_LEVEL; 0x179/0x17A/0x17B MCG_CAP/STATUS/CTL;
- 0xC00000E7/E8 MPERF/APERF_RO;
- 0xC0010000 EVNTSEL0, 0xC0010004 PERFCTR0, 0xC0010015 HWCR;
- 0xC0010061 PSTATE_CURRENT_LIMIT, 0xC0010063 PSTATE_STATUS, 0xC0010064..0xC001006B PSTATE_0..7, 0xC0010071 COFVID_STATUS;
- 0xC0010292 PMGT_MISC, 0xC0010293 HW_PSTATE_STATUS, 0xC0010296 CSTATE_CONFIG;
- 0xC0010299 PWR_UNIT, 0xC001029A CORE_ENERGY_STAT, 0xC001029B PKG_ENERGY_STAT;
- 0xC00102B0..B4 CPPC_*;
- 0xC0011020/21/22/2B LS/IC/DC/LS2_CFG;
- SMCA banks 0xC0002000..0xC00023FF, limited to banks `< MCG_CAP[7:0]` and register offsets {0,1,2,3,4,5,6,8,9,0xA,0xE,0xF}.

MSR write whitelist: EVNTSEL0, PERFCTR0, HWCR, PSTATE_0..7, PMGT_MISC, CSTATE_CONFIG, CPPC_ENABLE/REQ/STATUS, LS/IC/DC/LS2_CFG.

Temperatures are **not** a dedicated ioctl. They come from `ioctl_read_smn` on the THM registers (see §3.2).

### 2.3 IsaBridgeEC (`MOD/IsaBridgeEC.p`) — the Gigabyte "ISA-bridge MMIO" trick

What it does:
1. It reads the ITE Super I/O config to find the physical address of the ITE chips' shared-RAM (SMFI) window.
2. It reprograms the chipset LPC/ISA bridge so that this physical range is decoded to the LPC bus.
   On AMD this is PCI 00:14.3 regs 0x48/0x60/0x6C. On Intel it is 00:1F.0 regs 0xD8/0x98.
3. It maps the range and offers byte/word/dword/qword access.

`main()`: requires x64 and an AMD or Intel CPU. Note that Pawn `switch` has no fall-through, so `g_is_intel` is set correctly.
`unload()`: restores the bridge config if the module changed it, and unmaps. This runs automatically on handle close.

| Function | in | out | Notes |
|---|---|---|---|
| `ioctl_find_superio_mmio` | none (0) | len **6**: `[0]=slot0 base, [1]=slot0 size, [2]=slot0 chipid, [3]=slot1 base, [4]=slot1 size, [5]=slot1 chipid` | Always returns `STATUS_SUCCESS`. base/size are 0 if not found. It **touches the Super I/O config ports itself** (see below), so hold the ISA mutex. Each call first restores the bridge config if needed and unmaps any previous mapping. |
| `ioctl_map_superio_mmio` | none | none | Maps both found ranges (`io_space_map`). Returns `STATUS_INSUFFICIENT_RESOURCES` on failure. |
| `ioctl_unmap_superio_mmio` | none | none | Always succeeds. |
| `ioctl_access_superio_mmio` | len **5**: `[slot (0=2E,1=4E), offset, access_size (1/2/4/8), access_type, value]` | len **1**: `[old/read value]` | `access_type`: 0=Read, 1=Write, 2=ReadWrite (masked RMW, skips the write if unchanged), 3=ReadWriteAlways. Requires `0 <= offset` and `offset+size <= mapped size`. RMW is not allowed with size 8. **RMW `value` is a 64-bit mask:** `new = (old & (value >> 32)) \| (value & 0xFFFFFFFF)`, i.e. high dword = keep-mask and low dword = OR-bits. Fails with `STATUS_INVALID_PARAMETER` if that slot is not mapped. |
| `ioctl_iomem_mmio_get_org_state` | none | len 1: MMIOState | Snapshots the bridge config on first call (`amd_ensure_config_saved`) and classifies it. |
| `ioctl_iomem_mmio_get_cur_state` | none | len 1: MMIOState | |
| `ioctl_iomem_mmio_set_state` | len 1: MMIOState | none | `-1` (Original) restores the snapshot. `0` = Disabled, `1` = Enabled2E, `2` = Enabled4E. Enabled2E/4E need the matching base to have been found, otherwise `STATUS_INVALID_PARAMETER`. |

All three `*_state` ioctls first call `test_support()`. It returns `STATUS_NOT_SUPPORTED` unless `find_superio_mmio` found at
least one base, and the bridge at 00:14.3 (AMD) or 00:1F.0 (Intel) has the right vendor (0x1022 / 0x8086) and class 0x060100.

MMIOState enum (module): `MMIO_Original = -1, MMIO_Disabled = 0, MMIO_Enabled2E = 1, MMIO_Enabled4E = 2`.
On the wire, -1 is `0xFFFF_FFFF_FFFF_FFFF`. LHM's C# enum adds `Unknown = -999` and `EnabledBoth = 3`. The 0.2.12 module never returns 3.

Base-address discovery (verbatim, the parts relevant to AM5 Gigabyte boards):
```pawn
superio_enter(ioreg) {                 // ITE enter key
    io_out_byte(ioreg, 0x87);
    io_out_byte(ioreg, 0x01);
    io_out_byte(ioreg, 0x55);
    io_out_byte(ioreg, ioreg == REG_4E ? 0xaa : 0x55);
}
superio_exit(ioreg) { io_out_byte(ioreg, 0x02); io_out_byte(ioreg + 1, 0x02); }

find_superio_mmio_2e(&base, &size, &chipid) {
    superio_enter(REG_2E);
    new id = superio_inw(REG_2E, SIO_CHIP_ID);
    chipid = id;
    if (id == IT8688E_DEVID || id == IT8689E_DEVID || id == IT8696E_DEVID || id == IT8698E_DEVID) {
        new b = superio_inb(REG_2E, 0x24);
        if ((b & 0x20) != 0) {
            size = 0x2000;
            base = (((b | 0xF0) << 24) | (b >> 6 << 20));
        }
    }
    superio_exit(REG_2E);              // NOTE: exits 2E config mode
}

find_superio_mmio_4e(&base, &size, &chipid) {
    new id = superio_inw(REG_4E, SIO_CHIP_ID);
    if (id == 0xFFFF) {                // only enters if not already in config mode
        superio_enter(REG_4E);
        id = superio_inw(REG_4E, SIO_CHIP_ID);
    }
    chipid = id;
    if (id == IT8790E_DEVID || id == IT8792E_DEVID) {           // 0x8790, 0x8733
        superio_outb(REG_4E, SIO_LDN, 0x0F);
        new b1 = superio_inb(REG_4E, 0xF5);
        new b2 = superio_inb(REG_4E, 0xF6);
        size = 0x2000;
        base = (((b2 << 4) | (b1 >> 4)) << 12) | 0xFF000000;
    } else if (id == IT87952E_DEVID) {                           // 0x8695
        superio_outb(REG_4E, SIO_LDN, 0x0F);
        new b1 = superio_inb(REG_4E, 0xF5);
        new b2 = superio_inb(REG_4E, 0xF6);
        new b3 = superio_inb(REG_4E, 0xFC);
        size = 0x2000;
        base = (b3 << 24) | (((b2 << 4) | (b1 >> 4)) << 12) | 0xF0000000;
    }
    // NOTE: never exits 4E config mode; leaves LDN 0x0F selected
}
```
The whole scan runs twice, 1 ms apart. A base counts as found only if both passes agree.

AMD bridge programming (PCI **00:14.3**). Registers: `0x48` IoMemPortDecodeEnable, `0x60` PCIMemoryStartAddressForLpc, `0x6C` ROMAddressRange2.
- Enable (any slot): keeps every bit of 0x48 and sets bit 5 (`DecodeEnableBit = 0x20`).
- Slot 0: `start = (base >> 16) & 0xFF00`.
- Slot 1: `start = (base >> 16) & 0xFFFF`.
- `0x60 := ((start+1) << 16) | start`.
- `0x6C := 0xFFFFFF00` for slot 0, or `0xFFFF0000 | (start+1)` for slot 1.
- Disabled: clears bit 5 of 0x48 and keeps 0x60 and 0x6C.

The original values are saved once per handle and restored on `set_state(-1)` or unload.

Mutex: the IsaBridgeEC source documents **no** mutex requirement. In practice it bit-bangs 0x2E/0x2F/0x4E/0x4F (needs
`Access_ISABUS.HTP.Method`) and does PCI config RMW on 00:14.3. LHM only holds the ISA mutex around it (see §3.3).

---

## 3. How LibreHardwareMonitor uses these

### 3.1 Module loading and mutexes

Where the modules come from:
- All modules are **embedded resources** in `LibreHardwareMonitorLib.dll`.
- `LHM/LibreHardwareMonitorLib/LibreHardwareMonitorLib.csproj` has `<EmbeddedResource Include="Resources\PawnIo\LpcIO.bin" />`, and likewise for `AMDFamily17.bin`, `IsaBridgeEC.bin`, `RyzenSMU.bin`, etc.
- Resource names follow the pattern `LibreHardwareMonitor.Resources.PawnIo.<File>.bin`, for example:
  - `LpcPort.ModuleResourceName = "LibreHardwareMonitor.Resources.PawnIo.LpcIO.bin"` (`LHM/LibreHardwareMonitorLib/KernelDriver/PawnIo/LpcPort.cs`);
  - `"...Resources.PawnIo.AMDFamily17.bin"` (`.../PawnIo/AmdFamily17.cs`);
  - `"...Resources.PawnIo.IsaBridgeEC.bin"` (`.../PawnIo/IsaBridgeEc.cs`).

How loading works:
- `PawnIo.LoadModuleFromResource` (`.../PawnIo/PawnIo.cs`) opens `\\?\GLOBALROOT\Device\PawnIO` and sends `IOCTL_PIO_LOAD_BINARY` with the blob.
- It returns a wrapper with a null handle on failure. **`Execute()` then silently returns zero-filled arrays.**
- Each C# wrapper instance owns its own handle and module instance.

PawnIO detection:
- LHM reads `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO` → `DisplayVersion`.
- `HardwareDriver.TryOpen()` test-loads LpcIO.bin.
- The PawnIO backend is selected via `HardwareDriver.Kind = HardwareDriverKind.PawnIo`. The default enum value is `Hawk`, another driver (`LHM/LibreHardwareMonitorLib/KernelDriver/HardwareDriver.cs`).

Two execute helpers:
- `Execute(name, long[] in, int outLen)` ignores failures (returns zeros).
- `ExecuteHr(...)` returns the HRESULT and the count of u64s written.
- **Consequence:** `AmdFamily17.TryReadSmn` uses `Execute` inside `try/catch`, so it returns `true` with value 0 even if the ioctl failed. Do not copy this pattern.

Mutexes (`LHM/LibreHardwareMonitorLib/Hardware/Mutexes.cs`, verbatim names):
```csharp
_isaBusMutex = CreateOrOpenExistingMutex("Global\\Access_ISABUS.HTP.Method");
_pciBusMutex = CreateOrOpenExistingMutex("Global\\Access_PCI");
_ecMutex     = CreateOrOpenExistingMutex("Global\\Access_EC");
_razerMutex  = CreateOrOpenExistingMutex("Global\\RazerReadWriteGuardMutex");
_usbSensors  = CreateOrOpenExistingMutex("Global\\Access_USB_Sensors");
```
How the mutexes behave:
- Each is created with a DACL granting Everyone `MutexRights.FullControl`, `initiallyOwned=false`. If creation throws
  `UnauthorizedAccessException`, LHM falls back to `Mutex.OpenExisting(name)`.
- `WaitMutex` returns `true` if the mutex is null, i.e. it proceeds **unlocked**. It also treats `AbandonedMutexException` as acquired.
- `Mutexes.Open()` runs once per process when the first `Computer` session opens (Windows 8+).

Timeouts used:

| Call | Timeout |
|---|---|
| `LpcIO` detection | `WaitIsaBus(100)` |
| `IT87XX.Update` | `WaitIsaBus(10)` |
| `IT87XX.SetControl` | `WaitIsaBus(10)` |
| `Amd17Cpu` SMN block | `WaitPciBus(10)` |

If a wait fails, that cycle's work is skipped.

### 3.2 Zen Tctl/Tdie/Tccd on family 1Ah (`LHM/LibreHardwareMonitorLib/Hardware/Cpu/Amd17Cpu.cs`)

Constants:
```csharp
private const uint F17H_M01H_SVI = 0x0005A000;
private const uint F17H_M01H_THM_TCON_CUR_TMP = 0x00059800;
private const uint F17H_M70H_CCD1_TEMP = 0x00059954;
private const uint F17H_M61H_CCD1_TEMP = 0x00059b08;
private const uint F1AH_M00H_CCD1_TEMP = 0x000599F0; // 0x59800 + 0x1F0 (k10temp Turin / Shimada Peak)
private const uint F17H_CCD_TEMP_VALID = 0x800;
private const uint F17H_TEMP_RANGE_SEL_MASK = 0x80000;
private const uint F17H_TEMP_TJ_SEL_MASK = 0x30000;
```
Call sequence on every `Update()` (simplified, the semantics are verbatim):
1. `ioctl_read_msr(0xC0010299)` (PWR_UNIT) and `ioctl_read_msr(0xC001029B)` (PKG_ENERGY), with thread affinity pinned to core 0's first thread. These are used for package power, not temperature.
2. `if (Mutexes.WaitPciBus(10)) { ... Mutexes.ReleasePciBus(); }` wraps **all** SMN reads:
   - `ioctl_read_smn(0x00059800)` gives Tctl:
     ```csharp
     bool tempOffsetFlag = (temperature & F17H_TEMP_RANGE_SEL_MASK) != 0 || (temperature & F17H_TEMP_TJ_SEL_MASK) == F17H_TEMP_TJ_SEL_MASK;
     temperature = (temperature >> 21) * 125;          // millidegrees
     float t = temperature * 0.001f;
     if (tempOffsetFlag) t += -49.0f;
     ```
     LHM applies a further name-based offset only to 1600X/1700X/1800X (-20), TR 19xx/29xx (-27) and 2700X (-10). For a 9950X3D
     the offset is 0, so LHM publishes a single sensor, **"Core (Tctl/Tdie)"** = `t`.
   - SVI telemetry: `ioctl_read_smn(0x5A008)`, then for model 0x44 (Zen 5 desktop) `0x5A010` (plane0) and `0x5A00C` (plane1). These are used for voltage and current only.
   - Per-CCD: for `cpuId.Model is 0x61 or 0x44` (Raphael / **Granite Ridge**): base `0x00059b08`, 8 slots, stride 4:
     ```csharp
     if (!_cpu._amdFamily17.TryReadSmn(ccdBase + i * 0x4, out uint ccdRawTemp)) continue;
     bool ccdPresent = isZen5Turin ? (ccdRawTemp & F17H_CCD_TEMP_VALID) != 0 : (ccdRawTemp & 0xFFF) > 0;
     ccdRawTemp &= 0xFFF;
     float ccdTemp = ((ccdRawTemp * 125) - 305000) * 0.001f;   // = raw*0.125 - 305 °C
     if (ccdPresent && ccdTemp < 125) { /* "CCD{i+1} (Tdie)" */ }
     ```
     With more than one CCD active, LHM adds "CCDs Max (Tdie)" and "CCDs Average (Tdie)".
     `isZen5Turin = Family == 0x1A && Model <= 0x2F` (server/TR). That path uses `0x599F0`, 16 slots, and the bit-11 valid flag. **It does not apply to desktop 9000-series.**

For your 9950X3D: Tctl = `read_smn(0x59800)`; CCD1 = `read_smn(0x59B08)`; CCD2 = `read_smn(0x59B0C)`. Hold `Global\Access_PCI` across the reads.

### 3.3 Super I/O inb/outb (`LHM/.../KernelDriver/PawnIo/LpcPort.cs`, `LHM/.../Hardware/Motherboard/Lpc/LpcIO.cs`, `LpcPort.cs`, `IT87XX.cs`, `KernelDriver/RawSuperIoRegister.cs`)

Wrapper mapping (PawnIo `LpcPort`):

| C# | ioctl | in | out |
|---|---|---|---|
| `SelectSlot(slot)` | `ioctl_select_slot` | `[slot]` | 0 |
| `FindBars()` | `ioctl_find_bars` | `[]` | 0 |
| `TryReadPort(port)` | `ioctl_pio_inb` | `[port]` | 1 (checks HRESULT==0 && count==1) |
| `TryWritePort(port,v)` | `ioctl_pio_outb` | `[port, v]` | 0 |
| `ReadByte(reg)` | `ioctl_superio_inb` | `[reg]` | 1 |
| `ReadWord(reg)` | `ioctl_superio_inw` | `[reg]` | 1 |
| `WriteByte(reg,v)` | `ioctl_superio_outb` | `[reg, v]` | 0 |
| `SelectLogicalDevice(ldn)` | `ioctl_superio_outb` | `[0x07, ldn]` | 0 |

Config-mode enter/exit is done by the client with `pio_outb` to the register port. This is allowed because the port equals `g_register_port`:
```csharp
case SuperIoConfigurationMode.IteLegacy:   // enter
    WritePort(_registerPort, 0x87);
    WritePort(_registerPort, 0x01);
    WritePort(_registerPort, 0x55);
    WritePort(_registerPort, _registerPort == 0x4E ? (byte)0xAA : (byte)0x55);
...
case SuperIoConfigurationMode.IteLegacy:   // exit
    // Do not exit config mode for the secondary SuperIO.
    if (_registerPort != 0x4E) { WritePort(_registerPort, 0x02); WritePort(_valuePort, 0x02); }
```
(The Winbond/Nuvoton/Fintek enter key is `0x87, 0x87` and the exit is `0xAA`. The SMSC enter key is `0x55` and the exit is `0xAA`.)

Detection sequence for ITE, as used on Gigabyte boards. All steps run under `WaitIsaBus(100)` in the `LpcIO` constructor, for slots 0x2E then 0x4E:
1. A new LpcIO module handle; `ioctl_select_slot(0|1)`.
2. Winbond probe: `pio_outb(reg,0x87)` ×2, then `superio_inb(0x20)` and `superio_inb(0x21)`. An ITE chip will not match.
3. ITE probe: for 0x4E, LHM first tries `superio_inw(0x20)` **without** entering. If the result is not 0xFFFF the chip is already in config mode and LHM does not re-enter. The comment says re-entering an IT8792 makes it report 0x8883. Otherwise LHM sends the ITE enter key and reads `superio_inw(0x20)`.
4. If the chip is known (0x8696 → IT8696E, 0x8695 → IT87952E, 0x8733 → IT8792E, ...):
   - `ioctl_find_bars`;
   - `superio_outb(0x07, 0x04)` (EC LDN);
   - `superio_inw(0x60)` ×2, 1 ms apart, to get the EC base;
   - `superio_inb(0x22)` (version);
   - `superio_outb(0x07, 0x07)` (GPIO LDN) and `superio_inw(0x62)` ×2 to get the GPIO base;
   - `FindGigabyteEC(...)` (§3.4);
   - ITE exit (skipped for 0x4E).
   
   The base is valid only if both reads agree, `>= 0x100` and `(addr & 0xF007) == 0`.
5. The module handle is **kept open** inside the `IT87XX` object, so the BAR whitelist persists for runtime access.

Runtime register access (ITE EC, `SuperIoRuntimeKind.IndexedIo`, index = base+5, data = base+6). Every `IT87XX.Update()` / `SetControl()` runs under `WaitIsaBus(10)`:
```csharp
private byte ReadIndexedRegister(byte register) {
    WritePort(_registration.RuntimeIndexPort, register);   // ioctl_pio_outb(base+5, reg)
    return ReadPort(_registration.RuntimeDataPort);        // ioctl_pio_inb(base+6)
}
private void WriteIndexedRegister(byte register, byte value) {
    WritePort(_registration.RuntimeIndexPort, register);
    WritePort(_registration.RuntimeDataPort, value);
    if (_registration.ValidateSelectedRegister) ReadPort(_registration.RuntimeIndexPort);
}
// read is considered valid iff (!Validate || inb(base+5) == register); Validate = chip != IT8688E
```
ITE GPIO uses `DirectIo`: `pio_inb/outb(gpioBase + reg)`.

### 3.4 Gigabyte controller via ISA-bridge MMIO (`LHM/.../Hardware/Motherboard/Lpc/IsaBridgeGigabyteController.cs`, `LpcIO.cs` `FindGigabyteEC`/`FindGigabyteEcUsingSmfi`, `KernelDriver/PawnIo/IsaBridgeEc.cs`)

When it is used:
- Manufacturer is Gigabyte, AND port is **0x4E**, AND chip ∈ {IT8790E, IT8792E, IT87952E}.
- `FindGigabyteEcUsingSmfi` then:
  - selects LDN 0x0F (SMFI);
  - reads reg 0x30 twice, 1 ms apart. If the two reads differ or the value is 0, it gives up.
  - With PawnIO, `CreateGigabyteIteController()` returns `null`, so it goes straight to `IsaBridgeGigabyteController.TryCreate`.
- Fallback when that returns null: if the chip is IT8792E on AMD, LHM tries `EcioPortGigabyteController`. This path uses ports 0x3F4/0x3F0 through LpcIO `pio_*` (cmd 0xB0 = read, 0xB1 = write; IBF/OBF polling with a 1 s timeout). It only works if those ports fall inside a discovered BAR. It does not apply to IT87952E.

All of this runs **inside** the ISA mutex. The 0x4E chip is in config mode at this point.

Wrapper → ioctl mapping (`PawnIo/IsaBridgeEc.cs`):

| C# | ioctl | in | out |
|---|---|---|---|
| `FindSuperIoMMIO` | `ioctl_find_superio_mmio` | `[]` | 6 → (base,size,chipid)×2; success iff any base ≠ 0 |
| `Map` / `Unmap` | `ioctl_map_superio_mmio` / `ioctl_unmap_superio_mmio` | `[]` | 0 |
| `ReadMmio(idx,off,size)` | `ioctl_access_superio_mmio` | `[idx, off, size, 0, 0]` | 1 |
| `WriteMmio(idx,off,size,v)` | `ioctl_access_superio_mmio` | `[idx, off, size, 1, v]` | 1 |
| `GetOriginalState` | `ioctl_iomem_mmio_get_org_state` | `[]` | 1 |
| `TryGetCurrentState` | `ioctl_iomem_mmio_get_cur_state` | `[]` | 1 |
| `TrySetState(s)` | `ioctl_iomem_mmio_set_state` | `[s]` | 0 |

Constants: `ControllerFanControlArea = 0x900`, `ControllerEnableRegister = 0x47`, giving **MMIO offset 0x947 in slot 1 (4E)**.

`TryCreate` sequence:
```
find_superio_mmio()                          -> use secondMmio (Index = 1)
get_org_state()                              -> originalState (also snapshots bridge config)
EnterMmio: map(); if originalState not in {Enabled4E, EnabledBoth}: set_state(2 /*Enabled4E*/) (unmap on failure)
access_superio_mmio([1, 0x947, 1, 0 /*read*/, 0]) -> if fails or == 0xFF: Close() and give up
ExitMmio: set_state(-1 /*Original*/); unmap()
```
`Enable(bool enabled)` is called with `false` from `IT87XX.SetControl` **under the ISA mutex**, before the PWM registers are written:
```
EnterMmio: map(); set_state(2)
if first time: v = access([1,0x947,1,0,0]); _restoreEnabled ??= (v != 0); _enabled = (v != 0)
if _enabled != enabled: access([1,0x947,1,1,(byte)enabled]); Thread.Sleep(500); _enabled = enabled
finally ExitMmio: set_state(-1); unmap()
```
`Restore()` runs when all fans are returned to auto, or on `Dispose`. It calls `Enable(_restoreEnabled)`. `Dispose` then closes the handle, which triggers the module's `unload()` and restores the bridge config again.

The reason for the trick is that Gigabyte's custom firmware on the second ITE EC (the IT87952E on 4E) runs its own fan
controller. That controller overrides IT87 PWM writes. Writing 0 to byte 0x947 of its SMFI-mapped RAM disables it, so the regular IT87 registers stick.

---

## 4. Practical implications for fanctl (Rust)

- Hold `Global\Access_ISABUS.HTP.Method` around **every** LpcIO or IsaBridgeEC sequence: enter, BAR scan, index/data pair, exit. Hold `Global\Access_PCI` around each `ioctl_read_smn`.
  - Create them like LHM: `CreateMutexW` with an Everyone-full-control DACL, falling back to `OpenMutexW` on access denied.
  - Treat `WAIT_ABANDONED` as acquired.
  - Other tools use the same names: HWiNFO, SIV, Gigabyte apps (unconfirmed list; the names are the de facto convention).
- Keep **one PawnIO handle per Super I/O slot** for LpcIO. Calling `ioctl_select_slot` again wipes the BAR whitelist, so you would need `find_bars` again with the chip in config mode.
- `ioctl_find_bars` must be called **after** the enter key, and before any runtime-port `pio_inb/outb`. Re-select your LDN after it.
- For 0x4E (IT87952E), follow LHM: probe chip ID without entering first, and **don't send the exit sequence**. IsaBridgeEC itself also leaves 4E in config mode. IsaBridgeEC **does exit 0x2E config mode**, so do not call `ioctl_find_superio_mmio` in the middle of a 2E config session.
- Use `ExecuteHr`-style error handling, i.e. check the HRESULT. Do not treat zero-filled output as data.
- Expected error mapping, assuming standard `RtlNtStatusToDosError` (not tested here):

  | NTSTATUS | HRESULT |
  |---|---|
  | `STATUS_ACCESS_DENIED` | `0x80070005` |
  | `STATUS_INVALID_PARAMETER` | `0x80070057` |
  | `STATUS_NOT_SUPPORTED` | `0x80070032` |
  | `STATUS_DEVICE_NOT_READY` | `0x80070015` |
  | `STATUS_NOT_FOUND` | `0x80070490` |

---

## 5. Not confirmed / open items

1. **Super I/O chips on the B850 AORUS ELITE WIFI7.** LHM master has no `B850 AORUS ELITE WIFI7` model entry, so it gets
   generic handling. The sibling `X870_AORUS_ELITE_WIFI7` is annotated `// ITE IT8696E` (2E) and `// ITE IT87952E` (4E) in
   `LHM/LibreHardwareMonitorLib/Hardware/Motherboard/SuperIOHardware.cs`. The B850 board very likely uses the same pair, but
   verify on hardware by reading `superio_inw(0x20)` on both slots.
2. **CPUID model of the 9950X3D.** The LHM code path assumes Granite Ridge = family 0x1A, **model 0x44** (comment: "Desktop
   Granite Ridge is 0x40-0x4F (0x44 above)"). LHM checks `Model is 0x61 or 0x44` exactly. If your part reports another
   model in 0x40–0x4F, LHM would not read CCD temps or SVI plane offsets the same way. Verify with CPUID.
3. Whether the SMFI LDN (0x0F) reg 0x30 is non-zero on this board, and whether offset 0x947 reads something other than 0xFF.
   Both are needed for the ISA-bridge path. Hardware test required.
4. Whether the ECIO ports 0x3F0/0x3F4 are inside any LpcIO-discovered BAR. This is irrelevant if the chip is IT87952E, since LHM only uses ECIO for IT8792E.
5. IsaBridgeEC does PCI config RMW on 00:14.3 without `Access_PCI`. LHM does not take the PCI mutex there either. Whether other tools
   contend on those registers is unknown.
6. Driver-level serialization: I did not verify whether the PawnIO driver serializes concurrent `execute` calls on the same
   handle or across handles. Assume it does not, and serialize per handle in your code.
7. The NTSTATUS→HRESULT values in §4 are derived from the standard Windows mapping, not observed.
8. The PawnIOLib source fetched from GitHub HEAD reports `pawnio_version` = 2.0.0 (hard-coded). The installed lib is from
   the PawnIO 2.2.0 installer. Its header matches the API above, but the DLL itself was not inspected.
