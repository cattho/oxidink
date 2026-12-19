// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Parseo de cadenas de identificación de dispositivo IEEE 1284.
//!
//! El formato es una lista de pares `CLAVE:valor` separados por `;`, por
//! ejemplo: `MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;`.
//! El parseo es tolerante: ignora segmentos vacíos o sin `:`, normaliza las
//! claves y sus alias habituales, y no falla ante datos inesperados.

/// Un par clave/valor de una cadena IEEE 1284 ya normalizado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdField {
    /// Clave canónica en mayúsculas (por ejemplo, `MFG` o `MDL`).
    pub key: String,
    /// Valor asociado, sin espacios sobrantes en los extremos.
    pub value: String,
}

/// Cadena de identificación IEEE 1284 parseada.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceId {
    fields: Vec<DeviceIdField>,
}

impl DeviceId {
    /// Parsea una cadena IEEE 1284.
    ///
    /// Las claves se normalizan a mayúsculas y se resuelven los alias
    /// `MANUFACTURER` → `MFG`, `MODEL` → `MDL`, `COMMAND SET` → `CMD`,
    /// `CLASS` → `CLS` y `DESCRIPTION` → `DES`. Los segmentos vacíos, sin `:`,
    /// con clave vacía o con valor vacío se descartan. Si una clave aparece
    /// repetida, [`DeviceId::get`] devuelve la primera aparición.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let mut fields = Vec::new();

        for segment in raw.split(';') {
            let segment = segment.trim_matches(is_padding);
            if segment.is_empty() {
                continue;
            }

            let Some((raw_key, raw_value)) = segment.split_once(':') else {
                continue;
            };

            let normalized_key = normalize_key(raw_key);
            if normalized_key.is_empty() {
                continue;
            }

            let value = raw_value.trim_matches(is_padding);
            if value.is_empty() {
                continue;
            }

            fields.push(DeviceIdField {
                key: canonical_key(&normalized_key),
                value: value.to_owned(),
            });
        }

        Self { fields }
    }

    /// Devuelve todos los pares clave/valor en el orden en que aparecen.
    #[must_use]
    pub fn fields(&self) -> &[DeviceIdField] {
        &self.fields
    }

    /// Indica si no se reconoció ningún par clave/valor.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Busca el valor de una clave, aceptando tanto la forma corta como sus
    /// alias (`MFG`/`MANUFACTURER`, `MDL`/`MODEL`, etc.).
    ///
    /// La búsqueda no distingue mayúsculas de minúsculas ni espacios sobrantes.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        let normalized = normalize_key(key);
        let canonical = canonical_key(&normalized);

        self.fields
            .iter()
            .find(|field| field.key == canonical)
            .map(|field| field.value.as_str())
    }

    /// Fabricante (`MFG` o `MANUFACTURER`).
    #[must_use]
    pub fn manufacturer(&self) -> Option<&str> {
        self.get("MFG")
    }

    /// Modelo (`MDL` o `MODEL`).
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.get("MDL")
    }

    /// Conjunto de comandos (`CMD` o `COMMAND SET`).
    #[must_use]
    pub fn command_set(&self) -> Option<&str> {
        self.get("CMD")
    }

    /// Clase de dispositivo (`CLS` o `CLASS`).
    #[must_use]
    pub fn class(&self) -> Option<&str> {
        self.get("CLS")
    }

    /// Descripción del dispositivo (`DES` o `DESCRIPTION`).
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.get("DES")
    }
}

fn is_padding(c: char) -> bool {
    c.is_whitespace() || c == '\0'
}

fn normalize_key(raw: &str) -> String {
    let mut normalized = String::new();

    for word in raw.split_whitespace() {
        if !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(&word.to_ascii_uppercase());
    }

    normalized
}

