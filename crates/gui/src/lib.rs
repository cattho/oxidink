// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Interfaz gráfica de Oxidink (Fase 2: respaldo y reseteo).
//!
//! La aplicación arranca y busca impresoras Epson por USB sin pedir comandos
//! al usuario. Muestra el estado básico de solo lectura de la Fase 1 y añade
//! dos operaciones de la Fase 2:
//!
//! - **Copia de seguridad verificada** de la EEPROM completa: doble lectura
//!   coincidente, archivo nuevo en disco, relectura y CRC-32. No escribe en la
//!   impresora.
//! - **Reseteo del contador de tinta residual**: exige una copia previa
//!   verificada, muestra modelo, puerto, operación, cambios y riesgos, pide
//!   escribir exactamente `RESETEAR` y después escribe solo los bytes
//!   necesarios, verifica y revierte si algo falla.
//!
//! Ninguna operación se autoconfirma y el reseteo no vacía las almohadillas de
//! tinta residual. Véase `docs/SAFETY.md`.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Color32, CornerRadius, FontId, Frame, Layout, RichText, Stroke, Vec2};
use oxidink_backend_epson::EpsonBackend;
use oxidink_core::{
    DetectedPrinter, EepromBackup, ExplicitConfirmation, PrinterBackend, PrinterStatus,
    WasteResetOutcome, WasteResetPlan,
};
use oxidink_transport::{Transport, UsbTransport};

/// Azul principal de la interfaz.
const ACCENT: Color32 = Color32::from_rgb(11, 92, 173);
/// Fondo general de la ventana.
const BG: Color32 = Color32::from_rgb(244, 247, 251);
/// Fondo de tarjetas y paneles.
const CARD_BG: Color32 = Color32::from_rgb(255, 255, 255);
/// Color de bordes y separadores.
const BORDER: Color32 = Color32::from_rgb(214, 222, 233);
/// Color del texto principal.
const TEXT: Color32 = Color32::from_rgb(28, 39, 54);
/// Color del texto secundario.
const MUTED: Color32 = Color32::from_rgb(95, 108, 124);
/// Color de estado correcto.
const SUCCESS: Color32 = Color32::from_rgb(22, 120, 72);
/// Fondo de la insignia de estado correcto.
const SUCCESS_BG: Color32 = Color32::from_rgb(228, 245, 235);
/// Color de error.
const ERROR: Color32 = Color32::from_rgb(170, 38, 38);
/// Fondo de las tarjetas de error.
const ERROR_BG: Color32 = Color32::from_rgb(253, 237, 237);
/// Borde de las tarjetas de error.
const ERROR_BORDER: Color32 = Color32::from_rgb(240, 198, 198);

/// Impresora detectada junto con el resultado de su lectura de estado.
#[derive(Debug, Clone)]
struct PrinterEntry {
    printer: DetectedPrinter,
    status: Result<PrinterStatus, String>,
}

/// Resultado de una búsqueda de impresoras, con el estado ya leído y los
/// errores convertidos a texto para mostrarlos en la interfaz.
type ScanResult = Result<Vec<PrinterEntry>, String>;

/// Operación en segundo plano en curso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Backup,
    PrepareReset,
    Reset,
}

impl JobKind {
    fn label(self) -> &'static str {
        match self {
            Self::Backup => "Leyendo la EEPROM dos veces y guardando la copia verificada...",
            Self::PrepareReset => {
                "Creando la copia de seguridad y preparando el plan de reseteo..."
            }
            Self::Reset => "Escribiendo los cambios y verificando la EEPROM...",
        }
    }
}

/// Resultado enviado desde el hilo de una operación en segundo plano.
#[derive(Debug)]
enum JobOutcome {
    Backup(Result<EepromBackup, String>),
    Prepare(
        DetectedPrinter,
        Result<Box<(EepromBackup, WasteResetPlan)>, String>,
    ),
    Reset(Result<WasteResetOutcome, String>),
}

/// Trabajo en segundo plano que la interfaz sondea en cada fotograma.
struct Job {
    kind: JobKind,
    receiver: Receiver<JobOutcome>,
}

/// Último resultado que se muestra en la interfaz.
#[derive(Debug, Clone)]
enum Report {
    Backup(EepromBackup),
    Reset(WasteResetOutcome),
    Error(String),
}

/// Acción solicitada desde la tarjeta de una impresora.
#[derive(Debug, Clone)]
enum CardAction {
    Backup(DetectedPrinter),
    PrepareReset(DetectedPrinter),
}

/// Datos de la confirmación explícita del reseteo que se muestran en pantalla.
#[derive(Debug, Clone)]
struct ResetDialog {
    printer: DetectedPrinter,
    backup: EepromBackup,
    plan: WasteResetPlan,
    input: String,
}

/// Comprueba que el texto escrito por la persona usuaria coincide exactamente
/// con la frase de confirmación (se ignoran solo espacios exteriores).
fn confirmation_phrase_is_valid(input: &str) -> bool {
    ExplicitConfirmation::from_user_input(input).is_some()
}

/// Crea una copia de seguridad verificada de la EEPROM sin escribir en la
/// impresora.
fn backup_with<T: Transport>(
    backend: &EpsonBackend<T>,
    printer: &DetectedPrinter,
) -> Result<EepromBackup, String> {
    backend
        .backup_eeprom(printer)
        .map_err(|error| error.to_string())
}

