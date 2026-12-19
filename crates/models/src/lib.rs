// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Base de datos de modelos de Oxidink.
//!
//! Los modelos se describen en TOML (`data/models.toml`) con su nombre, sus
//! IDs USB, la especificación de su EEPROM (clave de lectura, clave de
//! escritura ASCII y rango de direcciones), los bytes del reseteo de contadores
//! de tinta residual y la fuente de esos datos.
//!
//! Solo la `EPSON L3210 Series` tiene datos de EEPROM. Sus direcciones, valores
//! de reseteo y clave de escritura proceden de `reinkpy-fix`
//! (AGPL-3.0-or-later, LeFZdev y colaboradores) y se reutilizan con permiso
//! explícito; la lectura se verifica con hardware real. Los modelos L220 y
//! L5590 siguen pendientes de verificación y no declaran EEPROM.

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
    pub const SUPPORTED_SCHEMA_VERSION: u32 = 2;

    /// Parsea y valida una base de datos TOML.
    ///
    /// # Errors
    ///
    /// Devuelve [`ModelError::Parse`] si el TOML no tiene la estructura
    /// esperada y [`ModelError::Invalid`] si el contenido no supera la
    /// validación (versión de esquema, nombres duplicados, especificaciones de
    /// EEPROM incongruentes, etc.).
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
    /// esperada, si hay modelos o IDs USB duplicados, o si alguna
    /// especificación de EEPROM o de reseteo es incongruente.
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

            model.validate_eeprom(name)?;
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
    /// Nombre del modelo, por ejemplo `EPSON L3210 Series`.
    pub name: String,
    /// Identificadores USB (VID/PID) verificados para este modelo.
    #[serde(default)]
    pub usb_ids: Vec<UsbId>,
    /// Especificación de la EEPROM, solo si está verificada con hardware.
    #[serde(default)]
    pub eeprom: Option<EepromSpec>,
    /// Bytes que escribe el reseteo de contadores de tinta residual.
    #[serde(default)]
    pub waste_reset: Option<WasteResetSpec>,
    /// Origen de los datos: verificación con hardware, permiso, etc.
    pub source: String,
}

impl PrinterModel {
    /// Valida la especificación de EEPROM y el reseteo del modelo.
    fn validate_eeprom(&self, name: &str) -> Result<(), ModelError> {
        let Some(eeprom) = &self.eeprom else {
            if self.waste_reset.is_some() {
                return Err(ModelError::Invalid(format!(
                    "el modelo {name} define waste_reset pero no define eeprom"
                )));
            }
            return Ok(());
        };

        if eeprom.read_len != EepromSpec::ADDRESS_LEN || eeprom.write_len != EepromSpec::ADDRESS_LEN
        {
            return Err(ModelError::Invalid(format!(
                "el modelo {name} debe usar direcciones de EEPROM de {} bytes (read_len y write_len)",
                EepromSpec::ADDRESS_LEN
            )));
        }
        if eeprom.mem_low > eeprom.mem_high {
            return Err(ModelError::Invalid(format!(
                "el modelo {name} tiene mem_low ({:#06x}) mayor que mem_high ({:#06x})",
                eeprom.mem_low, eeprom.mem_high
            )));
        }
        if eeprom.write_key.len() != EepromSpec::WRITE_KEY_LEN
            || !eeprom.write_key.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ModelError::Invalid(format!(
                "el modelo {name} debe tener una clave de escritura ASCII imprimible de {} bytes",
                EepromSpec::WRITE_KEY_LEN
            )));
        }

        if let Some(reset) = &self.waste_reset {
            if reset.description.trim().is_empty() {
                return Err(ModelError::Invalid(format!(
                    "el reseteo del modelo {name} no tiene descripción"
                )));
            }
            if reset.addresses.is_empty() {
                return Err(ModelError::Invalid(format!(
                    "el reseteo del modelo {name} no indica direcciones"
                )));
            }
            if reset.addresses.len() != reset.values.len() {
                return Err(ModelError::Invalid(format!(
                    "el reseteo del modelo {name} tiene {} direcciones y {} valores",
                    reset.addresses.len(),
                    reset.values.len()
                )));
            }
            let mut seen = BTreeSet::new();
            for &address in &reset.addresses {
                if !eeprom.contains(address) {
                    return Err(ModelError::Invalid(format!(
                        "el reseteo del modelo {name} usa la dirección {address:#06x}, fuera de la EEPROM"
                    )));
                }
                if !seen.insert(address) {
                    return Err(ModelError::Invalid(format!(
                        "el reseteo del modelo {name} repite la dirección {address:#06x}"
                    )));
                }
            }
        }

        Ok(())
    }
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

