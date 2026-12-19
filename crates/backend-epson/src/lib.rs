// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Backend read-only para impresoras Epson.
//!
//! En la Fase 1 (solo lectura) se implementan [`PrinterBackend::detect`], que
//! enumera los dispositivos USB con Vendor ID de Epson (`0x04b8`) y lee su
//! cadena IEEE 1284, y [`PrinterBackend::read_status`], que consulta el estado
//! básico del puerto con la petición estándar USB Printer Class
//! `GET_PORT_STATUS` (o el IOCTL de solo lectura de `usbprint` en Windows). Las
//! operaciones de copia de EEPROM y reseteo heredan la implementación por
//! defecto de [`PrinterBackend`], que devuelve
//! [`oxidink_core::CoreError::Unsupported`] y no envía nada a la impresora.

use oxidink_core::{CoreError, DetectedPrinter, DeviceId, PrinterBackend, PrinterStatus, Result};
use oxidink_transport::{Transport, UsbDevice};

/// Vendor ID USB de Seiko Epson Corporation.
pub const EPSON_VENDOR_ID: u16 = 0x04b8;

/// Backend de impresoras Epson sobre un [`Transport`] de solo lectura.
///
/// El transporte es genérico para poder usar [`UsbTransport`] en producción y
/// [`MockTransport`] en las pruebas.
///
/// [`UsbTransport`]: oxidink_transport::UsbTransport
/// [`MockTransport`]: oxidink_transport::MockTransport
#[derive(Debug, Clone)]
pub struct EpsonBackend<T: Transport> {
    transport: T,
}

impl<T: Transport> EpsonBackend<T> {
    /// Crea un backend Epson que usa el transporte indicado.
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Consulta un único dispositivo Epson.
    ///
    /// Si la lectura IEEE 1284 falla, el error se guarda en el campo `error`
    /// del resultado y se conservan los datos obtenidos de los descriptores
    /// USB. Si la cadena no contiene ningún campo reconocible, se conserva la
    /// cadena original y también se registra un error.
    fn probe(&self, device: &UsbDevice) -> DetectedPrinter {
        let info = device.info();
        let mut printer = DetectedPrinter {
            port: info.port.clone(),
            vendor_id: Some(info.vendor_id),
            product_id: Some(info.product_id),
            manufacturer: info.manufacturer.clone(),
            model: info.product.clone(),
            raw_device_id: None,
            error: None,
        };

        match self.transport.read_ieee1284_id(device) {
            Ok(raw) => {
                let parsed = DeviceId::parse(&raw);

                if let Some(manufacturer) = parsed.manufacturer() {
                    printer.manufacturer = Some(manufacturer.to_owned());
                }
                if let Some(model) = parsed.model() {
                    printer.model = Some(model.to_owned());
                }
                if parsed.is_empty() {
                    printer.error = Some(
                        "la cadena IEEE 1284 recibida no contiene campos reconocibles".to_owned(),
                    );
                }

                printer.raw_device_id = Some(raw);
            }
            Err(error) => {
                printer.error = Some(error.to_string());
            }
        }

        printer
    }

    /// Busca de nuevo el dispositivo USB correspondiente a una impresora
    /// detectada, por puerto y, si están disponibles, VID/PID.
    fn find_device(&self, printer: &DetectedPrinter) -> Result<UsbDevice> {
        let devices = self.transport.discover()?;
        devices
            .into_iter()
            .find(|device| {
                let info = device.info();
                info.port == printer.port
                    && printer
                        .vendor_id
                        .is_none_or(|vendor| vendor == info.vendor_id)
                    && printer
                        .product_id
                        .is_none_or(|product| product == info.product_id)
            })
            .ok_or_else(|| {
                CoreError::Transport(format!(
                    "no se encontró la impresora Epson en el puerto {}",
                    printer.port
                ))
            })
    }
}

impl<T: Transport> PrinterBackend for EpsonBackend<T> {
    fn detect(&self) -> Result<Vec<DetectedPrinter>> {
        let devices = self.transport.discover()?;

        Ok(devices
            .iter()
            .filter(|device| device.info().vendor_id == EPSON_VENDOR_ID)
            .map(|device| self.probe(device))
            .collect())
    }

    fn read_status(&self, printer: &DetectedPrinter) -> Result<PrinterStatus> {
        if printer.vendor_id != Some(EPSON_VENDOR_ID) {
            return Err(CoreError::Transport(
                "el dispositivo no es una impresora Epson (VID 04b8)".to_owned(),
            ));
        }

        let device = self.find_device(printer)?;
        let raw = self.transport.read_port_status(&device)?;
        Ok(PrinterStatus::from_raw(raw))
    }
}

// El backend no implementa `backup_eeprom` ni `reset_waste_counter`: heredan
// la implementación por defecto de `PrinterBackend`, que devuelve
// `CoreError::Unsupported` sin tocar la impresora.