/// Crea primero la copia de seguridad verificada y prepara el plan de reseteo
/// sin escribir en la EEPROM.
fn prepare_reset_with<T: Transport>(
    backend: &EpsonBackend<T>,
    printer: &DetectedPrinter,
) -> Result<(EepromBackup, WasteResetPlan), String> {
    let backup = backup_with(backend, printer)?;
    let plan = backend
        .prepare_waste_reset(printer, &backup)
        .map_err(|error| error.to_string())?;
    Ok((backup, plan))
}

/// Ejecuta el reseteo solo si `input` contiene exactamente la frase de
/// confirmación; si no, devuelve un error sin escribir.
fn execute_reset_with<T: Transport>(
    backend: &EpsonBackend<T>,
    printer: &DetectedPrinter,
    backup: &EepromBackup,
    plan: &WasteResetPlan,
    input: &str,
) -> Result<WasteResetOutcome, String> {
    let confirmation = ExplicitConfirmation::from_user_input(input).ok_or_else(|| {
        format!(
            "la confirmación no es válida: escribe exactamente {} para resetear",
            ExplicitConfirmation::PHRASE
        )
    })?;
    backend
        .reset_waste_counter(printer, backup, plan, &confirmation)
        .map_err(|error| error.to_string())
}

/// Ejecuta la detección de impresoras y la lectura del estado básico con el
/// transporte indicado. Ambas operaciones son de solo lectura.
fn scan_with<T: Transport>(transport: T) -> ScanResult {
    let backend = EpsonBackend::new(transport);
    let printers = backend.detect().map_err(|error| error.to_string())?;

    Ok(printers
        .into_iter()
        .map(|printer| {
            let status = backend
                .read_status(&printer)
                .map_err(|error| error.to_string());
            PrinterEntry { printer, status }
        })
        .collect())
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

/// Texto y color para mostrar el resultado de la lectura de estado.
fn status_text(status: &Result<PrinterStatus, String>) -> (String, Color32) {
    match status {
        Ok(status) => (
            format!("{} (0x{:02x})", describe_status(status), status.raw),
            if status.is_ok() { SUCCESS } else { ERROR },
        ),
        Err(error) => (format!("No disponible: {error}"), ERROR),
    }
}

/// Formatea un Vendor ID y un Product ID como `04b8:0001`.
fn usb_id_label(vendor_id: Option<u16>, product_id: Option<u16>) -> String {
    match (vendor_id, product_id) {
        (Some(vendor), Some(product)) => format!("{vendor:04x}:{product:04x}"),
        _ => "(desconocido)".to_owned(),
    }
}

/// Devuelve el texto indicado o `(desconocido)` si falta o está vacío.
fn display_text(value: Option<&str>) -> &str {
    match value {
        Some(text) if !text.trim().is_empty() => text,
        _ => "(desconocido)",
    }
}

/// Genera el icono de la ventana (un anillo blanco sobre fondo azul).
fn app_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    const HALF: f32 = 31.5;
    const CORNER: f32 = 14.0;
    const RING_RADIUS: f32 = 18.0;
    const RING_HALF_WIDTH: f32 = 5.5;

    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - HALF;
            let dy = y as f32 - HALF;

            // Cuadrado con esquinas redondeadas: distancia con signo al borde.
            let qx = (dx.abs() - (HALF - CORNER)).max(0.0);
            let qy = (dy.abs() - (HALF - CORNER)).max(0.0);
            let alpha = (1.0 - ((qx * qx + qy * qy).sqrt() - CORNER)).clamp(0.0, 1.0);

            // Anillo blanco centrado.
            let distance = (dx * dx + dy * dy).sqrt();
            let ring = (RING_HALF_WIDTH - (distance - RING_RADIUS).abs()).clamp(0.0, 1.0);

            let index = ((y * SIZE + x) * 4) as usize;
            rgba[index] = (11.0 + (255.0 - 11.0) * ring).round() as u8;
            rgba[index + 1] = (92.0 + (255.0 - 92.0) * ring).round() as u8;
            rgba[index + 2] = (173.0 + (255.0 - 173.0) * ring).round() as u8;
            rgba[index + 3] = (alpha * 255.0).round() as u8;
        }
    }

    egui::IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

/// Aplicación gráfica de Oxidink.
pub struct OxidinkApp {
    printers: Vec<PrinterEntry>,
    scan_error: Option<String>,
    scan: Option<Receiver<ScanResult>>,
    has_scanned: bool,
    job: Option<Job>,
    report: Option<Report>,
    reset_dialog: Option<ResetDialog>,
}

impl OxidinkApp {
    /// Crea la aplicación y lanza la primera búsqueda de impresoras.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);

