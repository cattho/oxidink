[Español](README.md) | English

# Oxidink

Oxidink is a free and open-source alternative to Epson Adjustment Program
written in Rust, with an architecture designed to support multiple manufacturers
(currently only Epson). Its goal is to provide transparent, auditable utilities
for printer maintenance, starting with device detection. The desktop
application targets Windows first; Linux and macOS are also supported because
the USB transport is cross-platform.

> **Status: Phase 2 (backup and reset).** There is a desktop application
> (`oxidink-gui`) that runs with a double click, no commands needed, and
> equivalent command-line tools:
>
> - `oxidink detect [--json]` and `oxidink status [--json]`: detection, basic
>   status, and IEEE 1284 identification (read-only).
> - `oxidink backup [--port PORT] [--dir DIR] [--json]`: full EEPROM backup,
>   read twice and verified on disk. It does not write to the printer.
> - `oxidink reset [--port PORT] [--dir DIR] [--json]`: verified backup, explicit
>   confirmation by typing `RESETEAR`, limited write, and post-write
>   verification with rollback if anything fails.
>
> EEPROM D4 is validated for reading with a real **Epson L3210 Series**
> (`04b8:1188`). Only that model has verified EEPROM and reset data; L220 and
> L5590 still have no EEPROM data. The reset only sets the counter to zero and
> **does not** empty the ink pads.

## Important warnings

- **Resetting counters does not empty the waste ink pads.** Setting the waste
  ink counter back to zero **does not** empty or replace the waste ink pads or
  the waste ink tank. If they are saturated, ink may leak and damage the printer
  or its surroundings. Physical maintenance must be performed by qualified
  personnel.
- **Back up first.** Every write requires a verified EEPROM backup and an
  explicit confirmation showing model, port, operation, and risks. Always keep
  your backups.
- **Use at your own risk.** Oxidink is distributed without warranty
  (AGPL-3.0-or-later). Misuse may damage the printer or void its warranty.
- **Not affiliated with Seiko Epson.** Oxidink is not affiliated with, sponsored
  by, or endorsed by Seiko Epson Corporation. "Epson" is a trademark of Seiko
  Epson Corporation and is used only to describe compatibility.
- Read [`docs/SAFETY.md`](docs/SAFETY.md) (in Spanish) before using backup or
  reset.

## Quick start on Windows

The main application is the `oxidink-gui` window, designed for double-click use
with no commands:

1. If you already have the executable, open it with a double click. If you are
   building from source, run `cargo build --release -p oxidink-gui` once and
   open `target\release\oxidink-gui.exe`.
2. Turn on and connect the Epson printer over USB.
3. Press **Volver a buscar** if you connected it after opening the application.
   The card shows the model, port, and basic status of the USB port.
4. On an Epson L3210 Series card:
   - **Crear copia de seguridad** reads the EEPROM twice, verifies the file
     (CRC-32), and shows its path. It writes nothing to the printer.
   - **Resetear contador...** first creates a verified backup and opens a dialog
     with model, port, operation, changes, and risks; it only writes if you type
     exactly `RESETEAR` and press **Escribir y verificar reseteo**. It then
     verifies all addresses and rolls back if anything fails.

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

`detect` and `status` do not use D4/EJL or SNMP. If an Epson device cannot be
opened or read, it is still listed with its `error` and the remaining devices
are processed. On Windows, the `usbprint` route neither claims the interface nor
touches the printing driver. On Linux, `nusb` temporarily claims the printer
interface and re-attaches the kernel driver (`usblp`) when done.

## What `oxidink status` does

`oxidink status` (Phase 1, read-only) detects Epson printers like `detect` and,
for each one, reads the basic port status:

- On Windows it first uses the read-only
  `IOCTL_USBPRINT_GET_LPT_STATUS` IOCTL of the installed `usbprint` driver.
- As a fallback, and on Linux/macOS, it uses `nusb` with the standard USB
  Printer Class `GET_PORT_STATUS` request (control **IN** transfer,
  `bRequest = 0x01`).
- It interprets the standard byte: bit 3 not error, bit 4 selected (online), and
  bit 5 paper empty. The raw byte is also shown, for example `0x18`.

This is a basic status: it does **not** provide ink levels, the waste ink
counter, or detailed Epson maintenance errors, and it does not read the EEPROM.
Tested with an Epson L3210 Series (`04b8:1188`): idle returns `0x18`.

## What `oxidink backup` does

`oxidink backup [--port PORT] [--dir DIR] [--json]` creates a verified EEPROM
backup without writing to the printer:

1. Resolves the model by VID/PID and checks that it has verified EEPROM data.
   Only the Epson L3210 Series (`04b8:1188`) does; other models are rejected
   with a clear error.
2. Enters the D4/EJL session over the printer interface and reads the full
   EEPROM (`0x0000..=0x07FF`, 2048 bytes) twice.