fn canonical_key(normalized: &str) -> String {
    match normalized {
        "MANUFACTURER" => "MFG",
        "MODEL" => "MDL",
        "COMMAND SET" => "CMD",
        "CLASS" => "CLS",
        "DESCRIPTION" => "DES",
        other => other,
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typical_epson_id() {
        let raw =
            "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.manufacturer(), Some("EPSON"));
        assert_eq!(id.model(), Some("EPSON L220 Series"));
        assert_eq!(id.command_set(), Some("ESCPL2,BDC"));
        assert_eq!(id.class(), Some("PRINTER"));
        assert_eq!(id.description(), Some("EPSON L220 Series"));
        assert_eq!(id.fields().len(), 5);
        assert!(!id.is_empty());
    }

    #[test]
    fn resolves_long_key_aliases() {
        let raw = "MANUFACTURER:EPSON;MODEL:EPSON L5590 Series;COMMAND SET:ESCPL2;CLASS:PRINTER;DESCRIPTION:EcoTank;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.get("MFG"), Some("EPSON"));
        assert_eq!(id.get("MANUFACTURER"), Some("EPSON"));
        assert_eq!(id.get("MDL"), Some("EPSON L5590 Series"));
        assert_eq!(id.get("MODEL"), Some("EPSON L5590 Series"));
        assert_eq!(id.get("CMD"), Some("ESCPL2"));
        assert_eq!(id.get("COMMAND SET"), Some("ESCPL2"));
        assert_eq!(id.get("CLS"), Some("PRINTER"));
        assert_eq!(id.get("CLASS"), Some("PRINTER"));
        assert_eq!(id.get("DES"), Some("EcoTank"));
        assert_eq!(id.get("DESCRIPTION"), Some("EcoTank"));

        let keys: Vec<&str> = id.fields().iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys, ["MFG", "MDL", "CMD", "CLS", "DES"]);
    }

    #[test]
    fn normalizes_case_and_whitespace() {
        let raw = " mfg : Epson ;\tmodel :  L5590   Series  ; command   set : ESCPL2 ;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.manufacturer(), Some("Epson"));
        assert_eq!(id.model(), Some("L5590   Series"));
        assert_eq!(id.command_set(), Some("ESCPL2"));
        assert_eq!(id.get("  model  "), Some("L5590   Series"));
    }

    #[test]
    fn ignores_empty_and_malformed_segments() {
        let raw = ";;basura;MFG:EPSON;:sin-clave;MDL;CLS:PRINTER;;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.manufacturer(), Some("EPSON"));
        assert_eq!(id.model(), None);
        assert_eq!(id.class(), Some("PRINTER"));
        assert_eq!(id.fields().len(), 2);
    }

    #[test]
    fn ignores_keys_with_empty_values() {
        let raw = "MFG: ;MDL:L220;DES:;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.manufacturer(), None);
        assert_eq!(id.model(), Some("L220"));
        assert_eq!(id.description(), None);
        assert_eq!(id.fields().len(), 1);
    }

    #[test]
    fn first_duplicate_key_wins() {
        let raw = "MFG:EPSON;MFG:OTRO;MDL:PRIMERO;MODEL:SEGUNDO;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.manufacturer(), Some("EPSON"));
        assert_eq!(id.model(), Some("PRIMERO"));
        assert_eq!(id.fields().len(), 4);
    }

    #[test]
    fn preserves_colons_inside_values() {
        let raw = "DES:USB 2.0: Impresora;MDL:L220;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.description(), Some("USB 2.0: Impresora"));
        assert_eq!(id.model(), Some("L220"));
    }

    #[test]
    fn trims_nul_bytes_and_line_endings() {
        let raw = "MFG:EPSON;\r\nMDL:L220 Series;\0";
        let id = DeviceId::parse(raw);

        assert_eq!(id.manufacturer(), Some("EPSON"));
        assert_eq!(id.model(), Some("L220 Series"));
    }

    #[test]
    fn empty_input_produces_no_fields() {
        let id = DeviceId::parse("");

        assert!(id.is_empty());
        assert_eq!(id.manufacturer(), None);
        assert_eq!(id.model(), None);
        assert!(id.fields().is_empty());
    }

    #[test]
    fn non_ascii_values_are_preserved() {
        let raw = "MFG:EPSON;MDL:Impresora ñandú;";
        let id = DeviceId::parse(raw);

        assert_eq!(id.model(), Some("Impresora ñandú"));
    }
}