        let mut app = Self {
            printers: Vec::new(),
            scan_error: None,
            scan: None,
            has_scanned: false,
            job: None,
            report: None,
            reset_dialog: None,
        };
        app.start_scan();
        app
    }

    /// Opciones nativas de la ventana (título, tamaño, icono y centrado).
    #[must_use]
    pub fn native_options() -> eframe::NativeOptions {
        let viewport = egui::ViewportBuilder::default()
            .with_title("Oxidink")
            .with_app_id("oxidink")
            .with_inner_size([820.0, 660.0])
            .with_min_inner_size([560.0, 440.0])
            .with_icon(app_icon());

        eframe::NativeOptions {
            viewport,
            centered: true,
            ..Default::default()
        }
    }

    fn is_scanning(&self) -> bool {
        self.scan.is_some()
    }

    fn start_scan(&mut self) {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let result = scan_with(UsbTransport::new());
            let _ = sender.send(result);
        });
        self.scan = Some(receiver);
        self.scan_error = None;
        self.report = None;
    }

    fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// Indica si hay una operación o un diálogo que impide iniciar otra.
    fn is_locked(&self) -> bool {
        self.is_busy() || self.reset_dialog.is_some()
    }

    fn start_backup(&mut self, printer: DetectedPrinter, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let backend = EpsonBackend::new(UsbTransport::new());
            let result = backup_with(&backend, &printer);
            let _ = sender.send(JobOutcome::Backup(result));
        });
        self.job = Some(Job {
            kind: JobKind::Backup,
            receiver,
        });
        self.report = None;
        ctx.request_repaint();
    }

    fn start_prepare_reset(&mut self, printer: DetectedPrinter, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let backend = EpsonBackend::new(UsbTransport::new());
            let result = prepare_reset_with(&backend, &printer).map(Box::new);
            let _ = sender.send(JobOutcome::Prepare(printer, result));
        });
        self.job = Some(Job {
            kind: JobKind::PrepareReset,
            receiver,
        });
        self.report = None;
        ctx.request_repaint();
    }

    fn start_reset(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &self.reset_dialog else {
            return;
        };
        let printer = dialog.printer.clone();
        let backup = dialog.backup.clone();
        let plan = dialog.plan.clone();
        let input = dialog.input.clone();

        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let backend = EpsonBackend::new(UsbTransport::new());
            let result = execute_reset_with(&backend, &printer, &backup, &plan, &input);
            let _ = sender.send(JobOutcome::Reset(result));
        });
        self.job = Some(Job {
            kind: JobKind::Reset,
            receiver,
        });
        ctx.request_repaint();
    }

    fn handle_action(&mut self, action: CardAction, ctx: &egui::Context) {
        match action {
            CardAction::Backup(printer) => self.start_backup(printer, ctx),
            CardAction::PrepareReset(printer) => self.start_prepare_reset(printer, ctx),
        }
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else {
            return;
        };

        let outcome = match job.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                let message = format!(
                    "la operación se interrumpió inesperadamente ({})",
                    job.kind.label()
                );
                self.job = None;
                self.reset_dialog = None;
                self.report = Some(Report::Error(message));
                ctx.request_repaint();
                return;
            }
        };
        self.job = None;

        match outcome {
            JobOutcome::Backup(result) => {
                self.report = Some(match result {
                    Ok(backup) => Report::Backup(backup),
                    Err(error) => {
                        Report::Error(format!("no se pudo crear la copia de seguridad: {error}"))
                    }
                });
            }
            JobOutcome::Prepare(printer, result) => match result {
                Ok(prepared) => {
                    let (backup, plan) = *prepared;
                    self.report = None;
                    self.reset_dialog = Some(ResetDialog {
                        printer,
                        backup,
                        plan,
                        input: String::new(),
                    });
                }
                Err(error) => {
                    self.report = Some(Report::Error(format!(
                        "no se pudo preparar el reseteo: {error}"
                    )));
                }
            },
            JobOutcome::Reset(result) => {
                self.reset_dialog = None;
                self.report = Some(match result {
                    Ok(outcome) => Report::Reset(outcome),
                    Err(error) => Report::Error(format!("el reseteo no se completó: {error}")),
                });
            }
        }

        ctx.request_repaint();
    }

    fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.scan else {
            return;
        };

        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                Err("la búsqueda de impresoras se interrumpió inesperadamente".to_owned())
            }
        };

        self.scan = None;
        self.has_scanned = true;
        match result {
            Ok(printers) => {
                self.printers = printers;
                self.scan_error = None;
            }
            Err(error) => {
                self.printers.clear();
                self.scan_error = Some(error);
            }
        }
        ctx.request_repaint();
    }

    fn render_header(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .fill(CARD_BG)
                    .inner_margin(egui::Margin {
                        left: 24,
                        right: 24,
                        top: 16,
                        bottom: 14,
                    })
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Oxidink")
                                .font(FontId::proportional(30.0))
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new("Alternativa libre a Epson Adjustment Program")
                                .size(14.0)
                                .color(MUTED),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        badge(ui, "Fase 2 · Respaldo y reseteo", SUCCESS, SUCCESS_BG);
                    });
                });
            });
    }

    fn render_footer(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("footer")
            .frame(
                Frame::new()
                    .fill(CARD_BG)
                    .inner_margin(egui::Margin::symmetric(24, 12))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Fase 2: copia de seguridad verificada, reseteo con confirmación explícita y verificación posterior.",
                    )
                    .size(12.0)
                    .color(TEXT),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(
                        "El reseteo solo pone el contador a cero: no vacía ni sustituye las almohadillas de tinta residual. Uso bajo tu propio riesgo. Oxidink no está afiliado a Seiko Epson Corporation.",
                    )
                    .size(11.5)
                    .color(MUTED),
                );
            });
    }

    fn render_body(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(egui::Margin::same(24)))
            .show(ctx, |ui| {
                self.render_toolbar(ui);
                ui.add_space(16.0);

                let scanning = self.is_scanning();
                let operations_enabled = !scanning && !self.is_locked();
                let scan_error = self.scan_error.clone();
                let printers = self.printers.clone();
                let report = self.report.clone();

                let (action, dismiss_report) = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(error) = &scan_error {
                            search_error_card(ui, error);
                            ui.add_space(12.0);
                        }

                        let mut dismiss_report = false;
                        if let Some(report) = &report {
                            dismiss_report = report_card(ui, report);
                            ui.add_space(12.0);
                        }

                        let mut action = None;
                        if scanning && printers.is_empty() && scan_error.is_none() {
                            waiting_state(ui);
                        } else if printers.is_empty() && scan_error.is_none() && !scanning {
                            empty_state(ui);
                        } else {
                            for (index, entry) in printers.iter().enumerate() {
                                if index > 0 {
                                    ui.add_space(12.0);
                                }
                                if let Some(next) =
                                    printer_card(ui, index, entry, operations_enabled)
                                {
                                    action = Some(next);
                                }
                            }
                        }

                        ui.add_space(18.0);
                        phase_two_help(ui);
                        (action, dismiss_report)
                    })
                    .inner;

                if dismiss_report {
                    self.report = None;
                }
                if let Some(action) = action {
                    self.handle_action(action, ctx);
                }
            });
        self.render_reset_dialog(ctx);
    }

    fn render_reset_dialog(&mut self, ctx: &egui::Context) {
        if self.reset_dialog.is_none() {
            return;
        }

        let busy = self.is_busy();
        let mut confirm = false;
        let mut cancel = false;

        if let Some(dialog) = &mut self.reset_dialog {
            egui::Window::new("Confirmar reseteo del contador")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_min_width(480.0);
                    ui.label(
                        RichText::new(
                            "Se va a resetear el contador de tinta residual de la impresora.",
                        )
                        .size(15.0)
                        .strong()
                        .color(TEXT),
                    );
                    ui.add_space(8.0);

                    egui::Grid::new("reset_dialog_fields")
                        .num_columns(2)
                        .spacing([16.0, 5.0])
                        .show(ui, |ui| {
                            field_row(
                                ui,
                                "Modelo",
                                display_text(dialog.printer.model.as_deref()),
                            );
                            ui.end_row();
                            field_row(ui, "Puerto", &dialog.printer.port);
                            ui.end_row();
                            field_row(ui, "Operación", &dialog.plan.description);
                            ui.end_row();
                            ui.label(RichText::new("Copia previa").size(13.0).color(MUTED));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(dialog.backup.path.display().to_string())
                                        .monospace()
                                        .size(12.5)
                                        .color(TEXT),
                                )
                                .wrap()
                                .selectable(true),
                            );
                            ui.end_row();
                            field_row(
                                ui,
                                "CRC-32",
                                &format!("{:#010x} (verificada)", dialog.backup.checksum),
                            );
                            ui.end_row();
                        });

                    ui.add_space(10.0);
                    let pending: Vec<_> = dialog.plan.pending().collect();
                    if pending.is_empty() {
                        ui.label(
                            RichText::new(
                                "Cambios pendientes: ninguno (los valores ya coinciden con el objetivo).",
                            )
                            .size(13.0)
                            .color(TEXT),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "Cambios que se escribirán ({}):",
                                pending.len()
                            ))
                            .size(13.0)
                            .strong()
                            .color(TEXT),
                        );
                        egui::Grid::new("reset_dialog_changes")
                            .num_columns(3)
                            .spacing([18.0, 3.0])
                            .show(ui, |ui| {
                                for entry in pending {
                                    ui.label(
                                        RichText::new(format!("{:#06x}", entry.address))
                                            .monospace()
                                            .size(12.5)
                                            .color(TEXT),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{:#04x} -> {:#04x}",
                                            entry.current, entry.target
                                        ))
                                        .monospace()
                                        .size(12.5)
                                        .color(TEXT),
                                    );
                                    ui.end_row();
                                }
                            });
                    }

                    ui.add_space(10.0);
                    Frame::new()
                        .fill(ERROR_BG)
                        .stroke(Stroke::new(1.0_f32, ERROR_BORDER))
                        .corner_radius(6)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(
                                RichText::new("Riesgos")
                                    .size(13.0)
                                    .strong()
                                    .color(ERROR),
                            );
                            ui.add_space(3.0);
                            for line in [
                                "El reseteo solo pone el contador a cero: NO vacía ni sustituye las almohadillas ni el depósito de tinta residual.",
                                "Si las almohadillas están saturadas, seguir imprimiendo puede provocar derrames de tinta, manchas, fallos eléctricos o daños a la impresora o al entorno.",
                                "El mantenimiento físico debe realizarlo personal cualificado.",
                                "Oxidink se ofrece bajo tu propio riesgo y no está afiliado a Seiko Epson Corporation.",
                            ] {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("• {line}"))
                                            .size(12.0)
                                            .color(ERROR),
                                    )
                                    .wrap(),
                                );
                            }
                        });

                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!(
                            "Para confirmar, escribe exactamente {} (no se autocompleta):",
                            ExplicitConfirmation::PHRASE
                        ))
                        .size(13.0)
                        .color(TEXT),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.input)
                            .hint_text(ExplicitConfirmation::PHRASE)
                            .desired_width(f32::INFINITY)
                            .char_limit(64),
                    );

                    let can_confirm = confirmation_phrase_is_valid(&dialog.input);
                    if !can_confirm && !dialog.input.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "El texto no coincide: debe ser exactamente {}.",
                                ExplicitConfirmation::PHRASE
                            ))
                            .size(12.0)
                            .color(ERROR),
                        );
                    }

                    ui.add_space(10.0);
                    if busy {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(18.0).color(ACCENT));
                            ui.label(
                                RichText::new(JobKind::Reset.label())
                                    .size(12.5)
                                    .color(MUTED),
                            );
                        });
                        ui.add_space(6.0);
                    }

                    ui.horizontal(|ui| {
                        let cancel_button =
                            egui::Button::new(RichText::new("Cancelar sin escribir").size(14.0))
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(170.0, 36.0));
                        if ui.add_enabled(!busy, cancel_button).clicked() {
                            cancel = true;
                        }

                        ui.add_space(8.0);
                        let confirm_button = egui::Button::new(
                            RichText::new("Escribir y verificar reseteo")
                                .size(14.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(ERROR)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(230.0, 36.0));
                        if ui
                            .add_enabled(can_confirm && !busy, confirm_button)
                            .clicked()
                        {
                            confirm = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "El reseteo solo pone el contador a cero: no vacía ni sustituye las almohadillas de tinta residual.",
                            )
                            .size(11.5)
                            .color(MUTED),
                        )
                        .wrap(),
                    );
                });
        }

        if cancel {
            self.reset_dialog = None;
        }
        if confirm {
            self.start_reset(ctx);
        }
    }

    fn render_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let label = if self.has_scanned {
                "Volver a buscar"
            } else {
                "Buscar impresoras"
            };
            let button = egui::Button::new(
                RichText::new(label)
                    .size(15.0)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(180.0, 38.0));

            if ui
                .add_enabled(!self.is_scanning() && !self.is_locked(), button)
                .clicked()
            {
                self.start_scan();
                ui.ctx().request_repaint();
            }

            ui.add_space(8.0);
            if self.is_scanning() {
                ui.add(egui::Spinner::new().size(20.0).color(ACCENT));
                ui.label(
                    RichText::new("Buscando impresoras Epson conectadas por USB...")
                        .size(13.5)
                        .color(MUTED),
                );
            } else if let Some(job) = &self.job {
                ui.add(egui::Spinner::new().size(20.0).color(ACCENT));
                ui.label(RichText::new(job.kind.label()).size(13.5).color(MUTED));
            } else if let Some(dialog) = &self.reset_dialog {
                ui.label(
                    RichText::new(format!(
                        "Confirmación pendiente para {} en {}",
                        display_text(dialog.printer.model.as_deref()),
                        dialog.printer.port
                    ))
                    .size(13.5)
                    .color(MUTED),
                );
            } else if self.has_scanned {
                let summary = match (&self.scan_error, self.printers.len()) {
                    (Some(_), _) => "No se pudo completar la búsqueda".to_owned(),
                    (None, 0) => "No se encontraron impresoras Epson".to_owned(),
                    (None, 1) => "1 impresora Epson detectada".to_owned(),
                    (None, count) => format!("{count} impresoras Epson detectadas"),
                };
                ui.label(RichText::new(summary).size(13.5).color(MUTED));
            }
        });
    }
}

