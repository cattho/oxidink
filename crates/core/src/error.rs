// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Errores comunes del núcleo.

use thiserror::Error;

/// Error devuelto por las operaciones del núcleo y de los backends.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// La operación no está implementada por el backend.
    #[error("operación no soportada: {0}")]
    Unsupported(&'static str),

    /// Fallo al comunicarse con el dispositivo o al enumerarlo.
    #[error("error de transporte: {0}")]
    Transport(String),

    /// Los datos recibidos no tienen el formato esperado.
    #[error("datos inválidos: {0}")]
    InvalidData(String),

    /// El modelo de la impresora no tiene una especificación verificada.
    #[error("modelo no verificado: {0}")]
    Model(String),

    /// Fallo al guardar o verificar archivos de respaldo.
    #[error("error de almacenamiento: {0}")]
    Storage(String),
}

/// Alias de resultado para el núcleo.
pub type Result<T> = std::result::Result<T, CoreError>;
