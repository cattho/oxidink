[Español](README.md) | English

# Oxidink

Oxidink is a free and open-source alternative to Epson Adjustment Program
written in Rust, with an architecture designed to support multiple manufacturers
(currently only Epson). Its goal is to provide transparent, auditable utilities
for printer maintenance, starting with device detection. The desktop
application targets Windows first; Linux and macOS are also supported because
the USB transport is cross-platform.

> **Status: Phase 1 (read-only).** There is a desktop application
> (`oxidink-gui`) that runs with a double click, no commands needed, and an
> equivalent command-line tool (`oxidink detect [--json]`). Oxidink does not
> write to the printer, does not reset counters, does not read or modify the
> EEPROM, and does not send print commands.

## Important warnings

- **Resetting counters does not empty the waste ink pads.** In future phases,
  setting the waste ink counter back to zero **does not** empty or replace the
  waste ink pads or the waste ink tank. If they are saturated, ink may leak and
  damage the printer or its surroundings. Physical maintenance must be
  performed by qualified personnel.
- **Use at your own risk.** Oxidink is distributed without warranty
  (AGPL-3.0-or-later). Misuse may damage the printer or void its warranty.
- **Not affiliated with Seiko Epson.** Oxidink is not affiliated with, sponsored
  by, or endorsed by Seiko Epson Corporation. "Epson" is a trademark of Seiko
  Epson Corporation and is used only to describe compatibility.
- Read [`docs/SAFETY.md`](docs/SAFETY.md) (in Spanish) before using any future
  phase that writes to the printer.

## Quick start on Windows

The main application is the `oxidink-gui` window, designed for double-click use
with no commands:

1. If you already have the executable, open it with a double click. If you are
   building from source, run `cargo build --release -p oxidink-gui` once and
   open `target\release\oxidink-gui.exe`.
2. Turn on and connect the Epson printer over USB.
3. Press **Volver a buscar** if you connected it after opening the application.

The executable is portable and does not need Rust installed on the machine
where it runs. On Windows there are no udev rules or Linux permissions to set
up: the Linux and macOS sections are for users of those systems or for CI.

## What `oxidink detect` does

`oxidink detect` (Phase 1, read-only):