impl eframe::App for OxidinkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_scan(ctx);
        self.poll_job(ctx);
        self.render_header(ctx);
        self.render_footer(ctx);
        self.render_body(ctx);
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD_BG;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    ctx.set_visuals(visuals);
}

/// Dibuja una tarjeta blanca de ancho completo.
fn card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    Frame::new()
        .fill(CARD_BG)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// Dibuja una insignia redondeada de estado.
fn badge(ui: &mut egui::Ui, text: &str, foreground: Color32, background: Color32) {
    Frame::new()
        .fill(background)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).strong().color(foreground));
        });
}

fn field_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).size(13.0).color(MUTED));
    ui.add(egui::Label::new(RichText::new(value).size(14.0).color(TEXT)).selectable(true));
}

fn waiting_state(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(56.0);
        ui.add(egui::Spinner::new().size(36.0).color(ACCENT));
        ui.add_space(10.0);
        ui.label(
            RichText::new("Buscando impresoras Epson conectadas por USB...")
                .size(16.0)
                .color(TEXT),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("La búsqueda solo lee datos: no modifica la impresora.")
                .size(12.5)
                .color(MUTED),
        );
    });
}

fn empty_state(ui: &mut egui::Ui) {
    card(ui, |ui| {
        ui.label(
            RichText::new("No se encontraron impresoras Epson")
                .size(18.0)
                .strong()
                .color(TEXT),
        );
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Comprueba que la impresora esté encendida, conectada por USB y que no haya trabajos de impresión en curso. Después pulsa «Volver a buscar».",
                )
                .size(14.0)
                .color(MUTED),
            )
            .wrap(),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new("Oxidink busca dispositivos USB con el identificador de Epson (04b8).")
                .size(12.0)
                .color(MUTED),
        );
    });
}