3. Compares both reads byte by byte; if they differ, it aborts without saving
   anything.
4. Creates a new file (never overwrites) in the given directory or, by default,
   `%LOCALAPPDATA%\Oxidink\backups` (Windows), `$XDG_DATA_HOME/oxidink/backups`,
   or `~/.local/share/oxidink/backups`.
5. Reads the file back from disk and checks its bytes and CRC-32 before
   printing the path, range, and summary.

The human-readable output shows (illustrative example; CRC and path are
illustrative):

```text
Copia de seguridad de la EEPROM completada y verificada.
Modelo     : EPSON L3210 Series
Puerto     : usb:001:004
Rango      : 0x0000..=0x07ff (2048 bytes)
CRC-32     : 0x1234abcd
Archivo    : C:\Users\...\Oxidink\backups\oxidink-eeprom-epson-l3210-series-....bin
No se escribió nada en la impresora.
```

With `--json` it prints an object with `model`, `port`, `start`, `end`,
`length`, `checksum` (hex string), and `path`. If several Epson printers are
connected, pass `--port`; with a single printer it can be omitted.

## What `oxidink reset` does

`oxidink reset [--port PORT] [--dir DIR] [--json]` resets the waste ink counter
of an Epson L3210 Series. The flow is always the same and has no option to skip
any check:

1. Creates a new verified backup (same as `backup`). If it fails, it aborts.
2. Prepares the reset plan without writing: validates the backup, checks that
   the printer's current counter values match it, and computes which bytes
   differ from the target.
3. Shows model, port, operation, backup path and CRC-32, pending changes, and
   risks, then asks you to type exactly `RESETEAR`. Any other answer or end of
   input (Ctrl+Z/Ctrl+D) cancels without writing.
4. Re-validates the plan against the backup and current EEPROM, writes **only**
   bytes whose value differs from the target, reads all addresses back, and
   verifies the result. If the write or verification fails, it restores the
   previous values and verifies the restore; if the restore also fails, the
   error includes the backup path for manual restoration.

With `--json`, the confirmation prompt goes to `stderr` and the JSON result to
`stdout` (with `"cancelled": true` if not confirmed). There is no `--yes`,
`--force`, or similar option.

**Warning:** the reset only sets the counter to zero; it does not empty or
replace the waste ink pads. Use at your own risk; see
[`docs/SAFETY.md`](docs/SAFETY.md) (in Spanish).

## Desktop application (no commands)

`oxidink-gui` is a desktop window designed to be used with a double click, no
commands needed:

- It searches automatically for Epson printers connected over USB when opened
  and reads their basic status (no error, selected, and paper present).
- It shows one card per printer with the model, manufacturer, port, USB ID, and
  basic port status; if a read fails, it explains why.
- The displayed status is the standard USB port status: it does not include ink
  levels, counters, or detailed Epson errors.
- The **Volver a buscar** ("Search again") button repeats detection and status
  reading after you plug in or turn on the printer.
- The full IEEE 1284 identification string can be expanded inside each card.
- **Crear copia de seguridad** ("Create backup") saves a verified EEPROM backup
  (two reads, new file read back, CRC-32) and shows its path in a result card.
  It writes nothing to the printer.
- **Resetear contador...** ("Reset counter...") first creates the verified
  backup, prepares the plan without writing, and opens a confirmation dialog
  with model, port, operation, backup path and CRC-32, pending changes, and
  risks. The confirmation field starts empty; the **Escribir y verificar
  reseteo** button is only enabled when you type exactly `RESETEAR`. **Cancelar
  sin escribir** closes the dialog without touching the printer. After
  confirmation, the result shows the writes and post-write verification.
- Operations run in the background so the window stays responsive while USB is
  queried, and they are mutually locked to avoid concurrent EEPROM access.
- It clearly states that the reset only sets the counter to zero and does not
  empty or replace the waste ink pads.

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
cargo run -p oxidink-cli -- status
cargo run -p oxidink-cli -- status --json
cargo run -p oxidink-cli -- backup
cargo run -p oxidink-cli -- reset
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
oxidink status [--json]
oxidink backup [--port PORT] [--dir DIR] [--json]
oxidink reset [--port PORT] [--dir DIR] [--json]
```

| Option | Description |
| --- | --- |
| `--json` | Prints the result as JSON (`stderr` is used for the `reset` confirmation). |
| `--port PORT` | Selects the printer by USB port when several are detected. |
| `--dir DIR` | Directory where the backup is saved (`backup` and `reset`). |

`reset` has no option to skip or automate confirmation: it always asks you to
type `RESETEAR` on standard input.

Exit codes: `0` when the operation completes (including a cancelled reset or no
printers found) and `1` if detection, the operation, verification, or output
fails. A write or verification failure after confirmation returns `1` even when
rollback succeeded; the message states the result.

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

### Expected output of `oxidink status`

Illustrative example with an online Epson printer:

```text
$ oxidink status
Impresoras Epson detectadas: 1

