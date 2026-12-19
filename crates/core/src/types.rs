// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Tipos comunes para la detección y las operaciones de los backends.

/// Impresora detectada por un backend.
///
/// Los campos de identificación pueden faltar si el dispositivo no responde o
/// no incluye esa información en su cadena IEEE 1284. En ese caso, `error`
/// explica el problema y el resto de dispositivos sigue procesándose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedPrinter {
    /// Identificador del puerto, por ejemplo `usb:001:004`.
    pub port: String,
    /// Vendor ID USB, si el dispositivo se descubrió por USB.
    pub vendor_id: Option<u16>,
    /// Product ID USB, si el dispositivo se descubrió por USB.
    pub product_id: Option<u16>,
    /// Fabricante según la cadena IEEE 1284 (o el descriptor USB como respaldo).
    pub manufacturer: Option<String>,
    /// Modelo según la cadena IEEE 1284 (o el descriptor USB como respaldo).
    pub model: Option<String>,
    /// Cadena IEEE 1284 original, tal como la devolvió el dispositivo.
    pub raw_device_id: Option<String>,
    /// Descripción de un error de lectura, si lo hubo.
    pub error: Option<String>,
}

/// Estado de la impresora.
///
/// Tipo provisional: se completará en fases posteriores cuando se implemente
/// `read_status`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrinterStatus {
    /// Respuesta cruda del backend.
    pub raw: Vec<u8>,
}

/// Copia de seguridad de la EEPROM.
///
/// Tipo provisional: se completará en fases posteriores cuando se implemente
/// `backup_eeprom`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EepromBackup {
    /// Contenido crudo leído de la EEPROM.
    pub bytes: Vec<u8>,
}