fn search_error_card(ui: &mut egui::Ui, error: &str) {
    Frame::new()
        .fill(ERROR_BG)
        .stroke(Stroke::new(1.0_f32, ERROR_BORDER))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("No se pudo buscar impresoras")
                    .size(16.0)
                    .strong()
                    .color(ERROR),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(RichText::new(error).size(13.0).color(ERROR))
                    .wrap()
                    .selectable(true),
            );
        });
}

fn printer_card(
    ui: &mut egui::Ui,
    index: usize,
    entry: &PrinterEntry,
    operations_enabled: bool,
) -> Option<CardAction> {
    let printer = &entry.printer;
    let mut action = None;
    let can_operate = operations_enabled && printer.error.is_none();
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(display_text(printer.model.as_deref()))
                    .size(20.0)
                    .strong()
                    .color(TEXT),
            );
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if printer.error.is_some() {
                    badge(ui, "Revisar acceso", ERROR, ERROR_BG);
                } else {
                    badge(ui, "Detectada", SUCCESS, SUCCESS_BG);
                }
            });
        });

        ui.add_space(10.0);

        egui::Grid::new(("printer_fields", index))
            .num_columns(2)
            .spacing([18.0, 6.0])
            .show(ui, |ui| {
                field_row(
                    ui,
                    "Fabricante",
                    display_text(printer.manufacturer.as_deref()),
                );
                ui.end_row();
                field_row(ui, "Puerto", &printer.port);
                ui.end_row();
                field_row(
                    ui,
                    "ID USB",
                    &usb_id_label(printer.vendor_id, printer.product_id),
                );
                ui.end_row();
                let (status_label, status_color) = status_text(&entry.status);
                ui.label(RichText::new("Estado").size(13.0).color(MUTED));
                ui.add(
                    egui::Label::new(RichText::new(status_label).size(14.0).color(status_color))
                        .wrap()
                        .selectable(true),
                );
                ui.end_row();
            });

        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            let backup_button = egui::Button::new(
                RichText::new("Crear copia de seguridad")
                    .size(13.5)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(190.0, 34.0));
            if ui.add_enabled(can_operate, backup_button).clicked() {
                action = Some(CardAction::Backup(printer.clone()));
            }

            ui.add_space(8.0);
            let reset_button = egui::Button::new(
                RichText::new("Resetear contador...")
                    .size(13.5)
                    .strong()
                    .color(ERROR),
            )
            .fill(CARD_BG)
            .stroke(Stroke::new(1.0_f32, ERROR))
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(180.0, 34.0));
            if ui.add_enabled(can_operate, reset_button).clicked() {
                action = Some(CardAction::PrepareReset(printer.clone()));
            }
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "La copia de seguridad se verifica antes de cualquier escritura. El reseteo exige escribir RESETEAR en el diálogo de confirmación; nunca se confirma solo.",
            )
            .size(11.5)
            .color(MUTED),
        );

        if let Some(error) = &printer.error {
            ui.add_space(12.0);
            Frame::new()
                .fill(ERROR_BG)
                .stroke(Stroke::new(1.0_f32, ERROR_BORDER))
                .corner_radius(6)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new("No se pudo leer la identificación IEEE 1284")
                            .size(13.0)
                            .strong()
                            .color(ERROR),
                    );
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(RichText::new(error).size(12.5).color(ERROR))
                            .wrap()
                            .selectable(true),
                    );
                });
        }

        if let Some(raw) = &printer.raw_device_id {
            ui.add_space(10.0);
            egui::CollapsingHeader::new(
                RichText::new("Identificación IEEE 1284")
                    .size(13.0)
                    .color(ACCENT),
            )
            .id_salt(("raw_device_id", index))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(raw).monospace().size(12.0).color(TEXT))
                        .wrap()
                        .selectable(true),
                );
            });
        }
    });
    action
}

