// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Interfaz de línea de comandos de Oxidink.
//!
//! Subcomandos disponibles:
//!
//! - `oxidink detect [--json]` y `oxidink status [--json]`: detección y estado
//!   básico de impresoras Epson por USB (solo lectura).
//! - `oxidink backup [--port PUERTO] [--dir CARPETA] [--json]`: lee la EEPROM
//!   completa dos veces, verifica que coinciden y guarda una copia en disco
//!   releída y comprobada (CRC-32). No escribe en la impresora.
//! - `oxidink reset [--port PUERTO] [--dir CARPETA] [--json]`: crea primero una
//!   copia verificada, prepara el plan de reseteo, muestra modelo, puerto,
//!   operación y riesgos, y pide por la entrada estándar la confirmación
//!   explícita (`RESETEAR`) antes de escribir. Nunca se autoconfirma.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand};
use oxidink_backend_epson::EpsonBackend;
use oxidink_core::{
    CoreError, DetectedPrinter, EepromBackup, ExplicitConfirmation, PrinterBackend, PrinterStatus,
    WasteResetEntry, WasteResetOutcome, WasteResetPlan,
};
use oxidink_transport::{Transport, UsbTransport};
use thiserror::Error;

/// Oxidink: alternativa libre a Epson Adjustment Program.
///
/// `oxidink detect` y `oxidink status` consultan impresoras Epson por USB sin
/// escribir. `oxidink backup` guarda una copia verificada de la EEPROM sin
/// escribir en la impresora. `oxidink reset` exige copia de seguridad previa,
/// confirmación explícita por teclado y verificación posterior antes de
/// resetear contadores de tinta residual.
///
/// Oxidink no está afiliado a Seiko Epson Corporation.
#[derive(Debug, Parser)]
#[command(
    name = "oxidink",
    version,
    about = "Alternativa libre a Epson Adjustment Program",
    long_about = "Oxidink es una alternativa libre a Epson Adjustment Program.\n\n\
        `oxidink detect` y `oxidink status` consultan impresoras Epson por USB \
        sin escribir en la impresora. `oxidink backup` guarda una copia de \
        seguridad verificada de la EEPROM sin escribir en la impresora. \
        `oxidink reset` crea primero una copia de seguridad verificada, pide \
        una confirmación explícita por teclado y después escribe y verifica el \
        reseteo del contador de tinta residual.\n\n\
        El reseteo solo pone el contador a cero: no vacía ni sustituye las \
        almohadillas de tinta residual. Uso bajo tu propio riesgo.\n\n\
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
    /// Guarda una copia de seguridad verificada de la EEPROM (no escribe en la impresora)
    Backup(BackupArgs),
    /// Resetea el contador de tinta residual (pide confirmación explícita)
    Reset(ResetArgs),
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

/// Opciones de `oxidink backup`.
#[derive(Debug, Clone, Args)]
pub struct BackupArgs {
    /// Puerto USB de la impresora si hay más de una detectada
    #[arg(long, value_name = "PUERTO")]
    pub port: Option<String>,
    /// Carpeta donde guardar la copia (por defecto, la carpeta de datos del usuario)
    #[arg(long, value_name = "CARPETA")]
    pub dir: Option<PathBuf>,
    /// Muestra el resultado en JSON
    #[arg(long)]
    pub json: bool,
}

/// Opciones de `oxidink reset`.
///
/// No existe ninguna opción para saltar la confirmación ni para confirmar de
/// forma automática (véase `docs/SAFETY.md`).
#[derive(Debug, Clone, Args)]
pub struct ResetArgs {
    /// Puerto USB de la impresora si hay más de una detectada
    #[arg(long, value_name = "PUERTO")]
    pub port: Option<String>,
    /// Carpeta donde guardar la copia de seguridad previa
    #[arg(long, value_name = "CARPETA")]
    pub dir: Option<PathBuf>,
    /// Muestra el resultado final en JSON (la confirmación se pide por teclado)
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