1. Enumerates connected USB devices through
   [`nusb`](https://github.com/kevinmehall/nusb).
2. Filters those with Vendor ID `0x04b8` (Seiko Epson).
3. Reads the IEEE 1284 device ID string. On Windows it first uses the read-only
   `IOCTL_USBPRINT_GET_1284_ID` IOCTL of the installed `usbprint` driver,
   without claiming the interface; as a fallback (and on Linux/macOS) it uses
   `nusb` with the standard USB Printer Class `GET_DEVICE_ID` request (control
   **IN** transfer, `bRequest = 0x00`).
4. Extracts `MFG` (manufacturer) and `MDL` (model) from the string, falling back
   to the USB descriptors when they are missing.
5. Prints manufacturer, model, and port.

D4/EJL and SNMP are not used in this phase. If an Epson device cannot be opened
or read, it is still listed with its `error` and the remaining devices are
processed. On Windows, the `usbprint` route neither claims the interface nor
touches the printing driver. On Linux, `nusb` temporarily claims the printer
interface and re-attaches the kernel driver (`usblp`) when done.

## Desktop application (no commands)

`oxidink-gui` is a desktop window designed to be used with a double click, no
commands needed:

- It searches automatically for Epson printers connected over USB when opened.
- It shows one card per printer with the model, manufacturer, port, USB ID, and
  status; if a read fails, it explains why and gives a platform-specific hint.
- The **Volver a buscar** ("Search again") button repeats detection after you
  plug in or turn on the printer.
- The full IEEE 1284 identification string can be expanded inside each card.
- It clearly states that Phase 1 is read-only and that resetting counters (in
  future phases) does not empty the waste ink pads.

Detection runs in the background so the window stays responsive while the USB
bus is queried.

## Requirements

- Rust 1.85 or newer (edition 2024), with `rustfmt` and `clippy` for development.
- On Windows with the GNU toolchain (`x86_64-pc-windows-gnu`), `nusb` builds
  `windows-sys`, which needs `dlltool.exe` from MinGW-w64 on `PATH` (for
  example, the `mingw-w64-x86_64-binutils` package from MSYS2). With the MSVC
  toolchain and Visual Studio Build Tools, nothing else is needed.

## Build and run

### Desktop application

```sh
cargo run -p oxidink-gui --release
```

The executable is written to `target/release/oxidink-gui.exe` on Windows (or
`target/release/oxidink-gui` on Linux/macOS). Windows release builds do not open
a console window: you can copy it anywhere and run it with a double click.

### Command line

```sh
cargo run -p oxidink-cli -- detect
cargo run -p oxidink-cli -- detect --json
```

The binary is written to `target/release/oxidink` (`oxidink.exe` on Windows).
You can also install it into `~/.cargo/bin`:

```sh
cargo install --path crates/cli
oxidink detect
```

## Command-line usage

```text
oxidink detect [--json]
```

| Option | Description |
| --- | --- |
| `--json` | Prints the result as a JSON array. |

Exit codes: `0` when detection completes (even if no printers are found) and `1`
if USB enumeration fails or the output cannot be written.

### Expected output with an Epson L220

Illustrative example on Linux. The exact model text, Product ID, port, and
IEEE 1284 string depend on the firmware and connection; on Windows the port
usually looks like `usb:<port chain>`, for example `usb:1.4`:

```text
$ oxidink detect
Impresoras Epson detectadas: 1

Fabricante : EPSON
Modelo     : EPSON L220 Series
Puerto     : usb:001:004
ID USB     : 04b8:XXXX
```

`XXXX` is the Product ID reported by your printer; it is not included in the
repository because it has not been verified with hardware. If reading the
IEEE 1284 string fails, the output includes an extra line with details and a
platform-specific hint:

```text
Error      : no se pudo abrir usb:001:004: <detail> (<permission hint>)
```

The JSON version looks like this (example with simulated data; `product_id: 1`
and the IEEE 1284 string are illustrative):

```json
[
  {
    "error": null,
    "manufacturer": "EPSON",
    "model": "EPSON L220 Series",
    "port": "usb:001:004",
    "product_id": 1,
    "raw_device_id": "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;",
    "vendor_id": 1208
  }
]
```

`vendor_id` and `product_id` are decimal numbers in JSON (`1208` = `0x04b8`). If
no Epson printers are found, `detect` prints a message and `detect --json`
returns `[]`.

## USB permissions by operating system

### Windows

On Windows, Oxidink reads the IEEE 1284 identification through the `usbprint`
driver that Windows installs with the printer, using the read-only
`IOCTL_USBPRINT_GET_1284_ID` IOCTL. Nothing needs to be installed, the Epson
driver is not replaced, and normal printing is not affected. The printer must be
installed in Windows (with its USB Monitor port); if it is not, or the native
read fails, Oxidink tries the generic USB route with `nusb`/WinUSB.

Only if both routes fail and the error reports missing access or WinUSB, you can
install the WinUSB driver with [Zadig](https://zadig.akeo.ie/) for the printer
interface. **Warning:** replacing the printing driver with WinUSB may stop the
printer from printing over USB with Windows and Epson software; to revert,
uninstall the device in Device Manager and reinstall the Epson driver. Close
Epson Status Monitor and any application using the printer before running
`oxidink`.

### Linux

The udev rules in [`packaging/linux/99-oxidink.rules`](packaging/linux/99-oxidink.rules)
grant the user access to Epson USB devices:

```sh
sudo cp packaging/linux/99-oxidink.rules /etc/udev/rules.d/99-oxidink.rules
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Unplug and reconnect the printer. The rule uses `GROUP="plugdev"` and
`TAG+="uaccess"`: make sure you belong to the `plugdev` group (`sudo usermod
-aG plugdev "$USER"` and log in again) or have an active local session with
systemd-logind. If your distribution uses a different group, adjust the rule.

`detect` and `oxidink-gui` temporarily claim the printer interface: if a print
job is running, wait for it to finish or pause the queue.

### macOS

`nusb` uses IOKit and normally needs no special permissions. If the printing
driver has claimed the interface, `detect` or `oxidink-gui` may show an error:
close printing applications or temporarily remove the printer in *System
Settings > Printers & Scanners* and try again.

## Tests and quality

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

Tests do not need a printer: they use `MockTransport`. Continuous integration
(`.github/workflows/ci.yml`) runs formatting, Clippy, tests, and a build on
Linux, Windows, and macOS.

## Project layout

| Crate | Description |
| --- | --- |
| `crates/core` | Shared types, errors, `PrinterBackend` trait, and IEEE 1284 parser. |
| `crates/transport` | `Transport` trait, `UsbTransport` (read-only), and `MockTransport`. |
| `crates/usbprint` | Native IEEE 1284 identification read on Windows (read-only `usbprint` IOCTL). |
| `crates/backend-epson` | Epson backend: `detect` over the transport; all other operations return `Unsupported`. |
| `crates/models` | TOML model database with serde; L220 and L5590 pending hardware verification. |
| `crates/cli` | `oxidink` binary with `detect [--json]`. |
| `crates/gui` | `oxidink-gui` desktop application built with egui/eframe: one-click, read-only detection. |

## Safety and future phases

Phase 1 is strictly read-only. Any future write (EEPROM backup, counter reset,
etc.) must follow the rules in [`docs/SAFETY.md`](docs/SAFETY.md): prior EEPROM
backup, explicit user confirmation, and post-write verification. The
`read_status`, `backup_eeprom`, and `reset_waste_counter` operations already
exist in the `PrinterBackend` trait, but they return `CoreError::Unsupported`.

## License and credits

Oxidink is distributed under **AGPL-3.0-or-later**. See [`LICENSE`](LICENSE) and
[`NOTICE`](NOTICE).

Oxidink is a work based on [reinkpy](https://codeberg.org/atufi/reinkpy) by
Daniel Gerber and contributors, modified for Oxidink. `NOTICE` also credits
other reference projects (reinkpy-fix, ReInk, and epson-printer-snmp). Oxidink
does not copy the model database, memory addresses, or write keys from those
projects; the L220 and L5590 entries are pending hardware verification.