fn success_card(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(Color32::from_rgb(244, 251, 247))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(190, 225, 205)))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).size(15.0).strong().color(SUCCESS));
            ui.add_space(8.0);
            add_contents(ui);
        });
}

fn path_row(ui: &mut egui::Ui, label: &str, path: &std::path::Path) {
    ui.label(RichText::new(label).size(13.0).color(MUTED));
    ui.add(
        egui::Label::new(
            RichText::new(path.display().to_string())
                .monospace()
                .size(12.5)
                .color(TEXT),
        )
        .wrap()
        .selectable(true),
    );
}

/// Muestra el resultado de la última operación de la Fase 2. Devuelve `true`
/// si la persona usuaria pulsa «Cerrar aviso».
fn report_card(ui: &mut egui::Ui, report: &Report) -> bool {
    match report {
        Report::Backup(backup) => {
            success_card(ui, "Copia de seguridad verificada", |ui| {
                egui::Grid::new("report_backup")
                    .num_columns(2)
                    .spacing([18.0, 5.0])
                    .show(ui, |ui| {
                        field_row(ui, "Modelo", &backup.model);
                        ui.end_row();
                        field_row(ui, "Puerto", &backup.port);
                        ui.end_row();
                        field_row(
                            ui,
                            "Rango",
                            &format!(
                                "{:#06x}..={:#06x} ({} bytes)",
                                backup.start,
                                backup.end,
                                backup.bytes.len()
                            ),
                        );
                        ui.end_row();
                        field_row(ui, "CRC-32", &format!("{:#010x}", backup.checksum));
                        ui.end_row();
                        path_row(ui, "Archivo", &backup.path);
                        ui.end_row();
                    });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Doble lectura coincidente, archivo releído del disco y CRC-32 comprobado. No se escribió nada en la impresora.",
                    )
                    .size(12.0)
                    .color(MUTED),
                );
            });
        }
        Report::Reset(outcome) => {
            success_card(ui, "Reseteo completado y verificado", |ui| {
                egui::Grid::new("report_reset")
                    .num_columns(2)
                    .spacing([18.0, 5.0])
                    .show(ui, |ui| {
                        field_row(ui, "Modelo", &outcome.model);
                        ui.end_row();
                        field_row(ui, "Puerto", &outcome.port);
                        ui.end_row();
                        path_row(ui, "Copia previa", &outcome.backup_path);
                        ui.end_row();
                        field_row(ui, "CRC-32", &format!("{:#010x}", outcome.backup_checksum));
                        ui.end_row();
                        field_row(ui, "Bytes escritos", &outcome.written.len().to_string());
                        ui.end_row();
                    });
                ui.add_space(6.0);
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "Verificación posterior ({})",
                        outcome.final_values.len()
                    ))
                    .size(12.5)
                    .color(ACCENT),
                )
                .id_salt("report_reset_final_values")
                .show(ui, |ui| {
                    for (address, value) in &outcome.final_values {
                        ui.label(
                            RichText::new(format!("{address:#06x} = {value:#04x}"))
                                .monospace()
                                .size(12.0)
                                .color(TEXT),
                        );
                    }
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Recuerda: el reseteo solo pone el contador a cero; no vacía ni sustituye las almohadillas de tinta residual.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    )
                    .wrap(),
                );
            });
        }
        Report::Error(error) => {
            Frame::new()
                .fill(ERROR_BG)
                .stroke(Stroke::new(1.0_f32, ERROR_BORDER))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new("La operación no se completó")
                            .size(15.0)
                            .strong()
                            .color(ERROR),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(RichText::new(error).size(13.0).color(ERROR))
                            .wrap()
                            .selectable(true),
                    );
                });
        }
    }

    ui.add_space(6.0);
    ui.button("Cerrar aviso").clicked()
}

