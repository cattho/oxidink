// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Interfaz de línea de comandos de Oxidink.
//!
//! En la Fase 1 (solo lectura) existen los subcomandos `oxidink detect
//! [--json]`, que enumera las impresoras Epson conectadas por USB y muestra su
//! fabricante, modelo y puerto, y `oxidink status [--json]`, que además lee el
//! estado básico del puerto USB. No hay ningún subcomando de escritura,
//! reseteo ni acceso a la EEPROM.

use std::io::{self, Write};

use clap::{Args, Parser, Subcommand};
use oxidink_backend_epson::EpsonBackend;
use oxidink_core::{CoreError, DetectedPrinter, PrinterBackend, PrinterStatus};
use oxidink_transport::{Transport, UsbTransport};
use thiserror::Error;

/// Oxidink: alternativa libre a Epson Adjustment Program (Fase 1: solo lectura).
///
/// En la Fase 1 están disponibles `oxidink detect`, que enumera las impresoras
/// Epson conectadas por USB y lee su identificación IEEE 1284, y `oxidink
/// status`, que consulta el estado básico del puerto USB, sin escribir en la
/// impresora ni en su EEPROM.
///
/// Oxidink no está afiliado a Seiko Epson Corporation.
#[derive(Debug, Parser)]
#[command(
    name = "oxidink",
    version,
    about = "Alternativa libre a Epson Adjustment Program (Fase 1: solo lectura)",
    long_about = "Oxidink es una alternativa libre a Epson Adjustment Program.\n\n\
        En la Fase 1 (solo lectura) están disponibles `oxidink detect`, que \
        enumera las impresoras Epson conectadas por USB y lee su identificación \
        IEEE 1284, y `oxidink status`, que consulta el estado básico del puerto \
        USB. Ninguno de los dos escribe en la impresora ni en su EEPROM.\n\n\
        Oxidink no está afiliado a Seiko Epson Corporation.",
    arg_required_else_help = true
)]
pub struct Cli {
    /// Subcomando a ejecutar.
    #[command(subcommand)]
    pub command: Commands,
}

/// Subcomandos disponibles.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Detecta impresoras Epson conectadas por USB (solo lectura)
    Detect(DetectArgs),
    /// Lee el estado básico de las impresoras Epson (solo lectura)
    Status(StatusArgs),
}

/// Opciones de `oxidink detect`.
#[derive(Debug, Clone, Copy, Args)]
pub struct DetectArgs {
    /// Muestra el resultado en JSON
    #[arg(long)]
    pub json: bool,
}

/// Opciones de `oxidink status`.
#[derive(Debug, Clone, Copy, Args)]
pub struct StatusArgs {
    /// Muestra el resultado en JSON
    #[arg(long)]
    pub json: bool,
}

/// Resultado de `oxidink status` para una impresora Epson detectada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterStatusReport {
    /// Datos de identificación de la impresora.
    pub printer: DetectedPrinter,
    /// Estado básico del puerto o el motivo por el que no se pudo leer.
    pub status: Result<PrinterStatus, String>,
}

