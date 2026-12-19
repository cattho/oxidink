// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Lectura nativa y sesión D4 controlada con el driver `usbprint` de Windows.
//!
//! En Windows, las impresoras USB suelen estar gestionadas por el driver
//! `usbprint`, que es dueño de la interfaz de impresión. `nusb`/WinUSB no puede
//! reclamar esa interfaz, pero el propio driver ofrece dos IOCTL de solo
//! lectura:
//!
//! - `IOCTL_USBPRINT_GET_1284_ID`: cadena de identificación IEEE 1284.
//! - `IOCTL_USBPRINT_GET_LPT_STATUS`: estado básico del puerto.
//!
//! Además, [`RawPrinter`] abre la interfaz `usbprint` como archivo para enviar
//! y recibir los paquetes de la sesión IEEE 1284.4 (D4) y acceder a la EEPROM
//! con el mismo conducto que el monitor de puerto USB, sin sustituir el driver
//! de impresión. Esa sesión puede escribir, así que el resto de Oxidink solo la
//! usa para lecturas de respaldo y, tras copia verificada y confirmación
//! explícita, para escrituras limitadas y verificadas (véase `docs/SAFETY.md`).
//!
//! Este es el único crate del workspace que contiene código `unsafe`: las
//! llamadas a `CreateFileW`, `ReadFile`, `WriteFile`, `DeviceIoControl` y
//! `CloseHandle`. El resto del workspace mantiene `unsafe_code = "forbid"`.

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{RawPrinter, read_ieee1284_id, read_port_status};

/// En sistemas que no son Windows no hay una ruta equivalente; se devuelve
/// `None` para que el transporte use `nusb`.
#[cfg(not(windows))]
#[must_use]
pub fn read_ieee1284_id(_vendor_id: u16, _product_id: u16) -> Option<Vec<u8>> {
    None
}

/// En sistemas que no son Windows no hay una ruta equivalente; se devuelve
/// `None` para que el transporte use `nusb`.
#[cfg(not(windows))]
#[must_use]
pub fn read_port_status(_vendor_id: u16, _product_id: u16) -> Option<u8> {
    None
}
