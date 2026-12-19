// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Trait común para los backends de impresoras.

use crate::error::{CoreError, Result};
use crate::types::{DetectedPrinter, EepromBackup, PrinterStatus};

/// Backend de un fabricante de impresoras.
///
/// En la Fase 1 (solo lectura) se implementan [`detect`] y, en el backend de
/// Epson, [`read_status`] mediante la petición estándar del puerto USB. El
/// resto de operaciones existe para fijar la arquitectura, pero devuelve
/// [`CoreError::Unsupported`] y no realiza ninguna escritura.
///
/// [`detect`]: PrinterBackend::detect
/// [`read_status`]: PrinterBackend::read_status
pub trait PrinterBackend {
    /// Enumera y identifica las impresoras compatibles con el backend.
    ///
    /// Los errores que afectan a un único dispositivo se reflejan en el campo
    /// `error` de [`DetectedPrinter`]; esta función solo devuelve `Err` si falla
    /// el descubrimiento completo.
    fn detect(&self) -> Result<Vec<DetectedPrinter>>;

    /// Lee el estado básico de la impresora.
    ///
    /// Debe ser una operación de solo lectura. La implementación por defecto
    /// devuelve [`CoreError::Unsupported`].
    fn read_status(&self, _printer: &DetectedPrinter) -> Result<PrinterStatus> {
        Err(CoreError::Unsupported("read_status"))
    }

    /// Realiza una copia de seguridad de la EEPROM.
    ///
    /// No implementado en la Fase 1.
    fn backup_eeprom(&self, _printer: &DetectedPrinter) -> Result<EepromBackup> {
        Err(CoreError::Unsupported("backup_eeprom"))
    }

    /// Resetea el contador de tinta residual.
    ///
    /// No implementado en la Fase 1. En fases futuras exigirá copia de
    /// seguridad previa, confirmación explícita y verificación posterior
    /// (véase `docs/SAFETY.md`).
    fn reset_waste_counter(&self, _printer: &DetectedPrinter) -> Result<()> {
        Err(CoreError::Unsupported("reset_waste_counter"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyBackend;

    impl PrinterBackend for DummyBackend {
        fn detect(&self) -> Result<Vec<DetectedPrinter>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn default_operations_are_explicitly_unsupported() {
        let backend = DummyBackend;
        let printer = DetectedPrinter {
            port: "usb:001:004".to_owned(),
            vendor_id: Some(0x04b8),
            product_id: Some(0x0001),
            manufacturer: Some("EPSON".to_owned()),
            model: Some("EPSON L220 Series".to_owned()),
            raw_device_id: None,
            error: None,
        };

        assert!(matches!(
            backend.read_status(&printer),
            Err(CoreError::Unsupported("read_status"))
        ));
        assert!(matches!(
            backend.backup_eeprom(&printer),
            Err(CoreError::Unsupported("backup_eeprom"))
        ));
        assert!(matches!(
            backend.reset_waste_counter(&printer),
            Err(CoreError::Unsupported("reset_waste_counter"))
        ));
    }
}