/// Error de la CLI.
#[derive(Debug, Error)]
pub enum CliError {
    /// Error del núcleo o del backend (por ejemplo, fallo al enumerar USB).
    #[error(transparent)]
    Core(#[from] CoreError),

    /// Error al escribir en la salida estándar.
    #[error("error de salida: {0}")]
    Io(#[from] io::Error),

    /// Error al serializar el resultado en JSON.
    #[error("error al serializar el resultado en JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Ejecuta la CLI usando el transporte USB real.
///
/// # Errors
///
/// Devuelve [`CliError`] si falla la enumeración USB o la escritura en la
/// salida estándar.
pub fn run(cli: Cli) -> Result<(), CliError> {
    match cli.command {
        Commands::Detect(args) => {
            let stdout = io::stdout();
            let mut out = stdout.lock();
            run_detect(UsbTransport::new(), args.json, &mut out)
        }
        Commands::Status(args) => {
            let stdout = io::stdout();
            let mut out = stdout.lock();
            run_status(UsbTransport::new(), args.json, &mut out)
        }
    }
}

/// Ejecuta `detect` sobre el transporte indicado y escribe el resultado en
/// `out`.
///
/// # Errors
///
/// Devuelve [`CliError`] si falla la enumeración USB, la serialización JSON o
/// la escritura en `out`.
pub fn run_detect<T, W>(transport: T, json: bool, out: &mut W) -> Result<(), CliError>
where
    T: Transport,
    W: Write + ?Sized,
{
    let printers = EpsonBackend::new(transport).detect()?;
    let rendered = if json {
        render_json(&printers)?
    } else {
        render_human(&printers)
    };
    out.write_all(rendered.as_bytes())?;
    out.flush()?;
    Ok(())
}

/// Ejecuta `status` sobre el transporte indicado y escribe el resultado en
/// `out`.
///
/// Detecta las impresoras Epson y consulta el estado básico de cada una
/// mediante una operación de solo lectura. Si el estado de una impresora
/// concreta no se puede leer, el motivo queda en su informe sin abortar el
/// resto.
///
/// # Errors
///
/// Devuelve [`CliError`] si falla la enumeración USB, la serialización JSON o
/// la escritura en `out`.
pub fn run_status<T, W>(transport: T, json: bool, out: &mut W) -> Result<(), CliError>
where
    T: Transport,
    W: Write + ?Sized,
{
    let backend = EpsonBackend::new(transport);
    let printers = backend.detect()?;
    let reports: Vec<PrinterStatusReport> = printers
        .into_iter()
        .map(|printer| {
            let status = backend
                .read_status(&printer)
                .map_err(|error| error.to_string());
            PrinterStatusReport { printer, status }
        })
        .collect();
    let rendered = if json {
        render_status_json(&reports)?
    } else {
        render_status_human(&reports)
    };
    out.write_all(rendered.as_bytes())?;
    out.flush()?;
    Ok(())
}

/// Renderiza la lista de impresoras en texto legible para personas.
#[must_use]
pub fn render_human(printers: &[DetectedPrinter]) -> String {
    if printers.is_empty() {
        return "No se encontraron impresoras Epson (VID 04b8) conectadas por USB.\n".to_owned();
    }

    let mut blocks = Vec::with_capacity(printers.len() + 1);
    blocks.push(format!("Impresoras Epson detectadas: {}", printers.len()));

    for printer in printers {
        let mut block = format!(
            "Fabricante : {}\nModelo     : {}\nPuerto     : {}\nID USB     : {}",
            or_placeholder(printer.manufacturer.as_deref()),
            or_placeholder(printer.model.as_deref()),
            printer.port,
            format_usb_id(printer.vendor_id, printer.product_id),
        );
        if let Some(error) = &printer.error {
            block.push_str(&format!("\nError      : {error}"));
        }
        blocks.push(block);
    }

    format!("{}\n", blocks.join("\n\n"))
}

/// Renderiza la lista de impresoras como un array JSON.
///
/// Cada elemento contiene `port`, `vendor_id`, `product_id`, `manufacturer`,
/// `model`, `raw_device_id` y `error`.
///
/// # Errors
///
/// Devuelve un error de `serde_json` si la serialización falla (no debería
/// ocurrir con estos tipos).
pub fn render_json(printers: &[DetectedPrinter]) -> Result<String, serde_json::Error> {
    let items: Vec<serde_json::Value> = printers.iter().map(printer_json).collect();
    let mut json = serde_json::to_string_pretty(&items)?;
    json.push('\n');
    Ok(json)
}

fn printer_json(printer: &DetectedPrinter) -> serde_json::Value {
    serde_json::json!({
        "port": &printer.port,
        "vendor_id": &printer.vendor_id,
        "product_id": &printer.product_id,
        "manufacturer": &printer.manufacturer,
        "model": &printer.model,
        "raw_device_id": &printer.raw_device_id,
        "error": &printer.error,
    })
}

fn or_placeholder(value: Option<&str>) -> &str {
    match value {
        Some(text) if !text.trim().is_empty() => text,
        _ => "(desconocido)",
    }
}

fn format_usb_id(vendor_id: Option<u16>, product_id: Option<u16>) -> String {
    match (vendor_id, product_id) {
        (Some(vendor), Some(product)) => format!("{vendor:04x}:{product:04x}"),
        _ => "(desconocido)".to_owned(),
    }
}

/// Describe el estado básico con texto legible para personas.
fn describe_status(status: &PrinterStatus) -> String {
    let mut issues = Vec::new();
    if status.paper_empty {
        issues.push("Sin papel");
    }
    if !status.not_error {
        issues.push("Error");
    }
    if !status.selected {
        issues.push("No seleccionada");
    }
    if issues.is_empty() {
        "En línea, sin errores".to_owned()
    } else {
        issues.join(", ")
    }
}

/// Renderiza los informes de estado en texto legible para personas.
#[must_use]
pub fn render_status_human(reports: &[PrinterStatusReport]) -> String {
    if reports.is_empty() {
        return "No se encontraron impresoras Epson (VID 04b8) conectadas por USB.\n".to_owned();
    }

    let mut blocks = Vec::with_capacity(reports.len() + 1);
    blocks.push(format!("Impresoras Epson detectadas: {}", reports.len()));

    for report in reports {
        let printer = &report.printer;
        let status = match &report.status {
            Ok(status) => format!("{} (0x{:02x})", describe_status(status), status.raw),
            Err(error) => format!("No disponible: {error}"),
        };
        blocks.push(format!(
            "Fabricante : {}\nModelo     : {}\nPuerto     : {}\nID USB     : {}\nEstado     : {status}",
            or_placeholder(printer.manufacturer.as_deref()),
            or_placeholder(printer.model.as_deref()),
            printer.port,
            format_usb_id(printer.vendor_id, printer.product_id),
        ));
    }

    format!("{}\n", blocks.join("\n\n"))
}

/// Renderiza los informes de estado como un array JSON.
///
/// Cada elemento contiene `port`, `vendor_id`, `product_id`, `manufacturer`,
/// `model`, `raw_status`, `selected`, `not_error`, `paper_empty` y `error`.
///
/// # Errors
///
/// Devuelve un error de `serde_json` si la serialización falla (no debería
/// ocurrir con estos tipos).
pub fn render_status_json(reports: &[PrinterStatusReport]) -> Result<String, serde_json::Error> {
    let items: Vec<serde_json::Value> = reports.iter().map(status_report_json).collect();
    let mut json = serde_json::to_string_pretty(&items)?;
    json.push('\n');
    Ok(json)
}

fn status_report_json(report: &PrinterStatusReport) -> serde_json::Value {
    let printer = &report.printer;
    let (raw_status, selected, not_error, paper_empty, error) = match &report.status {
        Ok(status) => (
            Some(status.raw),
            Some(status.selected),
            Some(status.not_error),
            Some(status.paper_empty),
            None,
        ),
        Err(error) => (None, None, None, None, Some(error.as_str())),
    };
    serde_json::json!({
        "port": &printer.port,
        "vendor_id": &printer.vendor_id,
        "product_id": &printer.product_id,
        "manufacturer": &printer.manufacturer,
        "model": &printer.model,
        "raw_status": raw_status,
        "selected": selected,
        "not_error": not_error,
        "paper_empty": paper_empty,
        "error": error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxidink_transport::{MockTransport, UsbDeviceInfo};

    const L220_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;";

    fn epson_info(port: &str) -> UsbDeviceInfo {
        let mut info = UsbDeviceInfo::new(port, 0x04b8, 0x0001);
        info.manufacturer = Some("SEIKO EPSON CORP.".to_owned());
        info.product = Some("USB Printer".to_owned());
        info
    }

    fn detected_l220() -> DetectedPrinter {
        DetectedPrinter {
            port: "usb:001:004".to_owned(),
            vendor_id: Some(0x04b8),
            product_id: Some(0x0001),
            manufacturer: Some("EPSON".to_owned()),
            model: Some("EPSON L220 Series".to_owned()),
            raw_device_id: Some(L220_ID.to_owned()),
            error: None,
        }
    }

    fn status_report(status: Result<PrinterStatus, String>) -> PrinterStatusReport {
        PrinterStatusReport {
            printer: detected_l220(),
            status,
        }
    }

    #[test]
    fn renders_human_output_for_a_detected_printer() {
        let output = render_human(&[detected_l220()]);

        assert_eq!(
            output,
            "Impresoras Epson detectadas: 1\n\n\
             Fabricante : EPSON\n\
             Modelo     : EPSON L220 Series\n\
             Puerto     : usb:001:004\n\
             ID USB     : 04b8:0001\n"
        );
    }

    #[test]
    fn renders_human_output_for_empty_list() {
        assert_eq!(
            render_human(&[]),
            "No se encontraron impresoras Epson (VID 04b8) conectadas por USB.\n"
        );
    }

    #[test]
    fn renders_human_output_with_error_and_missing_fields() {
        let printer = DetectedPrinter {
            port: "usb:001:005".to_owned(),
            vendor_id: Some(0x04b8),
            product_id: Some(0x0002),
            manufacturer: None,
            model: Some("   ".to_owned()),
            raw_device_id: None,
            error: Some("no se pudo abrir usb:001:005: acceso denegado".to_owned()),
        };

        let output = render_human(&[printer]);

        assert!(output.contains("Fabricante : (desconocido)\n"));
        assert!(output.contains("Modelo     : (desconocido)\n"));
        assert!(output.contains("Puerto     : usb:001:005\n"));
        assert!(output.contains("ID USB     : 04b8:0002\n"));
        assert!(output.contains("Error      : no se pudo abrir usb:001:005: acceso denegado\n"));
    }

    #[test]
    fn renders_json_output() {
        let json = render_json(&[detected_l220()]).expect("debe serializar");
        let value: serde_json::Value = serde_json::from_str(&json).expect("debe ser JSON válido");
        let items = value.as_array().expect("debe ser un array");

        assert_eq!(items.len(), 1);
        let printer = &items[0];
        assert_eq!(printer["port"], "usb:001:004");
        assert_eq!(printer["vendor_id"], 0x04b8);
        assert_eq!(printer["product_id"], 0x0001);
        assert_eq!(printer["manufacturer"], "EPSON");
        assert_eq!(printer["model"], "EPSON L220 Series");
        assert_eq!(printer["raw_device_id"], L220_ID);
        assert!(printer["error"].is_null());
        assert_eq!(
            json,
            "[\n  {\n    \"error\": null,\n    \"manufacturer\": \"EPSON\",\n    \"model\": \"EPSON L220 Series\",\n    \"port\": \"usb:001:004\",\n    \"product_id\": 1,\n    \"raw_device_id\": \"MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;\",\n    \"vendor_id\": 1208\n  }\n]\n"
        );
    }

    #[test]
    fn renders_empty_json_as_empty_array() {
        assert_eq!(render_json(&[]).expect("debe serializar"), "[]\n");
    }

    #[test]
    fn run_detect_uses_mock_transport_and_filters_epson() {
        let other = UsbDeviceInfo::new("usb:001:002", 0x046d, 0xc52b);
        let transport = MockTransport::new()
            .with_ieee1284(other, "MFG:Logitech;MDL:Unifying Receiver;")
            .with_ieee1284(epson_info("usb:001:004"), L220_ID);

        let mut human = Vec::new();
        run_detect(transport.clone(), false, &mut human).expect("debe funcionar");
        let human = String::from_utf8(human).expect("debe ser UTF-8");
        assert!(human.contains("Impresoras Epson detectadas: 1"));
        assert!(human.contains("Fabricante : EPSON"));
        assert!(human.contains("Modelo     : EPSON L220 Series"));
        assert!(human.contains("Puerto     : usb:001:004"));
        assert!(!human.contains("Logitech"));

        let mut json = Vec::new();
        run_detect(transport, true, &mut json).expect("debe funcionar");
        let json: serde_json::Value = serde_json::from_slice(&json).expect("debe ser JSON válido");
        let items = json.as_array().expect("debe ser un array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["port"], "usb:001:004");
        assert_eq!(items[0]["model"], "EPSON L220 Series");
    }

    #[test]
    fn run_detect_reports_read_errors_without_aborting() {
        let transport = MockTransport::new()
            .with_read_error(epson_info("usb:001:004"), "no se pudo abrir usb:001:004")
            .with_ieee1284(epson_info("usb:001:005"), L220_ID);

        let mut json = Vec::new();
        run_detect(transport, true, &mut json).expect("debe funcionar");
        let json: serde_json::Value = serde_json::from_slice(&json).expect("debe ser JSON válido");
        let items = json.as_array().expect("debe ser un array");

        assert_eq!(items.len(), 2);
        assert!(
            items[0]["error"]
                .as_str()
                .is_some_and(|e| e.contains("no se pudo abrir"))
        );
        assert!(items[0]["raw_device_id"].is_null());
        assert!(items[1]["error"].is_null());
        assert_eq!(items[1]["model"], "EPSON L220 Series");
    }

    #[test]
    fn run_detect_handles_no_printers() {
        let mut human = Vec::new();
        run_detect(MockTransport::new(), false, &mut human).expect("debe funcionar");
        assert_eq!(
            String::from_utf8(human).expect("debe ser UTF-8"),
            "No se encontraron impresoras Epson (VID 04b8) conectadas por USB.\n"
        );

        let mut json = Vec::new();
        run_detect(MockTransport::new(), true, &mut json).expect("debe funcionar");
        assert_eq!(String::from_utf8(json).expect("debe ser UTF-8"), "[]\n");
    }

    #[test]
    fn run_detect_propagates_discover_failure() {
        let transport = MockTransport::new().failing_discover("sin acceso al bus USB");
        let mut out = Vec::new();

        let error = run_detect(transport, false, &mut out).expect_err("debe fallar");

        assert!(matches!(
            error,
            CliError::Core(CoreError::Transport(message)) if message == "sin acceso al bus USB"
        ));
        assert!(out.is_empty());
    }

    #[test]
    fn parses_detect_arguments() {
        let cli = Cli::try_parse_from(["oxidink", "detect"]).expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Detect(DetectArgs { json: false })
        ));

        let cli = Cli::try_parse_from(["oxidink", "detect", "--json"]).expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Detect(DetectArgs { json: true })
        ));
    }

    #[test]
    fn rejects_missing_or_unknown_subcommands() {
        assert!(Cli::try_parse_from(["oxidink"]).is_err());
        assert!(Cli::try_parse_from(["oxidink", "reset"]).is_err());
        assert!(Cli::try_parse_from(["oxidink", "detect", "--write"]).is_err());
    }

    #[test]
    fn parses_status_arguments() {
        let cli = Cli::try_parse_from(["oxidink", "status"]).expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Status(StatusArgs { json: false })
        ));

        let cli = Cli::try_parse_from(["oxidink", "status", "--json"]).expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Status(StatusArgs { json: true })
        ));
    }

    #[test]
    fn renders_status_human_output_for_an_online_printer() {
        let report = status_report(Ok(PrinterStatus::from_raw(0x18)));

        let output = render_status_human(&[report]);

        assert_eq!(
            output,
            "Impresoras Epson detectadas: 1\n\n\
             Fabricante : EPSON\n\
             Modelo     : EPSON L220 Series\n\
             Puerto     : usb:001:004\n\
             ID USB     : 04b8:0001\n\
             Estado     : En línea, sin errores (0x18)\n"
        );
    }

    #[test]
    fn renders_status_human_output_with_empty_slots() {
        assert_eq!(
            render_status_human(&[]),
            "No se encontraron impresoras Epson (VID 04b8) conectadas por USB.\n"
        );

        let report = status_report(Ok(PrinterStatus::from_raw(0x38)));
        let output = render_status_human(&[report]);
        assert!(output.contains("Estado     : Sin papel (0x38)\n"));
    }

    #[test]
    fn renders_status_human_output_when_read_fails() {
        let report = status_report(Err("estado no disponible".to_owned()));

        let output = render_status_human(&[report]);

        assert!(output.contains("Fabricante : EPSON\n"));
        assert!(output.contains("Estado     : No disponible: estado no disponible\n"));
    }

    #[test]
    fn describes_status_issues_in_spanish() {
        assert_eq!(
            describe_status(&PrinterStatus::from_raw(0x18)),
            "En línea, sin errores"
        );
        assert_eq!(describe_status(&PrinterStatus::from_raw(0x38)), "Sin papel");
        assert_eq!(describe_status(&PrinterStatus::from_raw(0x10)), "Error");
        assert_eq!(
            describe_status(&PrinterStatus::from_raw(0x08)),
            "No seleccionada"
        );
        assert_eq!(
            describe_status(&PrinterStatus::from_raw(0x00)),
            "Error, No seleccionada"
        );
    }

    #[test]
    fn renders_status_json_output() {
        let report = status_report(Ok(PrinterStatus::from_raw(0x18)));

        let json = render_status_json(&[report]).expect("debe serializar");
        let value: serde_json::Value = serde_json::from_str(&json).expect("debe ser JSON válido");
        let items = value.as_array().expect("debe ser un array");

        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item["port"], "usb:001:004");
        assert_eq!(item["vendor_id"], 0x04b8);
        assert_eq!(item["product_id"], 0x0001);
        assert_eq!(item["manufacturer"], "EPSON");
        assert_eq!(item["model"], "EPSON L220 Series");
        assert_eq!(item["raw_status"], 24);
        assert_eq!(item["selected"], true);
        assert_eq!(item["not_error"], true);
        assert_eq!(item["paper_empty"], false);
        assert!(item["error"].is_null());
    }

    #[test]
    fn renders_status_error_as_null_fields_in_json() {
        let report = status_report(Err("estado no disponible".to_owned()));

        let json = render_status_json(&[report]).expect("debe serializar");
        let value: serde_json::Value = serde_json::from_str(&json).expect("debe ser JSON válido");
        let item = &value.as_array().expect("debe ser un array")[0];

        assert!(item["raw_status"].is_null());
        assert!(item["selected"].is_null());
        assert!(item["not_error"].is_null());
        assert!(item["paper_empty"].is_null());
        assert_eq!(item["error"], "estado no disponible");
    }

    #[test]
    fn renders_empty_status_json_as_empty_array() {
        assert_eq!(render_status_json(&[]).expect("debe serializar"), "[]\n");
    }

    #[test]
    fn run_status_uses_mock_transport_and_reports_each_printer() {
        let working = epson_info("usb:001:004");
        let failing = epson_info("usb:001:005");
        let transport = MockTransport::new()
            .with_ieee1284_and_status(working, L220_ID, 0x18)
            .with_status_error(failing, "estado no disponible");

        let mut human = Vec::new();
        run_status(transport.clone(), false, &mut human).expect("debe funcionar");
        let human = String::from_utf8(human).expect("debe ser UTF-8");
        assert!(human.contains("Impresoras Epson detectadas: 2"));
        assert!(human.contains("Estado     : En línea, sin errores (0x18)"));
        assert!(
            human.contains("Estado     : No disponible: error de transporte: estado no disponible")
        );

        let mut json = Vec::new();
        run_status(transport, true, &mut json).expect("debe funcionar");
        let json: serde_json::Value = serde_json::from_slice(&json).expect("debe ser JSON válido");
        let items = json.as_array().expect("debe ser un array");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["model"], "EPSON L220 Series");
        assert_eq!(items[0]["raw_status"], 24);
        assert!(items[0]["error"].is_null());
        assert!(items[1]["raw_status"].is_null());
        assert_eq!(
            items[1]["error"],
            "error de transporte: estado no disponible"
        );
    }

    #[test]
    fn run_status_handles_no_printers() {
        let mut human = Vec::new();
        run_status(MockTransport::new(), false, &mut human).expect("debe funcionar");
        assert_eq!(
            String::from_utf8(human).expect("debe ser UTF-8"),
            "No se encontraron impresoras Epson (VID 04b8) conectadas por USB.\n"
        );

        let mut json = Vec::new();
        run_status(MockTransport::new(), true, &mut json).expect("debe funcionar");
        assert_eq!(String::from_utf8(json).expect("debe ser UTF-8"), "[]\n");
    }

    #[test]
    fn run_status_propagates_discover_failure() {
        let transport = MockTransport::new().failing_discover("sin acceso al bus USB");
        let mut out = Vec::new();

        let error = run_status(transport, false, &mut out).expect_err("debe fallar");

        assert!(matches!(
            error,
            CliError::Core(CoreError::Transport(message)) if message == "sin acceso al bus USB"
        ));
        assert!(out.is_empty());
    }
}