/// Especificación de acceso a la EEPROM de un modelo verificado.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EepromSpec {
    /// Clave de lectura de 16 bits (`rkey` en reinkpy).
    pub rkey: u16,
    /// Clave de escritura ASCII de 8 bytes (`wkey` en reinkpy).
    pub write_key: String,
    /// Longitud en bytes de las direcciones de lectura. Oxidink solo admite 2.
    pub read_len: u8,
    /// Longitud en bytes de las direcciones de escritura. Oxidink solo admite 2.
    pub write_len: u8,
    /// Primera dirección legible de la EEPROM.
    #[serde(default)]
    pub mem_low: u16,
    /// Última dirección legible de la EEPROM (inclusive).
    pub mem_high: u16,
}

impl EepromSpec {
    /// Longitud de dirección que entiende el protocolo implementado.
    pub const ADDRESS_LEN: u8 = 2;
    /// Longitud de la clave de escritura ASCII.
    pub const WRITE_KEY_LEN: usize = 8;

    /// Número de bytes de la EEPROM desde `mem_low` hasta `mem_high`.
    #[must_use]
    pub fn memory_size(&self) -> u32 {
        u32::from(self.mem_high) - u32::from(self.mem_low) + 1
    }

    /// Indica si la dirección está dentro del rango legible de la EEPROM.
    #[must_use]
    pub const fn contains(&self, address: u16) -> bool {
        address >= self.mem_low && address <= self.mem_high
    }

    /// Bytes ASCII de la clave de escritura.
    #[must_use]
    pub fn write_key_bytes(&self) -> &[u8] {
        self.write_key.as_bytes()
    }
}

/// Bytes que escribe el reseteo de contadores de un modelo verificado.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WasteResetSpec {
    /// Descripción legible de la operación.
    pub description: String,
    /// Direcciones de la EEPROM que se comprueban y, si difieren, se escriben.
    pub addresses: Vec<u16>,
    /// Valores objetivo, uno por cada dirección.
    pub values: Vec<u8>,
}