Fabricante : EPSON
Modelo     : EPSON L220 Series
Puerto     : usb:001:004
ID USB     : 04b8:XXXX
Estado     : En línea, sin errores (0x18)
```

If there is a problem, `Estado` shows `Sin papel`, `Error`, or `No seleccionada`
according to the standard port bits. If the status cannot be read, it shows
`No disponible: <detail>` without aborting the remaining printers. The JSON
version adds `raw_status`, `selected`, `not_error`, `paper_empty`, and `error`
(with `null` in the status fields if the read fails):

```json
[
  {
    "error": null,
    "manufacturer": "EPSON",
    "model": "EPSON L220 Series",
    "not_error": true,
    "paper_empty": false,
    "port": "usb:001:004",
    "product_id": 1,
    "raw_status": 24,
    "selected": true,
    "vendor_id": 1208
  }
]
```

`raw_status` is the status byte in decimal (`24` = `0x18`).

## USB permissions by operating system

### Windows

On Windows, Oxidink uses the `usbprint` driver installed with the printer: for
IEEE 1284 identification and basic status it uses the read-only
`IOCTL_USBPRINT_GET_1284_ID` and `IOCTL_USBPRINT_GET_LPT_STATUS` IOCTLs, and for
Phase 2 backup and reset it opens the port's `usbprint` path and speaks D4/EJL
(including EEPROM writes when the user confirms). Nothing needs to be installed,
the Epson driver is not replaced, and normal printing is not affected. The
printer must be installed in Windows (with its USB Monitor port); if it is not,
or the native read fails, Oxidink tries the generic USB route with
`nusb`/WinUSB.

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

`detect`, `status`, `backup`, `reset`, and `oxidink-gui` temporarily claim the
printer interface: if a print job is running, wait for it to finish or pause the
queue. On Windows, the `usbprint` route does not claim the interface; close
Epson Status Monitor and any application using the printer before running
`backup` or `reset`.

### macOS

`detect`, `status`, `backup`, `reset`, and `oxidink-gui` use the USB transport
temporarily: if the printing driver has claimed the interface, they may show an
error; close printing applications or temporarily remove the printer in *System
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
| `crates/core` | Shared types, errors, `PrinterBackend` trait, explicit confirmation, and IEEE 1284 parser. |
| `crates/transport` | `Transport` trait, `UsbTransport` (IEEE 1284/status and D4/EJL EEPROM), and `MockTransport` with simulated EEPROM. |
| `crates/usbprint` | Native Windows `usbprint` access: identification/status reads and D4 transport for EEPROM reads/writes. |
| `crates/backend-epson` | Epson backend: `detect`, `read_status`, verified `backup_eeprom`, `prepare_waste_reset`, and `reset_waste_counter` with verification and rollback. |
| `crates/models` | TOML model database: L3210 with USB `04b8:1188` and read-verified EEPROM/reset data; L220/L5590 pending. |
| `crates/cli` | `oxidink` binary with `detect`, `status`, `backup`, and `reset`. |
| `crates/gui` | `oxidink-gui` desktop application built with egui/eframe: detection, status, backup, and reset with explicit confirmation. |

## Phase 2 safety

Phase 2 implements the rules in [`docs/SAFETY.md`](docs/SAFETY.md):

- Backup reads the full EEPROM twice, requires matching reads, creates a new
  file, reads it back, and checks bytes and CRC-32. If anything fails, no backup
  is left behind and the operation does not continue.
- Reset requires that verified backup, validates that the current EEPROM matches
  it, shows model, port, operation, changes, and risks, and asks for explicit
  confirmation by typing `RESETEAR`. There is no auto-confirmation and no option
  to skip it.
- Only bytes that differ from the target are written. All addresses are then
  read back; if the write or verification fails, previous values are restored
  and the restore is verified.
- Resetting only sets the counter to zero; it **does not** empty or replace the
  waste ink pads.

The Epson L3210 Series counter addresses, target values, and write key come from
reinkpy-fix (AGPL-3.0-or-later) with explicit permission, and are documented in
`crates/models/data/models.toml` and `NOTICE`.

## License and credits

Oxidink is distributed under **AGPL-3.0-or-later**. See [`LICENSE`](LICENSE) and
[`NOTICE`](NOTICE).

Oxidink is a work based on [reinkpy](https://codeberg.org/atufi/reinkpy) by
Daniel Gerber and contributors, modified for Oxidink. `NOTICE` also credits
other reference projects (reinkpy-fix, ReInk, and epson-printer-snmp). With
explicit permission, Oxidink reuses and verifies against hardware model data
from reinkpy-fix for the Epson L3210 Series (counter addresses, reset values
`0x5E`/`0x00`, and write key), keeping its AGPL-3.0-or-later license and
attribution; the rest of the model database and the L220/L5590 data are pending
hardware verification.