    /// Error al leer de la entrada estándar o escribir en la salida.
    #[error("error de entrada/salida: {0}")]
    Io(#[from] io::Error),

    /// Error al serializar el resultado en JSON.
    #[error("error al serializar el resultado en JSON: {0}")]
    Json(#[from] serde_json::Error),

    /// Error de uso o selección de impresora con un mensaje claro.
    #[error("{0}")]
    Message(String),
}

/// Ejecuta la CLI usando el transporte USB real.
///
/// # Errors
///
/// Devuelve [`CliError`] si falla la enumeración USB, la operación solicitada,
/// la confirmación o la escritura en la salida estándar.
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
        Commands::Backup(args) => {
            let stdout = io::stdout();
            let mut out = stdout.lock();
            run_backup(
                UsbTransport::new(),
                args.port.as_deref(),
                args.dir.as_deref(),
                args.json,
                &mut out,
            )
        }
        Commands::Reset(args) => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            let stderr = io::stderr();
            let mut input = stdin.lock();
            let mut out = stdout.lock();
            let mut err = stderr.lock();
            run_reset(
                UsbTransport::new(),
                args.port.as_deref(),
                args.dir.as_deref(),
                args.json,
                &mut input,
                &mut out,
                &mut err,
            )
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

/// Construye el backend Epson con la carpeta de copias indicada o la
/// predeterminada.
fn epson_backend<T: Transport>(transport: T, dir: Option<&Path>) -> EpsonBackend<T> {
    match dir {
        Some(dir) => EpsonBackend::with_backup_dir(transport, dir),
        None => EpsonBackend::new(transport),
    }
}

/// Detecta las impresoras Epson y selecciona una por puerto o, si solo hay
/// una, la única disponible.
fn select_printer<T: Transport>(
    backend: &EpsonBackend<T>,
    port: Option<&str>,
) -> Result<DetectedPrinter, CliError> {
    let printers = backend.detect()?;
    if printers.is_empty() {
        return Err(CliError::Message(
            "no se encontraron impresoras Epson (VID 04b8) conectadas por USB".to_owned(),
        ));
    }

    if let Some(port) = port {
        let available: Vec<String> = printers
            .iter()
            .map(|printer| printer.port.clone())
            .collect();
        return printers
            .into_iter()
            .find(|printer| printer.port == port)
            .ok_or_else(|| {
                CliError::Message(format!(
                    "no se encontró ninguna impresora Epson en el puerto {port} (puertos detectados: {})",
                    available.join(", ")
                ))
            });
    }

    if printers.len() == 1
        && let Some(printer) = printers.first()
    {
        return Ok(printer.clone());
    }

    let ports: Vec<&str> = printers
        .iter()
        .map(|printer| printer.port.as_str())
        .collect();
    Err(CliError::Message(format!(
        "hay {} impresoras Epson detectadas; indica el puerto con --port (puertos: {})",
        printers.len(),
        ports.join(", ")
    )))
}

/// Ejecuta `backup` sobre el transporte indicado: lee la EEPROM completa dos
/// veces, verifica que ambas lecturas coinciden y guarda una copia en disco
/// releída y comprobada.
///
/// No escribe en la impresora.
///
/// # Errors
///
/// Devuelve [`CliError`] si falla la detección, la lectura, la verificación, el
/// guardado de la copia o la salida.
pub fn run_backup<T, W>(
    transport: T,
    port: Option<&str>,
    dir: Option<&Path>,
    json: bool,
    out: &mut W,
) -> Result<(), CliError>
where
    T: Transport,
    W: Write + ?Sized,
{
    let backend = epson_backend(transport, dir);
    let printer = select_printer(&backend, port)?;
    let backup = backend.backup_eeprom(&printer)?;
    let rendered = if json {
        render_backup_json(&backup)?
    } else {
        render_backup_human(&backup)
    };
    out.write_all(rendered.as_bytes())?;
    out.flush()?;
    Ok(())
}

/// Ejecuta `reset` sobre el transporte indicado.
///
/// El flujo es siempre el mismo: copia de seguridad verificada de la EEPROM,
/// preparación del plan sin escribir, presentación del modelo, puerto,
/// operación, cambios y riesgos, lectura de la confirmación explícita por
/// `input`, y solo entonces escritura con verificación posterior. Cualquier
/// respuesta distinta de `RESETEAR` (o el fin de entrada) cancela sin escribir.
///
/// # Errors
///
/// Devuelve [`CliError`] si falla la detección, el respaldo, la preparación, la
/// lectura de la confirmación, la escritura, la verificación o la salida.
#[allow(clippy::too_many_arguments)]
pub fn run_reset<T, R, W, E>(
    transport: T,
    port: Option<&str>,
    dir: Option<&Path>,
    json: bool,
    input: &mut R,
    out: &mut W,
    err: &mut E,
) -> Result<(), CliError>
where
    T: Transport,
    R: BufRead + ?Sized,
    W: Write + ?Sized,
    E: Write + ?Sized,
{
    let backend = epson_backend(transport, dir);
    let printer = select_printer(&backend, port)?;
    let backup = backend.backup_eeprom(&printer)?;
    let plan = backend.prepare_waste_reset(&printer, &backup)?;

    let prompt = render_reset_prompt(&plan);
    if json {
        err.write_all(prompt.as_bytes())?;
        err.flush()?;
    } else {
        out.write_all(prompt.as_bytes())?;
        out.flush()?;
    }

    let mut line = String::new();
    let read = input.read_line(&mut line)?;
    let confirmation = if read == 0 {
        None
    } else {
        ExplicitConfirmation::from_user_input(&line)
    };

    let rendered = match confirmation {
        Some(confirmation) => {
            let outcome = backend.reset_waste_counter(&printer, &backup, &plan, &confirmation)?;
            if json {
                render_reset_outcome_json(&plan, &outcome)?
            } else {
                render_reset_outcome_human(&plan, &outcome)
            }
        }
        None => {
            if json {
                render_reset_cancelled_json(&plan)?
            } else {
                render_reset_cancelled_human(&plan)
            }
        }
    };
    out.write_all(rendered.as_bytes())?;
    out.flush()?;
    Ok(())
}

/// Renderiza el resumen de una copia de seguridad en texto legible.
#[must_use]
pub fn render_backup_human(backup: &EepromBackup) -> String {
    format!(
        "Copia de seguridad de la EEPROM completada y verificada.\n\
         Modelo     : {}\n\
         Puerto     : {}\n\
         Rango      : {:#06x}..={:#06x} ({} bytes)\n\
         CRC-32     : {:#010x}\n\
         Archivo    : {}\n\
         No se escribió nada en la impresora.\n",
        backup.model,
        backup.port,
        backup.start,
        backup.end,
        backup.bytes.len(),
        backup.checksum,
        backup.path.display()
    )
}

/// Renderiza el resumen de una copia de seguridad como objeto JSON.
///
/// # Errors
///
/// Devuelve un error de `serde_json` si la serialización falla (no debería
/// ocurrir con estos tipos).
pub fn render_backup_json(backup: &EepromBackup) -> Result<String, serde_json::Error> {
    let value = serde_json::json!({
        "model": &backup.model,
        "port": &backup.port,
        "start": backup.start,
        "end": backup.end,
        "length": backup.bytes.len(),
        "checksum": format!("{:#010x}", backup.checksum),
        "path": backup.path.display().to_string(),
    });
    let mut json = serde_json::to_string_pretty(&value)?;
    json.push('\n');
    Ok(json)
}

/// Texto que se muestra antes de pedir la confirmación explícita del reseteo.
#[must_use]
pub fn render_reset_prompt(plan: &WasteResetPlan) -> String {
    let mut text = format!(
        "Se va a resetear el contador de tinta residual.\n\n\
         Modelo      : {}\n\
         Puerto      : {}\n\
         Operación   : {}\n\
         Copia previa: {} (CRC-32 {:#010x}, verificada)\n\n",
        plan.model,
        plan.port,
        plan.description,
        plan.backup_path.display(),
        plan.backup_checksum
    );

    let pending: Vec<&WasteResetEntry> = plan.pending().collect();
    if pending.is_empty() {
        text.push_str(
            "Cambios pendientes: ninguno (todos los valores ya coinciden con el objetivo).\n",
        );
    } else {
        text.push_str(&format!("Cambios que se escribirán ({}):\n", pending.len()));
        for entry in pending {
            text.push_str(&format!(
                "  {:#06x}: {:#04x} -> {:#04x}\n",
                entry.address, entry.current, entry.target
            ));
        }
    }

    text.push_str(
        "\nRiesgos:\n\
         - El reseteo solo pone el contador a cero: NO vacía ni sustituye las almohadillas ni el depósito de tinta residual.\n\
         - Si las almohadillas están saturadas, seguir imprimiendo puede provocar derrames de tinta, manchas, fallos eléctricos o daños a la impresora o al entorno.\n\
         - El mantenimiento físico debe realizarlo personal cualificado.\n\
         - Oxidink se ofrece bajo tu propio riesgo y no está afiliado a Seiko Epson Corporation.\n\n",
    );
    text.push_str(&format!(
        "Para confirmar la escritura, escribe exactamente {} y pulsa Intro.\n\
         Cualquier otra respuesta cancela la operación sin escribir en la impresora.\n\
         Confirmación: ",
        ExplicitConfirmation::PHRASE
    ));
    text
}

/// Renderiza el resultado verificado de un reseteo en texto legible.
#[must_use]
pub fn render_reset_outcome_human(plan: &WasteResetPlan, outcome: &WasteResetOutcome) -> String {
    let mut text = format!(
        "\nReseteo de contadores completado y verificado.\n\
         Modelo      : {}\n\
         Puerto      : {}\n\
         Operación   : {}\n\
         Copia previa: {} (CRC-32 {:#010x})\n",
        outcome.model,
        outcome.port,
        plan.description,
        outcome.backup_path.display(),
        outcome.backup_checksum
    );

    if outcome.written.is_empty() {
        text.push_str("Bytes escritos: ninguno (no había cambios pendientes).\n");
    } else {
        text.push_str(&format!("Bytes escritos ({}):\n", outcome.written.len()));
        for entry in plan.pending() {
            text.push_str(&format!(
                "  {:#06x}: {:#04x} -> {:#04x}\n",
                entry.address, entry.current, entry.target
            ));
        }
    }

    text.push_str("Verificación posterior (todas las direcciones):\n");
    for (address, value) in &outcome.final_values {
        text.push_str(&format!("  {address:#06x} = {value:#04x}\n"));
    }
    text.push_str(
        "Recuerda: el reseteo solo pone el contador a cero; no vacía las almohadillas de tinta residual.\n",
    );
    text
}

/// Renderiza la cancelación del reseteo en texto legible.
#[must_use]
pub fn render_reset_cancelled_human(plan: &WasteResetPlan) -> String {
    format!(
        "\nReseteo cancelado: no se escribió nada en la impresora.\n\
         Modelo      : {}\n\
         Puerto      : {}\n\
         Copia previa: {} (CRC-32 {:#010x}, conservada)\n",
        plan.model,
        plan.port,
        plan.backup_path.display(),
        plan.backup_checksum
    )
}

/// Renderiza el resultado verificado de un reseteo como objeto JSON.
///
/// # Errors
///
/// Devuelve un error de `serde_json` si la serialización falla (no debería
/// ocurrir con estos tipos).
pub fn render_reset_outcome_json(
    plan: &WasteResetPlan,
    outcome: &WasteResetOutcome,
) -> Result<String, serde_json::Error> {
    let written: Vec<serde_json::Value> = outcome
        .written
        .iter()
        .map(|&(address, value)| serde_json::json!({ "address": address, "value": value }))
        .collect();
    let final_values: Vec<serde_json::Value> = outcome
        .final_values
        .iter()
        .map(|&(address, value)| serde_json::json!({ "address": address, "value": value }))
        .collect();
    let value = serde_json::json!({
        "cancelled": false,
        "model": &outcome.model,
        "port": &outcome.port,
        "description": &plan.description,
        "backup_path": outcome.backup_path.display().to_string(),
        "backup_checksum": format!("{:#010x}", outcome.backup_checksum),
        "written": written,
        "final_values": final_values,
    });
    let mut json = serde_json::to_string_pretty(&value)?;
    json.push('\n');
    Ok(json)
}

/// Renderiza la cancelación del reseteo como objeto JSON.
///
/// # Errors
///
/// Devuelve un error de `serde_json` si la serialización falla (no debería
/// ocurrir con estos tipos).
pub fn render_reset_cancelled_json(plan: &WasteResetPlan) -> Result<String, serde_json::Error> {
    let value = serde_json::json!({
        "cancelled": true,
        "model": &plan.model,
        "port": &plan.port,
        "description": &plan.description,
        "backup_path": plan.backup_path.display().to_string(),
        "backup_checksum": format!("{:#010x}", plan.backup_checksum),
        "written": [],
        "final_values": [],
    });
    let mut json = serde_json::to_string_pretty(&value)?;
    json.push('\n');
    Ok(json)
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
        assert!(Cli::try_parse_from(["oxidink", "erase"]).is_err());
        assert!(Cli::try_parse_from(["oxidink", "detect", "--write"]).is_err());
        assert!(Cli::try_parse_from(["oxidink", "reset", "--force"]).is_err());
        assert!(Cli::try_parse_from(["oxidink", "reset", "--yes"]).is_err());
        assert!(Cli::try_parse_from(["oxidink", "backup", "--write"]).is_err());
    }

    #[test]
    fn parses_backup_arguments() {
        let cli = Cli::try_parse_from(["oxidink", "backup"]).expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Backup(BackupArgs {
                port: None,
                dir: None,
                json: false
            })
        ));

