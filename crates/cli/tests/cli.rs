// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Pruebas de integración del binario `oxidink`.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_oxidink");

#[test]
fn help_lists_read_only_and_write_commands_with_warnings() {
    let output = Command::new(BIN)
        .arg("--help")
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains("detect"));
    assert!(stdout.contains("status"));
    assert!(stdout.contains("backup"));
    assert!(stdout.contains("reset"));
    assert!(stdout.contains("confirmación explícita"));
    assert!(stdout.contains("almohadillas"));
    assert!(stdout.contains("no está afiliado a Seiko Epson"));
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
fn backup_help_documents_port_dir_and_json_flags() {
    let output = Command::new(BIN)
        .args(["backup", "--help"])
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains("--port"));
    assert!(stdout.contains("--dir"));
    assert!(stdout.contains("--json"));
    assert!(stdout.contains("verificada"));
    assert!(stdout.contains("no escribe"));
}

#[test]
fn reset_help_documents_explicit_confirmation_without_safety_bypasses() {
    let output = Command::new(BIN)
        .args(["reset", "--help"])
        .output()
        .expect("debe ejecutar");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("debe ser UTF-8");
    assert!(stdout.contains("confirmación explícita"));
    assert!(stdout.contains("--port"));
    assert!(stdout.contains("--dir"));
    assert!(stdout.contains("--json"));
    assert!(!stdout.contains("--yes"));
    assert!(!stdout.contains("--force"));
    assert!(!stdout.contains("--no-confirm"));
}

#[test]
fn reset_rejects_confirmation_bypass_flags() {
    for flag in ["--yes", "--force", "--no-confirm", "--assume-yes"] {
        let output = Command::new(BIN)
            .args(["reset", flag])
            .output()
            .expect("debe ejecutar");
        assert!(!output.status.success(), "la opción {flag} no debe existir");
        let stderr = String::from_utf8(output.stderr).expect("debe ser UTF-8");
        assert!(stderr.contains("unexpected argument") || stderr.contains("unrecognized"));
    }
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
        .arg("erase")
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
    assert!(combined.contains("backup"));
    assert!(combined.contains("reset"));
}
