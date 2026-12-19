// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Punto de entrada de la aplicación gráfica de Oxidink.
//!
//! En compilaciones de release en Windows no se abre la consola: la aplicación
//! se ejecuta con doble clic como cualquier programa de escritorio.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use oxidink_gui::OxidinkApp;

fn main() -> eframe::Result {
    eframe::run_native(
        "Oxidink",
        OxidinkApp::native_options(),
        Box::new(|cc| Ok(Box::new(OxidinkApp::new(cc)))),
    )
}
