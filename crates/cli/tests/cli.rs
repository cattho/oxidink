// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Pruebas de integración del binario `oxidink`.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_oxidink");

#[test]
fn help_lists_only_the_read_only_commands() {
    let output = Command::new(BIN)
        .arg("--help")
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains("detect"));
    assert!(stdout.contains("status"));
    assert!(stdout.contains("solo lectura"));
    assert!(!stdout.contains("reset"));
}

#[test]
fn detect_help_documents_json_flag() {
    let output = Command::new(BIN)
        .args(["detect", "--help"])
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains("--json"));
    assert!(stdout.contains("solo lectura"));
}

#[test]
fn status_help_documents_json_flag() {
    let output = Command::new(BIN)
        .args(["status", "--help"])
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains("--json"));
    assert!(stdout.contains("solo lectura"));
    assert!(stdout.contains("estado"));
}

#[test]
fn version_reports_package_version() {
    let output = Command::new(BIN)
        .arg("--version")
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn unknown_subcommand_fails() {
    let output = Command::new(BIN)
        .arg("reset")
        .output()
        .expect("debe ejecutar");

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("debe ser UTF-8");
    assert!(stderr.contains("unrecognized subcommand") || stderr.contains("subcommand"));
}

#[test]
fn running_without_arguments_shows_help_and_fails() {
    let output = Command::new(BIN).output().expect("debe ejecutar");

    assert!(!output.status.success());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(combined.contains("Usage") || combined.contains("Uso"));
    assert!(combined.contains("detect"));
}