fn phase_two_help(ui: &mut egui::Ui) {
    Frame::new()
        .fill(Color32::from_rgb(237, 243, 250))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(207, 223, 240)))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Respaldo y reseteo (Fase 2)")
                    .size(13.0)
                    .strong()
                    .color(ACCENT),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "«Crear copia de seguridad» lee la EEPROM completa dos veces, comprueba que ambas lecturas coinciden y guarda un archivo nuevo que se relee y verifica con CRC-32. No escribe en la impresora. «Resetear contador...» crea primero esa copia, muestra el modelo, el puerto, los cambios y los riesgos, y solo escribe tras confirmar escribiendo RESETEAR; después verifica todas las direcciones y revierte los cambios si algo falla.",
                    )
                    .size(12.5)
                    .color(MUTED),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Datos de la EPSON L3210 Series tomados de reinkpy-fix (AGPL-3.0-or-later) con permiso; véase NOTICE. El reseteo solo pone el contador a cero: no vacía ni sustituye las almohadillas de tinta residual. El mantenimiento físico debe realizarlo personal cualificado. Uso bajo tu propio riesgo; Oxidink no está afiliado a Seiko Epson Corporation.",
                    )
                    .size(12.0)
                    .color(MUTED),
                )
                .wrap(),
            );
        });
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

    #[test]
    fn scans_epson_printers_with_status_using_mock_transport() {
        let other = UsbDeviceInfo::new("usb:001:002", 0x046d, 0xc52b);
        let transport = MockTransport::new()
            .with_ieee1284(other, "MFG:Logitech;MDL:Unifying Receiver;")
            .with_ieee1284(epson_info("usb:001:004"), L220_ID);

        let entries = scan_with(transport).expect("el escaneo debe funcionar");

        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.printer.model.as_deref(), Some("EPSON L220 Series"));
        assert_eq!(entry.printer.port, "usb:001:004");
        assert_eq!(entry.printer.error, None);
        assert_eq!(entry.status, Ok(PrinterStatus::from_raw(0x18)));
    }

    #[test]
    fn keeps_status_error_for_a_detected_printer() {
        let transport = MockTransport::new()
            .with_status_error(epson_info("usb:001:004"), "estado no disponible");

        let entries = scan_with(transport).expect("el escaneo debe funcionar");

        assert_eq!(entries.len(), 1);
        assert!(
            entries[0]
                .status
                .as_ref()
                .is_err_and(|error| error.contains("estado no disponible"))
        );
    }

    #[test]
    fn reports_empty_discovery() {
        let entries = scan_with(MockTransport::new()).expect("el escaneo debe funcionar");

        assert!(entries.is_empty());
    }

    #[test]
    fn reports_discovery_failure_as_text() {
        let transport = MockTransport::new().failing_discover("sin acceso al bus USB");

        let error = scan_with(transport).expect_err("el escaneo debe fallar");

        assert!(error.contains("sin acceso al bus USB"));
    }

    #[test]
    fn formats_status_text_and_color() {
        let (text, color) = status_text(&Ok(PrinterStatus::from_raw(0x18)));
        assert_eq!(text, "En línea, sin errores (0x18)");
        assert_eq!(color, SUCCESS);

        let (text, color) = status_text(&Ok(PrinterStatus::from_raw(0x38)));
        assert_eq!(text, "Sin papel (0x38)");
        assert_eq!(color, ERROR);

        let (text, color) = status_text(&Err("sin respuesta".to_owned()));
        assert_eq!(text, "No disponible: sin respuesta");
        assert_eq!(color, ERROR);
    }

    #[test]
    fn formats_usb_id_label() {
        assert_eq!(usb_id_label(Some(0x04b8), Some(0x0001)), "04b8:0001");
        assert_eq!(usb_id_label(None, Some(0x0001)), "(desconocido)");
        assert_eq!(usb_id_label(Some(0x04b8), None), "(desconocido)");
    }

    #[test]
    fn shows_unknown_for_missing_or_blank_text() {
        assert_eq!(display_text(Some("EPSON")), "EPSON");
        assert_eq!(display_text(Some("   ")), "(desconocido)");
        assert_eq!(display_text(None), "(desconocido)");
    }

    #[test]
    fn generates_valid_app_icon() {
        let icon = app_icon();

        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        assert!(icon.rgba.chunks_exact(4).any(|pixel| pixel[3] == 255));
        assert!(icon.rgba.chunks_exact(4).any(|pixel| pixel[3] == 0));
    }

    const L3210_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L3210 Series;CLS:PRINTER;DES:EPSON L3210 Series;";
    const L3210_PORT: &str = "usb:001:004";
    const EEPROM_SIZE: usize = 0x800;

    fn l3210_info(port: &str) -> UsbDeviceInfo {
        let mut info = UsbDeviceInfo::new(port, 0x04b8, 0x1188);
        info.manufacturer = Some("SEIKO EPSON CORP.".to_owned());
        info.product = Some("USB Printer".to_owned());
        info
    }

    fn l3210_memory() -> Vec<u8> {
        let mut memory = vec![0u8; EEPROM_SIZE];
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

    fn l3210_transport(memory: Vec<u8>) -> MockTransport {
        MockTransport::new().with_eeprom(
            l3210_info(L3210_PORT),
            L3210_ID,
            0x364a,
            b"Nbsjcbzb",
            memory,
        )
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
    fn confirmation_phrase_is_exact_and_not_autofilled() {
        assert!(confirmation_phrase_is_valid("RESETEAR"));
        assert!(confirmation_phrase_is_valid("  RESETEAR  "));
        assert!(!confirmation_phrase_is_valid(""));
        assert!(!confirmation_phrase_is_valid("si"));
        assert!(!confirmation_phrase_is_valid("resetear"));
        assert!(!confirmation_phrase_is_valid("RESETEAR!"));
        assert!(!confirmation_phrase_is_valid("RESET"));
    }

    #[test]
    fn backup_with_saves_verified_copy_without_writing_to_eeprom() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let memory = l3210_memory();
        let transport = l3210_transport(memory.clone());
        let backend = EpsonBackend::with_backup_dir(transport.clone(), dir.path());
        let printers = backend.detect().expect("detect");
        let printer = &printers[0];

        let backup = backup_with(&backend, printer).expect("respaldo");

        assert_eq!(backup.model, "EPSON L3210 Series");
        assert_eq!(backup.port, L3210_PORT);
        assert_eq!(backup.bytes, memory);
        assert_eq!(std::fs::read(&backup.path).expect("archivo"), memory);
        assert_eq!(transport.eeprom_read_count(L3210_PORT), EEPROM_SIZE * 2);
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
    }

    #[test]
    fn prepare_reset_with_returns_plan_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = EpsonBackend::with_backup_dir(transport.clone(), dir.path());
        let printers = backend.detect().expect("detect");
        let printer = &printers[0];

        let (backup, plan) = prepare_reset_with(&backend, printer).expect("plan");

        assert_eq!(plan.model, "EPSON L3210 Series");
        assert_eq!(plan.port, L3210_PORT);
        assert_eq!(plan.backup_path, backup.path);
        assert_eq!(plan.backup_checksum, backup.checksum);
        let pending: Vec<(u16, u8)> = plan
            .pending()
            .map(|entry| (entry.address, entry.target))
            .collect();
        assert_eq!(pending, pending_l3210_changes());
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
    }

    #[test]
    fn execute_reset_with_rejects_invalid_confirmation_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = EpsonBackend::with_backup_dir(transport.clone(), dir.path());
        let printers = backend.detect().expect("detect");
        let printer = &printers[0];
        let (backup, plan) = prepare_reset_with(&backend, printer).expect("plan");

        for input in ["", "si", "resetear", "RESETEAR!"] {
            let error = execute_reset_with(&backend, printer, &backup, &plan, input)
                .expect_err("confirmación inválida");
            assert!(error.contains("RESETEAR"));
        }
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
        assert_eq!(transport.eeprom_bytes(L3210_PORT), Some(l3210_memory()));
    }

    #[test]
    fn execute_reset_with_valid_confirmation_writes_and_verifies() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = EpsonBackend::with_backup_dir(transport.clone(), dir.path());
        let printers = backend.detect().expect("detect");
        let printer = &printers[0];
        let (backup, plan) = prepare_reset_with(&backend, printer).expect("plan");

        let outcome =
            execute_reset_with(&backend, printer, &backup, &plan, "RESETEAR\n").expect("reseteo");

        assert_eq!(outcome.written, pending_l3210_changes());
        assert_eq!(
            transport.eeprom_write_log(L3210_PORT),
            pending_l3210_changes()
        );
        let memory = transport.eeprom_bytes(L3210_PORT).expect("memoria");
        for entry in &plan.entries {
            assert_eq!(memory[usize::from(entry.address)], entry.target);
        }
        assert_eq!(memory[0x0100], 0xa5);
    }

    #[test]
    fn backup_with_reports_unverified_model() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = MockTransport::new().with_ieee1284(epson_info("usb:001:004"), L220_ID);
        let backend = EpsonBackend::with_backup_dir(transport, dir.path());
        let printers = backend.detect().expect("detect");

        let error = backup_with(&backend, &printers[0]).expect_err("sin EEPROM verificada");

        assert!(error.contains("no tiene datos verificados"));
    }
}
