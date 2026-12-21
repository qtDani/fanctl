# Fanctl

Fan curves and RGB lighting for Windows, in a small native app.

- **Light:** about 2 MB for the tray icon. The window is a short-lived process with software rendering, so there's no browser engine and no GPU use.
- **Simple setup:** a guided setup spins each fan output in turn so you can name it. Fans with the same name become one group.
- **Automatic sensors:** the AIO follows the CPU, the graphics card follows the GPU, and case fans follow whichever is hotter.
- **Researched presets:** Quiet, Balanced and Performance, with heavy smoothing for the temperature spikes of Ryzen X3D CPUs, and zero-RPM GPU fans at idle.
- **Safe:** fan control runs in a Windows service. If the service stops, crashes or the PC goes to sleep, every fan goes back to the BIOS and graphics-driver curves.
- **Lighting:** colours and themes for the motherboard ARGB headers and the graphics card, from [Duce](https://github.com/qtDani/Duce).
- **Dashboard:** every part on one page: CPU, graphics card, memory, SSDs and hard drives, network, motherboard sensors and fans, each with the last 5 minutes as a graph. Temperatures are orange, usage is in your accent color.
- **Taskbar and overlay:** CPU and GPU temperatures can sit next to the tray icons as small badges, on the taskbars you pick. An always-on-top overlay can show any of the dashboard's readings (usage, clocks, power, memory, disk, network, motherboard sensors, fan speeds), as numbers or 5-minute graphs, in a row or a column; drag it anywhere and pin it. A quick panel gives one-click manual control.

## Download

Get `fanctl-<version>-setup.exe` from [Releases](https://github.com/qtDani/fanctl/releases).

The installer:
- installs Fanctl to Program Files;
- registers the `fanctl` service;
- installs [PawnIO](https://pawnio.eu) if it is missing. PawnIO is the signed driver Fanctl uses to reach the motherboard fan chip.

The installer isn't code-signed yet, so Windows SmartScreen may ask you to confirm (**More info → Run anyway**).

## Supported hardware

| Part | Support |
|---|---|
| Motherboard fans | Gigabyte boards with an **ITE IT8696E** (plus **IT87952E**) Super I/O, such as recent AM5 B850/X870 boards. |
| CPU temperature | AMD Ryzen (Zen 2 and newer): Tctl and per-CCD temperatures. |
| Graphics card | NVIDIA, through NVML (the driver's own API): fans, temperature, usage and VRAM. |
| Lighting | Gigabyte ITE USB RGB controllers (**IT5711**, **IT8297**, **IT5702**) on the motherboard, and ASUS NVIDIA cards with the ENE lighting chip. |

Settings → Hardware in the app shows what Fanctl found on your PC.

### Buying new parts

**Fans**
- ✅ Any 3-pin or 4-pin fan plugged into a motherboard fan header (CPU_FAN, SYS_FAN, pump), also through splitters, daisy chains and hubs that take their speed from the motherboard. 4-pin (PWM) fans give the finest control.
- ✅ AIO coolers whose pump and fans plug into motherboard headers.
- ❌ Fans and AIOs run by their own USB controller and app, such as Lian Li L-Connect, Corsair iCUE and iCUE LINK, or NZXT CAM.

**Lighting**
- ✅ Anything on the motherboard's lighting headers: 5V 3-pin addressable (ARGB) and 12V 4-pin RGB fans and strips, also through splitters and daisy chains. Needs a Gigabyte board with one of the ITE RGB controllers above.
- ✅ ASUS NVIDIA graphics cards with the ENE lighting chip, such as ROG Astral, ROG Strix and TUF.
- ❌ Lighting run by its own USB controller (Lian Li, Corsair, NZXT), RAM lighting, and other graphics card brands.

**Main parts**
- ✅ Motherboard: Gigabyte with the ITE IT8696E fan chip. ❌ ASUS, MSI and ASRock boards use Nuvoton chips, not supported yet: their fans stay on the BIOS curve, while graphics card fans and temperatures still work.
- ✅ CPU: AMD Ryzen, Zen 2 and newer. ❌ Intel CPUs (no CPU temperature yet).
- ✅ Graphics card: NVIDIA. ❌ AMD Radeon and Intel Arc.

Pull requests that add more chips are welcome.

### Where the readings come from

- **CPU temperature:** the CPU's own thermal registers (AMD SMN), read through the signed PawnIO driver. The same registers LibreHardwareMonitor and HWiNFO read.
- **Motherboard temperatures and fan speeds:** the ITE fan chip, through PawnIO, with LibreHardwareMonitor's register map.
- **CPU power:** the CPU's own energy counter (AMD RAPL), through PawnIO, as HWiNFO's "CPU Package Power".
- **Graphics card temperature, fans, usage, clock, power and VRAM:** NVIDIA's NVML, the driver's own API (the one nvidia-smi uses).
- **CPU usage and clock:** Windows' `% Processor Utility` and `% Processor Performance` counters, the numbers Task Manager shows as Utilization and Speed.
- **RAM:** Windows' memory status (installed minus available), as in Task Manager. The module type, speed and size come from the BIOS's SMBIOS tables.
- **SSDs and hard drives:** Windows' storage driver: the drive's own temperature sensor and, for NVMe drives, its SMART/Health log (wear, data written, hours); activity and speeds from the disk performance counters Task Manager uses; used space from the volumes.
- **Network:** Windows' adapter counters (bytes in and out), summed over the wired and Wi-Fi adapters.

## Build

You need Rust 1.88 or newer (edition 2024) and Windows 10/11 x64.

```powershell
cargo build --release
# installer (needs Inno Setup 6: winget install JRSoftware.InnoSetup)
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

| Crate | What it does | License |
|---|---|---|
| `fanctl-core` | config, curves, response shaping, IPC types | MPL-2.0 |
| `fanctl-hw` | PawnIO, ITE Super I/O, AMD temperatures, NVML | MPL-2.0 |
| `fanctl-service` | the privileged Windows service | MPL-2.0 |
| `fanctl-rgb` | lighting code from Duce | GPL-2.0-or-later |
| `fanctl-ui` | `fanctl.exe`: window, tray, quick panel (egui) | GPL-3.0-or-later |

The configuration lives in `C:\ProgramData\fanctl\config.toml`. Per-user settings live in `%APPDATA%\fanctl\settings.txt`.

## Credits

- [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) (GPL-2.0-or-later): the protocols of the Gigabyte and ASUS lighting controllers come from its work, through Duce.
- [PawnIO](https://github.com/namazso/PawnIO) and its [signed modules](https://github.com/namazso/PawnIO.Modules) (LGPL-2.1) provide hardware access.
- The register layouts for the ITE chips and AMD temperatures are adapted from [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) (MPL-2.0).
- [egui](https://github.com/emilk/egui) draws the UI, with a vendored `egui_software_backend` (MIT/Apache-2.0).

Fanctl is not affiliated with Gigabyte, ASUS, NVIDIA or OpenRGB.
