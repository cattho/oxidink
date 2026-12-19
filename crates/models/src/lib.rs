// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Base de datos de modelos de Oxidink.
//!
//! Los modelos se describen en TOML (`data/models.toml`) con su nombre, sus
//! IDs USB, las direcciones de sus contadores y la fuente de esos datos. En la
//! Fase 1 la base de datos es solo informativa: `oxidink detect` no la usa para
//! identificar impresoras ni contiene todavía direcciones de contadores.
//!
//! Los modelos L220 y L5590 están pendientes de verificación con hardware. La
//! L3210 Series tiene verificado el ID USB `04b8:1188` con hardware real, pero
//! todavía no tiene direcciones de contadores.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Base de datos de modelos cargada desde TOML.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDatabase {
    /// Versión del esquema del documento.
    pub schema_version: u32,
    /// Modelos registrados.
    pub models: Vec<PrinterModel>,
}

impl ModelDatabase {
    /// Versión de esquema que entiende esta versión de Oxidink.
    pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

    /// Parsea y valida una base de datos TOML.
    ///
    /// # Errors
    ///
    /// Devuelve [`ModelError::Parse`] si el TOML no tiene la estructura
    /// esperada y [`ModelError::Invalid`] si el contenido no supera la
    /// validación (versión de esquema, nombres duplicados, etc.).
    pub fn parse(toml_text: &str) -> Result<Self, ModelError> {
        let database: Self = toml::from_str(toml_text)?;
        database.validate()?;
        Ok(database)
    }

    /// Carga la base de datos incluida en el binario.
    ///
    /// # Errors
    ///
    /// Devuelve un error si el documento incluido no es válido, algo que las
    /// pruebas unitarias comprueban en cada compilación.
    pub fn builtin() -> Result<Self, ModelError> {
        Self::parse(include_str!("../data/models.toml"))
    }

    /// Valida la coherencia de la base de datos.
    ///
    /// # Errors
    ///
    /// Devuelve [`ModelError::Invalid`] si la versión del esquema no es la
    /// esperada, si hay modelos o IDs USB duplicados, o si algún modelo carece
    /// de nombre, fuente o datos completos en sus contadores.
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.schema_version != Self::SUPPORTED_SCHEMA_VERSION {
            return Err(ModelError::Invalid(format!(
                "versión de esquema no soportada: {} (se esperaba {})",
                self.schema_version,
                Self::SUPPORTED_SCHEMA_VERSION
            )));
        }

        let mut names = BTreeSet::new();
        let mut usb_ids: BTreeMap<(u16, u16), &str> = BTreeMap::new();

        for model in &self.models {
            let name = model.name.trim();
            if name.is_empty() {
                return Err(ModelError::Invalid("hay un modelo sin nombre".to_owned()));
            }
            if !names.insert(model.name.as_str()) {
                return Err(ModelError::Invalid(format!("modelo duplicado: {name}")));
            }
            if model.source.trim().is_empty() {
                return Err(ModelError::Invalid(format!(
                    "el modelo {name} no indica su fuente (source)"
                )));
            }

            for usb_id in &model.usb_ids {
                let key = (usb_id.vendor_id, usb_id.product_id);
                if let Some(other) = usb_ids.insert(key, model.name.as_str()) {
                    return Err(ModelError::Invalid(format!(
                        "ID USB {:04x}:{:04x} duplicado entre {other} y {name}",
                        usb_id.vendor_id, usb_id.product_id
                    )));
                }
            }

            for counter in &model.counters {
                if counter.name.trim().is_empty() || counter.address.trim().is_empty() {
                    return Err(ModelError::Invalid(format!(
                        "contador sin nombre o sin dirección en {name}"
                    )));
                }
            }
        }

        Ok(())
    }

    /// Busca un modelo por su Vendor ID y Product ID USB.
    #[must_use]
    pub fn find_by_usb_id(&self, vendor_id: u16, product_id: u16) -> Option<&PrinterModel> {
        self.models.iter().find(|model| {
            model
                .usb_ids
                .iter()
                .any(|usb_id| usb_id.vendor_id == vendor_id && usb_id.product_id == product_id)
        })
    }

    /// Busca un modelo por su nombre exacto.
    #[must_use]
    pub fn find_by_name(&self, name: &str) -> Option<&PrinterModel> {
        self.models.iter().find(|model| model.name == name)
    }
}

