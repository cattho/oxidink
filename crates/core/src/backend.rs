// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Trait común para los backends de impresoras.

use crate::error::{CoreError, Result};
use crate::types::{
    DetectedPrinter, EepromBackup, ExplicitConfirmation, PrinterStatus, WasteResetOutcome,
    WasteResetPlan,
};

/// Backend de un fabricante de impresoras.
///
/// Las operaciones de lectura (`detect`, `read_status`, `backup_eeprom` y
/// `prepare_waste_reset`) no modifican la impresora. [`reset_waste_counter`]
/// solo puede invocarse con una copia verificada, un plan preparado para esa
/// impresora y una confirmación explícita del usuario (véase
/// `docs/SAFETY.md`).
///
/// [`detect`]: PrinterBackend::detect
/// [`read_status`]: PrinterBackend::read_status
/// [`reset_waste_counter`]: PrinterBackend::reset_waste_counter
pub trait PrinterBackend {
    /// Enumera e identifica las impresoras compatibles con el backend.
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

    /// Lee la EEPROM completa y guarda una copia verificada en disco.
    ///
    /// No escribe en la impresora. La implementación por defecto devuelve
    /// [`CoreError::Unsupported`].
    fn backup_eeprom(&self, _printer: &DetectedPrinter) -> Result<EepromBackup> {
        Err(CoreError::Unsupported("backup_eeprom"))
    }

    /// Prepara el reseteo de contadores sin escribir en la impresora.
    ///
    /// Comprueba que la copia de seguridad corresponda al modelo y al puerto,
    /// que su archivo siga íntegro y que los valores actuales coincidan con la
    /// copia. Devuelve los valores actuales y objetivo que la interfaz debe
    /// mostrar antes de solicitar la confirmación explícita.
    fn prepare_waste_reset(
        &self,
        _printer: &DetectedPrinter,
        _backup: &EepromBackup,
    ) -> Result<WasteResetPlan> {
        Err(CoreError::Unsupported("prepare_waste_reset"))
    }

    /// Resetea el contador de tinta residual tras una confirmación explícita.
    ///
    /// Requiere la copia verificada y el plan preparado previamente, comprueba
    /// que la EEPROM no haya cambiado, escribe solo los bytes necesarios,
    /// relee para verificar y restaura los valores previos si algo falla. La
    /// implementación por defecto devuelve [`CoreError::Unsupported`].
    fn reset_waste_counter(
        &self,
        _printer: &DetectedPrinter,
        _backup: &EepromBackup,
        _plan: &WasteResetPlan,
        _confirmation: &ExplicitConfirmation,
    ) -> Result<WasteResetOutcome> {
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
        let backup = EepromBackup {
            model: "EPSON L220 Series".to_owned(),
            port: printer.port.clone(),
            start: 0,
            end: 0,
            bytes: vec![0],
            checksum: 0,
            path: "backup.bin".into(),
        };
        let plan = WasteResetPlan {
            model: backup.model.clone(),
            port: backup.port.clone(),
            description: "prueba".to_owned(),
            backup_path: backup.path.clone(),
            backup_checksum: backup.checksum,
            entries: Vec::new(),
        };
        let confirmation =
            ExplicitConfirmation::from_user_input(ExplicitConfirmation::PHRASE).expect("válida");

        assert!(matches!(
            backend.read_status(&printer),
            Err(CoreError::Unsupported("read_status"))
        ));
        assert!(matches!(
            backend.backup_eeprom(&printer),
            Err(CoreError::Unsupported("backup_eeprom"))
        ));
        assert!(matches!(
            backend.prepare_waste_reset(&printer, &backup),
            Err(CoreError::Unsupported("prepare_waste_reset"))
        ));
        assert!(matches!(
            backend.reset_waste_counter(&printer, &backup, &plan, &confirmation),
            Err(CoreError::Unsupported("reset_waste_counter"))
        ));
    }

    #[test]
    fn explicit_confirmation_requires_exact_user_phrase() {
        assert!(ExplicitConfirmation::from_user_input("").is_none());
        assert!(ExplicitConfirmation::from_user_input("si").is_none());
        assert!(ExplicitConfirmation::from_user_input("resetear").is_none());
        assert!(ExplicitConfirmation::from_user_input("RESETEAR!").is_none());

        let confirmation = ExplicitConfirmation::from_user_input("  RESETEAR  ")
            .expect("la frase exacta debe confirmar");
        assert_eq!(confirmation.phrase(), ExplicitConfirmation::PHRASE);
    }
}
