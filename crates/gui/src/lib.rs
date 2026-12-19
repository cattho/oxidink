// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Interfaz gráfica de Oxidink (Fase 1: solo lectura).
//!
//! La aplicación arranca y busca impresoras Epson por USB sin pedir comandos
//! al usuario. Solo realiza operaciones de solo lectura de la Fase 1: enumerar
//! dispositivos con Vendor ID `0x04b8`, leer su cadena IEEE 1284 y consultar el
//! estado básico del puerto USB (`GET_PORT_STATUS` o el IOCTL equivalente de
//! `usbprint` en Windows). No escribe en la impresora ni en su EEPROM.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Color32, CornerRadius, FontId, Frame, Layout, RichText, Stroke, Vec2};
use oxidink_backend_epson::EpsonBackend;
use oxidink_core::{DetectedPrinter, PrinterBackend, PrinterStatus};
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
                        badge(ui, "Fase 1 · Solo lectura", SUCCESS, SUCCESS_BG);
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
                        "Oxidink es solo lectura en esta fase: no escribe en la impresora ni en su EEPROM.",
                    )
                    .size(12.0)
                    .color(TEXT),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(
                        "El reseteo de contadores (en fases futuras) no vacía las almohadillas de tinta residual. Uso bajo tu propio riesgo. Oxidink no está afiliado a Seiko Epson Corporation.",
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

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(error) = &self.scan_error {
                            search_error_card(ui, error);
                            ui.add_space(12.0);
                        }

                        if self.is_scanning()
                            && self.printers.is_empty()
                            && self.scan_error.is_none()
                        {
                            waiting_state(ui);
                        } else if self.printers.is_empty()
                            && self.scan_error.is_none()
                            && !self.is_scanning()
                        {
                            empty_state(ui);
                        } else {
                            for (index, entry) in self.printers.iter().enumerate() {
                                if index > 0 {
                                    ui.add_space(12.0);
                                }
                                printer_card(ui, index, entry);
                            }
                        }

                        ui.add_space(18.0);
                        coming_soon(ui);
                    });
            });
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

            if ui.add_enabled(!self.is_scanning(), button).clicked() {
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
            RichText::new("Solo lectura: no se modifica la impresora.")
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

fn printer_card(ui: &mut egui::Ui, index: usize, entry: &PrinterEntry) {
    let printer = &entry.printer;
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
}

fn coming_soon(ui: &mut egui::Ui) {
    Frame::new()
        .fill(Color32::from_rgb(237, 243, 250))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(207, 223, 240)))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Próximamente (Fase 2)")
                    .size(13.0)
                    .strong()
                    .color(ACCENT),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "El estado mostrado es el estado básico estándar del puerto USB: no incluye niveles de tinta, contador de tinta residual ni errores detallados de Epson. Esos datos, la copia de seguridad de la EEPROM y el mantenimiento del contador llegarán en fases futuras. Toda escritura futura exigirá copia de seguridad previa, confirmación explícita y verificación posterior.",
                    )
                    .size(12.5)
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
}
