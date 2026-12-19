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

/// Estado básico de la impresora (petición estándar USB Printer Class
/// `GET_PORT_STATUS` o su equivalente de solo lectura en Windows).
///
/// Solo refleja el byte de estado del puerto estándar: sin error, seleccionada
/// y sin papel. No incluye niveles de tinta, contadores ni errores detallados
/// de mantenimiento de Epson.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrinterStatus {
    /// Byte crudo devuelto por el dispositivo.
    pub raw: u8,
    /// Bit 3: la impresora no informa de error (la señal /ERROR es activa a
    /// nivel bajo).
    pub not_error: bool,
    /// Bit 4: impresora seleccionada (en línea).
    pub selected: bool,
    /// Bit 5: sin papel.
    pub paper_empty: bool,
}

impl PrinterStatus {
    /// Máscara del bit 3: sin error.
    pub const NOT_ERROR_MASK: u8 = 0x08;
    /// Máscara del bit 4: seleccionada / en línea.
    pub const SELECTED_MASK: u8 = 0x10;
    /// Máscara del bit 5: sin papel.
    pub const PAPER_EMPTY_MASK: u8 = 0x20;

    /// Decodifica el byte de estado estándar del puerto USB.
    ///
    /// Los bits no definidos se conservan en [`PrinterStatus::raw`] pero no se
    /// interpretan.
    #[must_use]
    pub const fn from_raw(raw: u8) -> Self {
        Self {
            raw,
            not_error: raw & Self::NOT_ERROR_MASK != 0,
            selected: raw & Self::SELECTED_MASK != 0,
            paper_empty: raw & Self::PAPER_EMPTY_MASK != 0,
        }
    }

    /// Indica si el estado conocido es correcto: en línea, sin error y con
    /// papel.
    #[must_use]
    pub const fn is_ok(&self) -> bool {
        self.selected && self.not_error && !self.paper_empty
    }
}

/// Copia de seguridad íntegra de la EEPROM guardada y verificada en disco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EepromBackup {
    /// Modelo verificado de la impresora (nombre de la base de modelos).
    pub model: String,
    /// Puerto USB de la impresora.
    pub port: String,
    /// Primera dirección leída (inclusive).
    pub start: u16,
    /// Última dirección leída (inclusive).
    pub end: u16,
    /// Contenido crudo de la EEPROM, desde `start` hasta `end`.
    pub bytes: Vec<u8>,
    /// Suma de comprobación CRC-32 de `bytes`.
    pub checksum: u32,
    /// Ruta del archivo guardado y verificado de nuevo desde el disco.
    pub path: std::path::PathBuf,
}

/// Cambio previsto para una dirección en el reseteo de contadores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasteResetEntry {
    /// Dirección de la EEPROM.
    pub address: u16,
    /// Valor actual leído de la impresora.
    pub current: u8,
    /// Valor objetivo del reseteo.
    pub target: u8,
}

impl WasteResetEntry {
    /// Indica si el valor actual difiere del objetivo y hay que escribir.
    #[must_use]
    pub const fn needs_write(&self) -> bool {
        self.current != self.target
    }
}

/// Plan de reseteo de contadores preparado a partir de una copia verificada.
///
/// Lo devuelve [`PrinterBackend::prepare_waste_reset`] sin escribir nada en la
/// impresora. La interfaz debe mostrar el plan, la ruta de la copia y los
/// riesgos antes de pedir la confirmación explícita del usuario.
///
/// [`PrinterBackend::prepare_waste_reset`]: crate::PrinterBackend::prepare_waste_reset
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasteResetPlan {
    /// Modelo verificado de la impresora.
    pub model: String,
    /// Puerto USB de la impresora.
    pub port: String,
    /// Descripción de la operación de reseteo.
    pub description: String,
    /// Ruta de la copia de seguridad verificada previa.
    pub backup_path: std::path::PathBuf,
    /// Suma de comprobación de la copia previa.
    pub backup_checksum: u32,
    /// Valores actuales y objetivo de cada dirección implicada.
    pub entries: Vec<WasteResetEntry>,
}

impl WasteResetPlan {
    /// Itera por los cambios que realmente requieren escritura.
    pub fn pending(&self) -> impl Iterator<Item = &WasteResetEntry> {
        self.entries.iter().filter(|entry| entry.needs_write())
    }
}

/// Confirmación afirmativa explícita del usuario para una escritura.
///
/// Solo puede construirse a partir de una frase escrita por el usuario; no
/// existe un valor por defecto ni una forma de autoconfirmarla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplicitConfirmation {
    phrase: String,
}

impl ExplicitConfirmation {
    /// Frase exacta que debe escribir el usuario para confirmar.
    pub const PHRASE: &'static str = "RESETEAR";

    /// Crea la confirmación solo si el texto del usuario coincide exactamente
    /// con [`ExplicitConfirmation::PHRASE`] (se ignoran espacios exteriores).
    #[must_use]
    pub fn from_user_input(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed == Self::PHRASE {
            Some(Self {
                phrase: trimmed.to_owned(),
            })
        } else {
            None
        }
    }

    /// Frase confirmada por el usuario.
    #[must_use]
    pub fn phrase(&self) -> &str {
        &self.phrase
    }
}

/// Resultado verificado de un reseteo de contadores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasteResetOutcome {
    /// Modelo verificado de la impresora.
    pub model: String,
    /// Puerto USB de la impresora.
    pub port: String,
    /// Ruta de la copia de seguridad previa.
    pub backup_path: std::path::PathBuf,
    /// Suma de comprobación de la copia previa.
    pub backup_checksum: u32,
    /// Bytes escritos realmente `(dirección, valor)`.
    pub written: Vec<(u16, u8)>,
    /// Valores finales releídos y verificados para todas las direcciones.
    pub final_values: Vec<(u16, u8)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_standard_idle_status() {
        let status = PrinterStatus::from_raw(0x18);

        assert_eq!(status.raw, 0x18);
        assert!(status.not_error);
        assert!(status.selected);
        assert!(!status.paper_empty);
        assert!(status.is_ok());
    }

    #[test]
    fn decodes_paper_empty_error_and_offline_flags() {
        let paper_empty = PrinterStatus::from_raw(0x38);
        assert!(paper_empty.not_error);
        assert!(paper_empty.selected);
        assert!(paper_empty.paper_empty);
        assert!(!paper_empty.is_ok());

        let error = PrinterStatus::from_raw(0x10);
        assert!(!error.not_error);
        assert!(error.selected);
        assert!(!error.paper_empty);
        assert!(!error.is_ok());

        let offline = PrinterStatus::from_raw(0x08);
        assert!(offline.not_error);
        assert!(!offline.selected);
        assert!(!offline.paper_empty);
        assert!(!offline.is_ok());

        assert!(!PrinterStatus::from_raw(0x00).is_ok());
    }

    #[test]
    fn ignores_reserved_bits_in_known_flags() {
        let status = PrinterStatus::from_raw(0xD8);

        assert_eq!(status.raw, 0xD8);
        assert!(status.not_error);
        assert!(status.selected);
        assert!(!status.paper_empty);
        assert!(status.is_ok());
    }
}