impl WasteResetSpec {
    /// Itera por pares `(dirección, valor objetivo)` en el orden declarado.
    pub fn entries(&self) -> impl Iterator<Item = (u16, u8)> + '_ {
        self.addresses
            .iter()
            .copied()
            .zip(self.values.iter().copied())
    }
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
    fn builtin_database_loads_pending_models_and_verified_l3210() {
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
            assert!(model.eeprom.is_none());
            assert!(model.waste_reset.is_none());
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
        assert!(l3210.source.contains("reinkpy-fix"));
        assert!(l3210.source.contains("permiso explícito"));

        let eeprom = l3210.eeprom.as_ref().expect("la L3210 debe tener EEPROM");
        assert_eq!(eeprom.rkey, 0x364a);
        assert_eq!(eeprom.write_key, "Nbsjcbzb");
        assert_eq!(eeprom.read_len, 2);
        assert_eq!(eeprom.write_len, 2);
        assert_eq!(eeprom.mem_low, 0x0000);
        assert_eq!(eeprom.mem_high, 0x07ff);
        assert_eq!(eeprom.memory_size(), 2048);
        assert!(eeprom.contains(0x0000));
        assert!(eeprom.contains(0x07ff));
        assert!(!eeprom.contains(0x0800));

        let reset = l3210
            .waste_reset
            .as_ref()
            .expect("la L3210 debe tener reseteo");
        assert_eq!(reset.addresses.len(), 14);
        assert_eq!(reset.values.len(), 14);
        let entries: Vec<(u16, u8)> = reset.entries().collect();
        assert!(entries.contains(&(0x001c, 0x00)));
        assert!(entries.contains(&(0x002f, 0x00)));
        assert!(entries.contains(&(0x0030, 0x00)));
        assert!(entries.contains(&(0x0034, 0x00)));
        assert!(entries.contains(&(0x0036, 0x5e)));
        assert!(entries.contains(&(0x00fc, 0x00)));
        assert!(entries.contains(&(0x00fe, 0x00)));
        assert!(entries.contains(&(0x00ff, 0x5e)));
        assert_eq!(entries.len(), 14);
    }

    #[test]
    fn builtin_database_finds_verified_l3210_by_usb_id() {
        let database = ModelDatabase::builtin().expect("la base incluida debe ser válida");

        let model = database
            .find_by_usb_id(0x04b8, 0x1188)
            .expect("debe encontrar la L3210 por su ID USB");
        assert_eq!(model.name, "EPSON L3210 Series");
        assert!(database.find_by_usb_id(0x04b8, 0x0000).is_none());
    }

    #[test]
    fn parses_populated_model_and_looks_it_up() {
        let toml_text = r#"
schema_version = 2

[[models]]
name = "Fabricante Modelo"
source = "prueba ficticia"
usb_ids = [
    { vendor_id = 0x0001, product_id = 0x0002 },
    { vendor_id = 0x0001, product_id = 0x0003 },
]

[models.eeprom]
rkey = 0x1234
write_key = "AbCdEf12"
read_len = 2
write_len = 2
mem_low = 0x0010
mem_high = 0x001F

[models.waste_reset]
description = "contador ficticio"
addresses = [0x001C]
values = [0x5E]

[[models]]
name = "Otro Modelo"
source = "prueba ficticia"
usb_ids = []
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
        let eeprom = model.eeprom.as_ref().expect("debe tener EEPROM");
        assert_eq!(eeprom.rkey, 0x1234);
        assert_eq!(eeprom.write_key_bytes(), b"AbCdEf12");
        assert_eq!(eeprom.memory_size(), 16);
        let reset = model.waste_reset.as_ref().expect("debe tener reseteo");
        assert_eq!(reset.entries().collect::<Vec<_>>(), [(0x001c, 0x5e)]);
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
schema_version = 2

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
schema_version = 2

[[models]]
name = "Modelo"
"#;
        assert!(matches!(
            ModelDatabase::parse(without_source),
            Err(ModelError::Parse(_))
        ));

        let without_rkey = r#"
schema_version = 2

[[models]]
name = "Modelo"
source = "prueba"

[models.eeprom]
write_key = "AbCdEf12"
read_len = 2
write_len = 2
mem_high = 0x0010
"#;
        assert!(matches!(
            ModelDatabase::parse(without_rkey),
            Err(ModelError::Parse(_))
        ));
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        for version in [1, 3] {
            let toml_text = format!("schema_version = {version}\nmodels = []\n");

            let error = ModelDatabase::parse(&toml_text).expect_err("debe fallar");

            assert!(
                matches!(error, ModelError::Invalid(message) if message.contains("versión de esquema"))
            );
        }
    }

    #[test]
    fn rejects_duplicate_model_names() {
        let toml_text = r#"
schema_version = 2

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
schema_version = 2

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
    fn rejects_empty_name_source_and_reset_description() {
        let empty_name = r#"
schema_version = 2

[[models]]
name = "   "
source = "prueba"
"#;
        assert!(matches!(
            ModelDatabase::parse(empty_name),
            Err(ModelError::Invalid(_))
        ));

        let empty_source = r#"
schema_version = 2

[[models]]
name = "Modelo"
source = ""
"#;
        assert!(matches!(
            ModelDatabase::parse(empty_source),
            Err(ModelError::Invalid(_))
        ));

        let base = r#"
[[models]]
name = "Modelo"
source = "prueba"

[models.eeprom]
rkey = 0x1234
write_key = "AbCdEf12"
read_len = 2
write_len = 2
mem_low = 0
mem_high = 0x10

[models.waste_reset]
"#;
        for extra in [
            "description = \"   \"\naddresses = [0x01]\nvalues = [0x00]\n",
            "description = \"x\"\naddresses = [0x01]\nvalues = []\n",
            "description = \"x\"\naddresses = []\nvalues = [0x00]\n",
            "description = \"x\"\naddresses = [0x01]\nvalues = [0x00, 0x01]\n",
        ] {
            let toml_text = format!("schema_version = 2\n{base}{extra}");
            assert!(
                matches!(
                    ModelDatabase::parse(&toml_text),
                    Err(ModelError::Invalid(_))
                ),
                "debía rechazar {extra:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_eeprom_specs() {
        let cases = [
            // Longitud de dirección distinta de 2.
            "rkey = 0x1234\nwrite_key = \"AbCdEf12\"\nread_len = 1\nwrite_len = 2\nmem_high = 0x10\n",
            "rkey = 0x1234\nwrite_key = \"AbCdEf12\"\nread_len = 2\nwrite_len = 1\nmem_high = 0x10\n",
            // mem_low mayor que mem_high.
            "rkey = 0x1234\nwrite_key = \"AbCdEf12\"\nread_len = 2\nwrite_len = 2\nmem_low = 0x20\nmem_high = 0x10\n",
            // Clave de escritura demasiado corta o no imprimible.
            "rkey = 0x1234\nwrite_key = \"short\"\nread_len = 2\nwrite_len = 2\nmem_high = 0x10\n",
            "rkey = 0x1234\nwrite_key = \"AbCdEf1\\u0000\"\nread_len = 2\nwrite_len = 2\nmem_high = 0x10\n",
        ];

        for eeprom in cases {
            let toml_text = format!(
                "schema_version = 2\n\n[[models]]\nname = \"Modelo\"\nsource = \"prueba\"\n\n[models.eeprom]\n{eeprom}"
            );
            let error = ModelDatabase::parse(&toml_text).expect_err("debe fallar");
            assert!(
                matches!(error, ModelError::Invalid(_)),
                "debía rechazar {eeprom:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_waste_reset_specs() {
        let cases = [
            // Sin EEPROM.
            (
                "schema_version = 2\n\n[[models]]\nname = \"Modelo\"\nsource = \"prueba\"\n\n[models.waste_reset]\ndescription = \"x\"\naddresses = [0x01]\nvalues = [0x00]\n",
                "no define eeprom",
            ),
            // Dirección fuera de rango.
            (
                "schema_version = 2\n\n[[models]]\nname = \"Modelo\"\nsource = \"prueba\"\n\n[models.eeprom]\nrkey = 0x1234\nwrite_key = \"AbCdEf12\"\nread_len = 2\nwrite_len = 2\nmem_low = 0x00\nmem_high = 0x10\n\n[models.waste_reset]\ndescription = \"x\"\naddresses = [0x11]\nvalues = [0x00]\n",
                "fuera de la EEPROM",
            ),
            // Dirección repetida.
            (
                "schema_version = 2\n\n[[models]]\nname = \"Modelo\"\nsource = \"prueba\"\n\n[models.eeprom]\nrkey = 0x1234\nwrite_key = \"AbCdEf12\"\nread_len = 2\nwrite_len = 2\nmem_low = 0x00\nmem_high = 0x10\n\n[models.waste_reset]\ndescription = \"x\"\naddresses = [0x01, 0x01]\nvalues = [0x00, 0x00]\n",
                "repite",
            ),
            // Longitudes distintas.
            (
                "schema_version = 2\n\n[[models]]\nname = \"Modelo\"\nsource = \"prueba\"\n\n[models.eeprom]\nrkey = 0x1234\nwrite_key = \"AbCdEf12\"\nread_len = 2\nwrite_len = 2\nmem_low = 0x00\nmem_high = 0x10\n\n[models.waste_reset]\ndescription = \"x\"\naddresses = [0x01, 0x02]\nvalues = [0x00]\n",
                "valores",
            ),
        ];

        for (toml_text, expected) in cases {
            let error = ModelDatabase::parse(toml_text).expect_err("debe fallar");
            assert!(
                matches!(&error, ModelError::Invalid(message) if message.contains(expected)),
                "mensaje inesperado: {error:?}"
            );
        }
    }

    #[test]
    fn accepts_empty_database() {
        let database = ModelDatabase::parse("schema_version = 2\nmodels = []\n")
            .expect("una base vacía es válida");

        assert!(database.models.is_empty());
    }
}