/// Comprueba que el error de una operación no implementada es el esperado.
#[cfg(test)]
fn assert_unsupported(result: Result<impl std::fmt::Debug>, operation: &'static str) {
    assert!(matches!(
        result,
        Err(oxidink_core::CoreError::Unsupported(name)) if name == operation
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxidink_core::CoreError;
    use oxidink_transport::{MockTransport, UsbDeviceInfo};

    const L220_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;";

    fn epson_info(port: &str, product_id: u16) -> UsbDeviceInfo {
        let mut info = UsbDeviceInfo::new(port, EPSON_VENDOR_ID, product_id);
        info.manufacturer = Some("SEIKO EPSON CORP.".to_owned());
        info.product = Some("USB Printer".to_owned());
        info
    }

    #[test]
    fn detects_epson_and_ignores_other_vendors() {
        let epson = epson_info("usb:001:004", 0x0001);
        let other = UsbDeviceInfo::new("usb:001:002", 0x046d, 0xc52b);
        let transport = MockTransport::new()
            .with_ieee1284(other, "MFG:Logitech;MDL:Unifying Receiver;")
            .with_ieee1284(epson, L220_ID);
        let backend = EpsonBackend::new(transport);

        let printers = backend.detect().expect("detect debe funcionar");

        assert_eq!(printers.len(), 1);
        let printer = &printers[0];
        assert_eq!(printer.port, "usb:001:004");
        assert_eq!(printer.vendor_id, Some(EPSON_VENDOR_ID));
        assert_eq!(printer.product_id, Some(0x0001));
        assert_eq!(printer.manufacturer.as_deref(), Some("EPSON"));
        assert_eq!(printer.model.as_deref(), Some("EPSON L220 Series"));
        assert_eq!(printer.raw_device_id.as_deref(), Some(L220_ID));
        assert_eq!(printer.error, None);
    }

    #[test]
    fn parses_manufacturer_and_model_from_ieee1284() {
        let info = epson_info("usb:001:005", 0x0002);
        let transport = MockTransport::new().with_ieee1284(info, L220_ID);
        let backend = EpsonBackend::new(transport);

        let printers = backend.detect().expect("detect debe funcionar");

        let printer = &printers[0];
        assert_eq!(printer.manufacturer.as_deref(), Some("EPSON"));
        assert_eq!(printer.model.as_deref(), Some("EPSON L220 Series"));
        assert!(!printer.raw_device_id.as_deref().unwrap_or("").is_empty());
        assert_eq!(printer.error, None);
    }

    #[test]
    fn falls_back_to_usb_descriptors_when_ieee1284_lacks_fields() {
        let mut info = UsbDeviceInfo::new("usb:001:006", EPSON_VENDOR_ID, 0x0003);
        info.manufacturer = Some("SEIKO EPSON CORP.".to_owned());
        info.product = Some("EPSON L5590 Series".to_owned());
        let transport = MockTransport::new().with_ieee1284(info, "CMD:ESCPL2;CLS:PRINTER;");
        let backend = EpsonBackend::new(transport);

        let printers = backend.detect().expect("detect debe funcionar");

        let printer = &printers[0];
        assert_eq!(printer.manufacturer.as_deref(), Some("SEIKO EPSON CORP."));
        assert_eq!(printer.model.as_deref(), Some("EPSON L5590 Series"));
        assert_eq!(
            printer.raw_device_id.as_deref(),
            Some("CMD:ESCPL2;CLS:PRINTER;")
        );
        assert_eq!(printer.error, None);
    }

    #[test]
    fn records_read_error_and_continues_with_other_devices() {
        let failing = epson_info("usb:001:004", 0x0001);
        let working = epson_info("usb:001:005", 0x0002);
        let ignored = UsbDeviceInfo::new("usb:001:002", 0x046d, 0xc52b);
        let transport = MockTransport::new()
            .with_read_error(failing, "no se pudo abrir usb:001:004: acceso denegado")
            .with_read_error(ignored, "error que no debe aparecer")
            .with_ieee1284(working, L220_ID);
        let backend = EpsonBackend::new(transport);

        let printers = backend.detect().expect("detect debe funcionar");

        assert_eq!(printers.len(), 2);

        let first = &printers[0];
        assert_eq!(first.port, "usb:001:004");
        assert_eq!(first.vendor_id, Some(EPSON_VENDOR_ID));
        assert_eq!(first.product_id, Some(0x0001));
        assert_eq!(first.manufacturer.as_deref(), Some("SEIKO EPSON CORP."));
        assert_eq!(first.model.as_deref(), Some("USB Printer"));
        assert_eq!(first.raw_device_id, None);
        assert!(
            first
                .error
                .as_deref()
                .is_some_and(|error| error.contains("acceso denegado"))
        );

        let second = &printers[1];
        assert_eq!(second.port, "usb:001:005");
        assert_eq!(second.model.as_deref(), Some("EPSON L220 Series"));
        assert_eq!(second.raw_device_id.as_deref(), Some(L220_ID));
        assert_eq!(second.error, None);
    }

    #[test]
    fn flags_unparseable_ieee1284_id_but_keeps_raw_value() {
        let transport = MockTransport::new()
            .with_ieee1284(epson_info("usb:001:007", 0x0004), "sin formato reconocible");
        let backend = EpsonBackend::new(transport);

        let printers = backend.detect().expect("detect debe funcionar");

        let printer = &printers[0];
        assert_eq!(
            printer.raw_device_id.as_deref(),
            Some("sin formato reconocible")
        );
        assert!(
            printer
                .error
                .as_deref()
                .is_some_and(|error| error.contains("no contiene campos reconocibles"))
        );
        assert_eq!(printer.manufacturer.as_deref(), Some("SEIKO EPSON CORP."));
        assert_eq!(printer.model.as_deref(), Some("USB Printer"));
    }

    #[test]
    fn propagates_discovery_failure() {
        let transport = MockTransport::new().failing_discover("sin acceso al bus USB");
        let backend = EpsonBackend::new(transport);

        let error = backend.detect().expect_err("detect debe fallar");

        assert_eq!(
            error,
            CoreError::Transport("sin acceso al bus USB".to_owned())
        );
    }

    #[test]
    fn returns_empty_list_when_no_epson_devices_are_present() {
        let other = UsbDeviceInfo::new("usb:001:002", 0x046d, 0xc52b);
        let transport = MockTransport::new().with_ieee1284(other, "MFG:Logitech;");
        let backend = EpsonBackend::new(transport);

        let printers = backend.detect().expect("detect debe funcionar");

        assert!(printers.is_empty());
    }

    #[test]
    fn reads_basic_idle_status_through_transport() {
        let info = epson_info("usb:001:004", 0x0001);
        let transport = MockTransport::new().with_ieee1284_and_status(info, L220_ID, 0x18);
        let backend = EpsonBackend::new(transport);
        let printers = backend.detect().expect("detect debe funcionar");

        let status = backend
            .read_status(&printers[0])
            .expect("read_status debe funcionar");

        assert_eq!(status, PrinterStatus::from_raw(0x18));
        assert_eq!(status.raw, 0x18);
        assert!(status.not_error);
        assert!(status.selected);
        assert!(!status.paper_empty);
        assert!(status.is_ok());
    }

    #[test]
    fn decodes_paper_empty_status_and_preserves_raw_byte() {
        let info = epson_info("usb:001:004", 0x0001);
        let transport = MockTransport::new().with_ieee1284_and_status(info, L220_ID, 0x38);
        let backend = EpsonBackend::new(transport);
        let printers = backend.detect().expect("detect debe funcionar");

        let status = backend
            .read_status(&printers[0])
            .expect("read_status debe funcionar");

        assert_eq!(status, PrinterStatus::from_raw(0x38));
        assert_eq!(status.raw, 0x38);
        assert!(status.not_error);
        assert!(status.selected);
        assert!(status.paper_empty);
        assert!(!status.is_ok());
    }

    #[test]
    fn propagates_status_read_errors() {
        let transport = MockTransport::new()
            .with_status_error(epson_info("usb:001:004", 0x0001), "estado no disponible");
        let backend = EpsonBackend::new(transport);
        let printers = backend.detect().expect("detect debe funcionar");
        assert_eq!(printers.len(), 1);

        let error = backend
            .read_status(&printers[0])
            .expect_err("read_status debe fallar");

        assert_eq!(
            error,
            CoreError::Transport("estado no disponible".to_owned())
        );
    }

    #[test]
    fn reports_missing_device_when_reading_status() {
        let backend = EpsonBackend::new(MockTransport::new());
        let printer = DetectedPrinter {
            port: "usb:001:004".to_owned(),
            vendor_id: Some(EPSON_VENDOR_ID),
            product_id: Some(0x0001),
            manufacturer: None,
            model: None,
            raw_device_id: None,
            error: None,
        };

        let error = backend
            .read_status(&printer)
            .expect_err("read_status debe fallar");

        assert!(matches!(error, CoreError::Transport(message) if message.contains("usb:001:004")));
    }

    #[test]
    fn rejects_status_for_non_epson_device() {
        let backend = EpsonBackend::new(MockTransport::new());
        let printer = DetectedPrinter {
            port: "usb:001:004".to_owned(),
            vendor_id: Some(0x046d),
            product_id: Some(0xc52b),
            manufacturer: None,
            model: None,
            raw_device_id: None,
            error: None,
        };

        let error = backend
            .read_status(&printer)
            .expect_err("read_status debe rechazar el dispositivo");

        assert!(
            matches!(error, CoreError::Transport(message) if message.contains("no es una impresora Epson"))
        );
    }

    #[test]
    fn destructive_operations_remain_unsupported() {
        let transport =
            MockTransport::new().with_ieee1284(epson_info("usb:001:004", 0x0001), L220_ID);
        let backend = EpsonBackend::new(transport);
        let printers = backend.detect().expect("detect debe funcionar");
        let printer = &printers[0];

        assert_unsupported(backend.backup_eeprom(printer), "backup_eeprom");
        assert_unsupported(backend.reset_waste_counter(printer), "reset_waste_counter");
    }
}
