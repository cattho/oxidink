// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Lectura de la identificación IEEE 1284 con el driver `usbprint` de Windows.
//!
//! En Windows, las impresoras USB suelen estar gestionadas por el driver
//! `usbprint`, que es dueño de la interfaz de impresión. `nusb`/WinUSB no puede
//! reclamar esa interfaz, pero el propio driver ofrece el IOCTL de solo lectura
//! `IOCTL_USBPRINT_GET_1284_ID`. Este crate lo utiliza para obtener la cadena
//! IEEE 1284 sin sustituir el driver de impresión ni interrumpir la impresión.
//!
//! Este es el único crate del workspace que contiene código `unsafe`: las
//! llamadas a `CreateFileW`, `DeviceIoControl` y `CloseHandle`. El resto del
//! workspace mantiene `unsafe_code = "forbid"`. La operación es estrictamente
//! de lectura: abre la interfaz con acceso 0 y solo envía ese IOCTL.

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::read_ieee1284_id;

/// En sistemas que no son Windows no hay una ruta equivalente; se devuelve
/// `None` para que el transporte use `nusb`.
#[cfg(not(windows))]
#[must_use]
pub fn read_ieee1284_id(_vendor_id: u16, _product_id: u16) -> Option<Vec<u8>> {
    None
}