        let cli = Cli::try_parse_from([
            "oxidink",
            "backup",
            "--port",
            "usb:001:004",
            "--dir",
            "copias",
            "--json",
        ])
        .expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Backup(BackupArgs {
                port: Some(port),
                dir: Some(dir),
                json: true
            }) if port == "usb:001:004" && dir.as_path() == std::path::Path::new("copias")
        ));
    }

    #[test]
    fn parses_reset_arguments_without_confirmation_flags() {
        let cli = Cli::try_parse_from(["oxidink", "reset"]).expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Reset(ResetArgs {
                port: None,
                dir: None,
                json: false
            })
        ));

        let cli = Cli::try_parse_from([
            "oxidink",
            "reset",
            "--port",
            "usb:001:004",
            "--dir",
            "copias",
            "--json",
        ])
        .expect("debe parsear");
        assert!(matches!(
            cli.command,
            Commands::Reset(ResetArgs {
                port: Some(port),
                dir: Some(dir),
                json: true
            }) if port == "usb:001:004" && dir.as_path() == std::path::Path::new("copias")
        ));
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

    const L3210_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L3210 Series;CLS:PRINTER;DES:EPSON L3210 Series;";
    const L3210_PORT: &str = "usb:001:004";

    fn l3210_info(port: &str) -> UsbDeviceInfo {
        let mut info = UsbDeviceInfo::new(port, 0x04b8, 0x1188);
        info.manufacturer = Some("SEIKO EPSON CORP.".to_owned());
        info.product = Some("USB Printer".to_owned());
        info
    }

    fn l3210_memory() -> Vec<u8> {
        let mut memory = vec![0u8; 0x800];
        memory[0x001c] = 0x12;
        memory[0x0030] = 0x8d;
        memory[0x0031] = 0x05;
        memory[0x0034] = 0xef;
        memory[0x0035] = 0x07;
        memory[0x0036] = 0x5e;
        memory[0x0037] = 0x5e;
        memory[0x00fc] = 0xd2;
        memory[0x00ff] = 0x5e;
        memory[0x0100] = 0xa5;
        memory
    }

    fn l3210_transport(port: &str, memory: Vec<u8>) -> MockTransport {
        MockTransport::new().with_eeprom(l3210_info(port), L3210_ID, 0x364a, b"Nbsjcbzb", memory)
    }

    fn pending_l3210_changes() -> Vec<(u16, u8)> {
        vec![
            (0x001c, 0x00),
            (0x0034, 0x00),
            (0x0035, 0x00),
            (0x0030, 0x00),
            (0x0031, 0x00),
            (0x00fc, 0x00),
        ]
    }

    #[test]
    fn run_backup_saves_a_verified_copy_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let mut out = Vec::new();

        run_backup(transport.clone(), None, Some(dir.path()), false, &mut out)
            .expect("el respaldo debe funcionar");

        let text = String::from_utf8(out).expect("UTF-8");
        assert!(text.contains("Copia de seguridad de la EEPROM completada y verificada."));
        assert!(text.contains("Modelo     : EPSON L3210 Series"));
        assert!(text.contains("Puerto     : usb:001:004"));
        assert!(text.contains("Rango      : 0x0000..=0x07ff (2048 bytes)"));
        assert!(text.contains("No se escribió nada en la impresora."));
        assert_eq!(transport.eeprom_read_count(L3210_PORT), 4096);
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
        let files: Vec<_> = std::fs::read_dir(dir.path()).expect("carpeta").collect();
        assert_eq!(files.len(), 1);
        let path = files[0].as_ref().expect("entrada").path();
        assert_eq!(std::fs::read(&path).expect("copia"), l3210_memory());
    }

    #[test]
    fn run_backup_json_contains_path_checksum_and_length() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let mut out = Vec::new();

        run_backup(transport, None, Some(dir.path()), true, &mut out)
            .expect("el respaldo debe funcionar");

        let value: serde_json::Value = serde_json::from_slice(&out).expect("debe ser JSON válido");
        assert_eq!(value["model"], "EPSON L3210 Series");
        assert_eq!(value["port"], L3210_PORT);
        assert_eq!(value["start"], 0);
        assert_eq!(value["end"], 2047);
        assert_eq!(value["length"], 2048);
        assert_eq!(
            value["checksum"],
            format!("{:#010x}", crc32fast::hash(&l3210_memory()))
        );
        let path = value["path"].as_str().expect("ruta");
        assert_eq!(std::fs::read(path).expect("copia"), l3210_memory());
    }

    #[test]
    fn backup_and_reset_require_port_when_multiple_printers_exist() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport("usb:001:004", l3210_memory()).with_eeprom(
            l3210_info("usb:001:005"),
            L3210_ID,
            0x364a,
            b"Nbsjcbzb",
            l3210_memory(),
        );
        let mut out = Vec::new();

        let error = run_backup(transport.clone(), None, Some(dir.path()), false, &mut out)
            .expect_err("debe pedir el puerto");
        assert!(matches!(
            error,
            CliError::Message(message) if message.contains("--port") && message.contains("usb:001:005")
        ));
        assert!(out.is_empty());

        run_backup(
            transport,
            Some("usb:001:005"),
            Some(dir.path()),
            false,
            &mut out,
        )
        .expect("con --port debe funcionar");
        assert!(
            String::from_utf8(out)
                .expect("UTF-8")
                .contains("Puerto     : usb:001:005")
        );
        assert_eq!(std::fs::read_dir(dir.path()).expect("carpeta").count(), 1);
    }

    #[test]
    fn backup_reports_when_no_printer_or_port_is_found() {
        let mut out = Vec::new();
        let error = run_backup(MockTransport::new(), None, None, false, &mut out)
            .expect_err("sin impresoras debe fallar");
        assert!(matches!(
            error,
            CliError::Message(message) if message.contains("no se encontraron impresoras Epson")
        ));

        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let error = run_backup(transport, Some("usb:001:099"), None, false, &mut out)
            .expect_err("puerto inexistente debe fallar");
        assert!(matches!(
            error,
            CliError::Message(message) if message.contains("usb:001:099") && message.contains("usb:001:004")
        ));
    }

    #[test]
    fn reset_requires_exact_confirmation_and_cancels_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let backend = EpsonBackend::with_backup_dir(transport.clone(), dir.path());
        let printers = backend.detect().expect("detect");
        let backup = backend.backup_eeprom(&printers[0]).expect("respaldo");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan");
        let prompt = render_reset_prompt(&plan);
        assert!(prompt.contains("El reseteo solo pone el contador a cero"));
        assert!(prompt.contains("NO vacía ni sustituye las almohadillas"));
        assert!(prompt.contains("escribe exactamente RESETEAR"));
        assert!(prompt.contains("Modelo      : EPSON L3210 Series"));
        assert!(prompt.contains("Puerto      : usb:001:004"));
        assert!(prompt.contains("0x001c: 0x12 -> 0x00"));
        assert!(prompt.contains(&backup.path.display().to_string()));

        for answer in ["si\n", "RESETEAR!\n", "resetear\n", "", "\n"] {
            let mut input = answer.as_bytes();
            let mut out = Vec::new();
            let mut err = Vec::new();
            run_reset(
                transport.clone(),
                None,
                Some(dir.path()),
                false,
                &mut input,
                &mut out,
                &mut err,
            )
            .expect("cancelar no es un error");
            let text = String::from_utf8(out).expect("UTF-8");
            assert!(text.contains("Reseteo cancelado: no se escribió nada en la impresora."));
            assert!(text.contains("conservada"));
            assert!(err.is_empty(), "sin --json no escribe en stderr");
        }

        assert!(
            transport.eeprom_write_log(L3210_PORT).is_empty(),
            "ninguna respuesta inválida debe escribir"
        );
        assert_eq!(transport.eeprom_bytes(L3210_PORT), Some(l3210_memory()));
        // Una copia para el plan y otra por cada intento de cancelación.
        assert_eq!(std::fs::read_dir(dir.path()).expect("carpeta").count(), 6);
    }

    #[test]
    fn reset_with_explicit_confirmation_writes_verifies_and_reports() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let mut input = "RESETEAR\n".as_bytes();
        let mut out = Vec::new();
        let mut err = Vec::new();

        run_reset(
            transport.clone(),
            None,
            Some(dir.path()),
            false,
            &mut input,
            &mut out,
            &mut err,
        )
        .expect("el reseteo debe funcionar");

        let text = String::from_utf8(out).expect("UTF-8");
        assert!(text.contains("Se va a resetear el contador de tinta residual."));
        assert!(text.contains("Confirmación: "));
        assert!(text.contains("Reseteo de contadores completado y verificado."));
        assert!(text.contains("Bytes escritos (6):"));
        assert!(text.contains("0x001c: 0x12 -> 0x00"));
        assert!(text.contains("Verificación posterior (todas las direcciones):"));
        assert!(text.contains("0x001c = 0x00"));
        assert!(text.contains("0x00ff = 0x5e"));
        assert!(text.contains("no vacía las almohadillas"));
        assert!(err.is_empty());

        assert_eq!(
            transport.eeprom_write_log(L3210_PORT),
            pending_l3210_changes()
        );
        let memory = transport
            .eeprom_bytes(L3210_PORT)
            .expect("memoria simulada");
        for &(address, value) in &pending_l3210_changes() {
            assert_eq!(memory[usize::from(address)], value);
        }
        assert_eq!(memory[0x0100], 0xa5);
        assert_eq!(std::fs::read_dir(dir.path()).expect("carpeta").count(), 1);
    }

    #[test]
    fn reset_json_keeps_prompt_on_stderr_and_result_on_stdout() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let mut input = "RESETEAR\n".as_bytes();
        let mut out = Vec::new();
        let mut err = Vec::new();

        run_reset(
            transport.clone(),
            None,
            Some(dir.path()),
            true,
            &mut input,
            &mut out,
            &mut err,
        )
        .expect("el reseteo JSON debe funcionar");

        let prompt = String::from_utf8(err).expect("UTF-8");
        assert!(prompt.contains("NO vacía ni sustituye las almohadillas"));
        assert!(prompt.contains("Confirmación: "));
        let value: serde_json::Value =
            serde_json::from_slice(&out).expect("stdout debe ser JSON válido");
        assert_eq!(value["cancelled"], false);
        assert_eq!(value["model"], "EPSON L3210 Series");
        assert_eq!(value["port"], L3210_PORT);
        assert!(value["backup_path"].as_str().is_some());
        let written = value["written"].as_array().expect("lista de escrituras");
        assert_eq!(written.len(), 6);
        assert_eq!(written[0]["address"], 0x001c);
        assert_eq!(written[0]["value"], 0);
        let final_values = value["final_values"].as_array().expect("valores finales");
        assert_eq!(final_values.len(), 14);
        assert_eq!(
            transport.eeprom_write_log(L3210_PORT),
            pending_l3210_changes()
        );
    }

    #[test]
    fn reset_json_reports_cancellation_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(L3210_PORT, l3210_memory());
        let mut input = "no\n".as_bytes();
        let mut out = Vec::new();
        let mut err = Vec::new();

        run_reset(
            transport.clone(),
            None,
            Some(dir.path()),
            true,
            &mut input,
            &mut out,
            &mut err,
        )
        .expect("cancelar no es un error");

        assert!(
            String::from_utf8(err)
                .expect("UTF-8")
                .contains("Confirmación: ")
        );
        let value: serde_json::Value =
            serde_json::from_slice(&out).expect("stdout debe ser JSON válido");
        assert_eq!(value["cancelled"], true);
        assert_eq!(value["written"].as_array().expect("array").len(), 0);
        assert_eq!(value["final_values"].as_array().expect("array").len(), 0);
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
        assert_eq!(transport.eeprom_bytes(L3210_PORT), Some(l3210_memory()));
    }

    #[test]
    fn reset_propagates_backend_errors_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        // La L220 no tiene especificación verificada de EEPROM.
        let transport = MockTransport::new().with_ieee1284(l3210_info(L3210_PORT), L220_ID);
        let mut input = "RESETEAR\n".as_bytes();
        let mut out = Vec::new();
        let mut err = Vec::new();

        let error = run_reset(
            transport,
            None,
            Some(dir.path()),
            false,
            &mut input,
            &mut out,
            &mut err,
        )
        .expect_err("la L220 no puede resetearse");

        assert!(matches!(error, CliError::Core(CoreError::Model(_))));
        assert!(out.is_empty());
    }
}
