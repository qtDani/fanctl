# Hardware findings (measured on the target PC)

Measured 2026-12-15, Gigabyte B850 AORUS ELITE WIFI7, BIOS F7b, Ryzen 9 9950X3D. All measurements were read-only.

## CPU
- CPUID: family 0x1A, model 0x44 (Granite Ridge). The per-CCD registers at 0x59B08 and up work.
- At idle: Tctl was about 57–58 °C. The two CCDs read 36–58 °C and swing ±15 °C from one second to the next.

## Super I/O
- **0x2E:** IT8696E, chip ID 0x8696, version 0. Environment controller base **0xA40**, bank bits are 0.
- **0x4E:** no chip (ID reads 0xFFFF). That means no IT87952E, and no Gigabyte H2RAM firmware fan controller is involved
  (in LHM that only applies to the secondary chip). All 6 headers are on the IT8696E.
- Register 0x13 (fan main control) = 0x77. Register 0x14 = 0xC7.

## Channels (BIOS Smart Fan in control, all auto)
| ch | RPM at idle | PWM_CTRL | Auto temperature source (bits 3–5) | Start duty |
|---|---|---|---|---|
| 0 | ~1030 | 0xD0 | 2 (CPU) | 38 |
| 1 | ~276 | 0xC0 | 0 | 47 |
| 2 | ~269 | 0xC0 | 0 | 47 |
| 3 | 0 | 0xC0 | 0 | 47 |
| 4 | 0 | 0xD0 | 2 (CPU) | 38 |
| 5 | 0 | 0xC0 | 0 | 47 |

## Temperatures (registers 0x29 + i)
| idx | °C at idle | Likely meaning (unconfirmed) |
|---|---|---|
| 0 | 25 | System 1 / ambient |
| 1 | 39 | PCH / chipset |
| 2 | 58–60 | CPU (tracks Tctl) |
| 3 | 34 | System 2 |
| 4 | 43 | VRM MOS |
| 5 | — | not connected |

The header-to-channel mapping (CPU_FAN, CPU_OPT, SYS_FAN1–3, FAN4_PUMP) is still **unconfirmed**. Ch0 and ch4 follow the CPU temperature in auto mode, which fits CPU_FAN and CPU_OPT.
