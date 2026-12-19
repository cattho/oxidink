// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Núcleo agnóstico de marca para Oxidink.
//!
//! Este crate contiene el parseo de la cadena de identificación IEEE 1284, los
//! tipos comunes de detección y el trait [`PrinterBackend`] que implementarán
//! los backends de cada fabricante.

pub mod backend;
pub mod error;
pub mod ieee1284;
pub mod types;

pub use backend::PrinterBackend;
pub use error::{CoreError, Result};
pub use ieee1284::{DeviceId, DeviceIdField};
pub use types::{
    DetectedPrinter, EepromBackup, ExplicitConfirmation, PrinterStatus, WasteResetEntry,
    WasteResetOutcome, WasteResetPlan,
};
