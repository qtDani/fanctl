# Fanctl

Fan curves and RGB lighting for Windows, in a small native app.

- **Light:** about 2 MB for the tray icon. The window is a short-lived process with software rendering, so there's no browser engine and no GPU use.
- **Simple setup:** a guided setup spins each fan output in turn so you can name it. Fans with the same name become one group.
- **Automatic sensors:** the AIO follows the CPU, the graphics card follows the GPU, and case fans follow whichever is hotter.
- **Researched presets:** Quiet, Balanced and Performance, with heavy smoothing for the temperature spikes of Ryzen X3D CPUs, and zero-RPM GPU fans at idle.
- **Safe:** fan control runs in a Windows service. If the service stops, crashes or the PC goes to sleep, every fan goes back to the BIOS and graphics-driver curves.
- **Lighting:** colours and themes for the motherboard ARGB headers and the graphics card, from [Duce](https://github.com/qtDani/Duce).
- **Taskbar and overlay:** CPU and GPU temperatures can sit next to the tray icons as small badges, on the taskbars you pick, and/or in an always-on-top overlay you can drag anywhere and pin. A quick panel gives one-click manual control.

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
| Motherboard fans | Gigabyte boards with an **ITE IT8696E** or **IT87952E** Super I/O, such as recent AM5 B850/X870 boards. |
| CPU temperature | AMD Ryzen (Zen 2 and newer): Tctl and per-CCD temperatures. |
| Graphics card fans | NVIDIA, through NVML (the driver's own API). |
| Lighting | Gigabyte ITE USB RGB controllers (motherboard ARGB headers) and ASUS NVIDIA cards. |

Any normal 3- or 4-pin fan on a motherboard header works, including through splitters, hubs or daisy chains. Kits that bring their own USB controller (Lian Li L-Connect, Corsair iCUE LINK, NZXT) aren't supported.

On other motherboards (for example ASUS or MSI, which use Nuvoton chips), Fanctl still controls NVIDIA graphics-card fans and shows temperatures. Pull requests that add more chips are welcome.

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