/// Modelo de impresora dentro de la base de datos.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PrinterModel {
    /// Nombre del modelo, por ejemplo `EPSON L220`.
    pub name: String,
    /// Identificadores USB (VID/PID) verificados para este modelo.
    #[serde(default)]
    pub usb_ids: Vec<UsbId>,
    /// Direcciones de los contadores en la EEPROM.
    #[serde(default)]
    pub counters: Vec<CounterAddress>,
    /// Origen de los datos: verificación con hardware, documentación, etc.
    pub source: String,
}

/// Identificador USB de un modelo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UsbId {
    /// Vendor ID USB.
    pub vendor_id: u16,
    /// Product ID USB.
    pub product_id: u16,
}

/// Dirección de un contador dentro de la EEPROM.
///
/// La dirección se guarda como texto para no fijar un formato de direcciones
/// antes de verificarlo con hardware.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CounterAddress {
    /// Nombre del contador, por ejemplo `waste_ink`.
    pub name: String,
    /// Dirección del contador en la EEPROM.
    pub address: String,
}

/// Error al cargar o validar la base de datos de modelos.
#[derive(Debug, Error)]
pub enum ModelError {
    /// El documento TOML no tiene la estructura esperada.
    #[error("error de sintaxis o esquema TOML: {0}")]
    Parse(#[from] toml::de::Error),
    /// El contenido del documento no es coherente.
    #[error("base de datos de modelos inválida: {0}")]
    Invalid(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    const PENDING_SOURCE: &str = "pendiente de verificación con hardware";

    #[test]
    fn builtin_database_loads_with_placeholder_models_and_verified_l3210() {
        let database = ModelDatabase::builtin().expect("la base incluida debe ser válida");

        assert_eq!(
            database.schema_version,
            ModelDatabase::SUPPORTED_SCHEMA_VERSION
        );
        assert_eq!(database.models.len(), 3);

        for name in ["EPSON L220", "EPSON L5590"] {
            let model = database
                .find_by_name(name)
                .unwrap_or_else(|| panic!("falta el modelo {name}"));
            assert!(model.usb_ids.is_empty());
            assert!(model.counters.is_empty());
            assert_eq!(model.source, PENDING_SOURCE);
        }

        let l3210 = database
            .find_by_name("EPSON L3210 Series")
            .expect("falta el modelo EPSON L3210 Series");
        assert_eq!(
            l3210.usb_ids,
            [UsbId {
                vendor_id: 0x04b8,
                product_id: 0x1188
            }]
        );
        assert!(l3210.counters.is_empty());
        assert!(l3210.source.contains("verificado con hardware"));
    }

    #[test]
    fn builtin_database_finds_verified_l3210_usb_id_without_counters() {
        let database = ModelDatabase::builtin().expect("la base incluida debe ser válida");

        let model = database
            .find_by_usb_id(0x04b8, 0x1188)
            .expect("debe encontrar la L3210 por su ID USB");
        assert_eq!(model.name, "EPSON L3210 Series");
        assert!(model.counters.is_empty());
        assert!(database.find_by_usb_id(0x04b8, 0x0000).is_none());
    }

    #[test]
    fn parses_populated_model_and_looks_it_up() {
        let toml_text = r#"
schema_version = 1

[[models]]
name = "Fabricante Modelo"
source = "prueba ficticia"
usb_ids = [
    { vendor_id = 0x0001, product_id = 0x0002 },
    { vendor_id = 0x0001, product_id = 0x0003 },
]
counters = [
    { name = "waste_ink", address = "0x0000" },
    { name = "pages", address = "0x0004" },
]

[[models]]
name = "Otro Modelo"
source = "prueba ficticia"
usb_ids = []
counters = []
"#;

        let database = ModelDatabase::parse(toml_text).expect("debe parsear");

        let model = database
            .find_by_usb_id(0x0001, 0x0003)
            .expect("debe encontrar por USB");
        assert_eq!(model.name, "Fabricante Modelo");
        assert_eq!(
            model.usb_ids,
            [
                UsbId {
                    vendor_id: 0x0001,
                    product_id: 0x0002
                },
                UsbId {
                    vendor_id: 0x0001,
                    product_id: 0x0003
                },
            ]
        );
        assert_eq!(
            model.counters,
            [
                CounterAddress {
                    name: "waste_ink".to_owned(),
                    address: "0x0000".to_owned()
                },
                CounterAddress {
                    name: "pages".to_owned(),
                    address: "0x0004".to_owned()
                },
            ]
        );
        assert_eq!(
            database
                .find_by_name("Otro Modelo")
                .map(|model| model.name.as_str()),
            Some("Otro Modelo")
        );
        assert!(database.find_by_usb_id(0x0001, 0x00ff).is_none());
    }

    #[test]
    fn serializes_and_reparses() {
        let database = ModelDatabase::builtin().expect("la base incluida debe ser válida");

        let serialized = toml::to_string(&database).expect("debe serializar");
        let reparsed = ModelDatabase::parse(&serialized).expect("debe reparsear");

        assert_eq!(reparsed, database);
    }

    #[test]
    fn rejects_unknown_fields() {
        let toml_text = r#"
schema_version = 1

[[models]]
name = "Modelo"
source = "prueba"
campo_desconocido = true
"#;

        assert!(matches!(
            ModelDatabase::parse(toml_text),
            Err(ModelError::Parse(_))
        ));
    }

    #[test]
    fn rejects_missing_required_fields() {
        let without_source = r#"
schema_version = 1

[[models]]
name = "Modelo"
"#;
        assert!(matches!(
            ModelDatabase::parse(without_source),
            Err(ModelError::Parse(_))
        ));
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let toml_text = "schema_version = 2\nmodels = []\n";

        let error = ModelDatabase::parse(toml_text).expect_err("debe fallar");

        assert!(
            matches!(error, ModelError::Invalid(message) if message.contains("versión de esquema"))
        );
    }

    #[test]
    fn rejects_duplicate_model_names() {
        let toml_text = r#"
schema_version = 1

[[models]]
name = "Repetido"
source = "prueba"

[[models]]
name = "Repetido"
source = "prueba"
"#;

        let error = ModelDatabase::parse(toml_text).expect_err("debe fallar");

        assert!(matches!(error, ModelError::Invalid(message) if message.contains("duplicado")));
    }

    #[test]
    fn rejects_duplicate_usb_ids_across_models() {
        let toml_text = r#"
schema_version = 1

[[models]]
name = "Uno"
source = "prueba"
usb_ids = [{ vendor_id = 0x0001, product_id = 0x0002 }]

[[models]]
name = "Dos"
source = "prueba"
usb_ids = [{ vendor_id = 0x0001, product_id = 0x0002 }]
"#;

        let error = ModelDatabase::parse(toml_text).expect_err("debe fallar");

        assert!(matches!(error, ModelError::Invalid(message) if message.contains("ID USB")));
    }

    #[test]
    fn rejects_empty_name_source_and_counters() {
        let empty_name = r#"
schema_version = 1

[[models]]
name = "   "
source = "prueba"
"#;
        assert!(matches!(
            ModelDatabase::parse(empty_name),
            Err(ModelError::Invalid(_))
        ));

        let empty_source = r#"
schema_version = 1

[[models]]
name = "Modelo"
source = ""
"#;
        assert!(matches!(
            ModelDatabase::parse(empty_source),
            Err(ModelError::Invalid(_))
        ));

        let empty_counter_address = r#"
schema_version = 1

[[models]]
name = "Modelo"
source = "prueba"
counters = [{ name = "waste_ink", address = "" }]
"#;
        assert!(matches!(
            ModelDatabase::parse(empty_counter_address),
            Err(ModelError::Invalid(_))
        ));
    }

    #[test]
    fn accepts_empty_database() {
        let database = ModelDatabase::parse("schema_version = 1\nmodels = []\n")
            .expect("una base vacía es válida");

        assert!(database.models.is_empty());
    }
}
