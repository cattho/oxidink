// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Transporte USB real basado en `nusb`, estrictamente de solo lectura.

use std::time::Duration;

use nusb::{
    DeviceInfo, MaybeFuture,
    transfer::{ControlIn, ControlType, Recipient},
};
use oxidink_core::{CoreError, Result};

use crate::{DeviceHandle, Transport, UsbDevice, UsbDeviceInfo};

/// Petición `GET_DEVICE_ID` de la clase USB Printer (solo lectura).
const GET_DEVICE_ID_REQUEST: u8 = 0x00;

/// Clase USB de impresoras (`bInterfaceClass`).
const USB_CLASS_PRINTER: u8 = 0x07;

/// Longitud máxima que se solicita en la respuesta de `GET_DEVICE_ID`.
///
/// Incluye los dos bytes iniciales de longitud. El valor coincide con el que
/// usan habitualmente los backends de impresión USB.
pub const MAX_DEVICE_ID_RESPONSE_LEN: u16 = 1024;

/// Tiempo máximo de espera de la transferencia de control.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(target_os = "windows")]
const ACCESS_HINT: &str = "en Windows puede hacer falta el driver WinUSB (por ejemplo con Zadig) y que la impresora no esté en uso";

#[cfg(target_os = "linux")]
const ACCESS_HINT: &str = "en Linux revisa las reglas udev y que la impresora no esté en uso";

#[cfg(target_os = "macos")]
const ACCESS_HINT: &str =
    "en macOS el driver de impresión u otra aplicación puede estar usando la impresora";

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
const ACCESS_HINT: &str = "comprueba los permisos USB y que la impresora no esté en uso";

/// Transporte USB real.
///
/// Enumera los dispositivos con `nusb::list_devices` y, para leer la cadena
/// IEEE 1284, reclama temporalmente la interfaz de clase impresora y envía la
/// petición estándar `GET_DEVICE_ID` (control IN). No realiza ninguna
/// transferencia de salida ni escribe en la impresora.
#[derive(Debug, Clone, Copy, Default)]
pub struct UsbTransport;

impl UsbTransport {
    /// Crea un transporte USB.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Transport for UsbTransport {
    fn discover(&self) -> Result<Vec<UsbDevice>> {
        let listed = nusb::list_devices().wait().map_err(|error| {
            CoreError::Transport(format!("no se pudo enumerar el bus USB: {error}"))
        })?;

        let mut devices = Vec::new();
        for info in listed {
            let manufacturer = info.manufacturer_string().map(str::to_owned);
            let product = info.product_string().map(str::to_owned);
            let port = port_for(&info);
            let device_info = UsbDeviceInfo {
                port,
                vendor_id: info.vendor_id(),
                product_id: info.product_id(),
                manufacturer,
                product,
            };

            devices.push(UsbDevice {
                info: device_info,
                handle: DeviceHandle::Usb(Box::new(info)),
            });
        }

        Ok(devices)
    }

    fn read_ieee1284_id(&self, device: &UsbDevice) -> Result<String> {
        let DeviceHandle::Usb(info) = &device.handle else {
            return Err(CoreError::Transport(
                "el dispositivo no pertenece a UsbTransport".to_owned(),
            ));
        };
        let port = &device.info.port;

        let usb_device = info.open().wait().map_err(|error| {
            CoreError::Transport(format!("no se pudo abrir {port}: {error} ({ACCESS_HINT})"))
        })?;

        let interface_number = info
            .interfaces()
            .find(|interface| interface.class() == USB_CLASS_PRINTER)
            .map_or(0, |interface| interface.interface_number());

        let interface = usb_device
            .detach_and_claim_interface(interface_number)
            .wait()
            .map_err(|error| {
                CoreError::Transport(format!(
                    "no se pudo reclamar la interfaz {interface_number} de {port}: {error} ({ACCESS_HINT})"
                ))
            })?;

        // La clase USB Printer define la interfaz en el byte alto de `wIndex`.
        // WinUSB exige que el byte bajo coincida con el número de interfaz;
        // para la interfaz 0 (la habitual en impresoras) ambos valores son 0.
        #[cfg(target_os = "windows")]
        let index = u16::from(interface_number);
        #[cfg(not(target_os = "windows"))]
        let index = u16::from(interface_number) << 8;

        let response = interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: GET_DEVICE_ID_REQUEST,
                    value: 0,
                    index,
                    length: MAX_DEVICE_ID_RESPONSE_LEN,
                },
                CONTROL_TIMEOUT,
            )
            .wait()
            .map_err(|error| {
                CoreError::Transport(format!(
                    "fallo al leer la cadena IEEE 1284 de {port}: {error}"
                ))
            })?;

        decode_device_id_response(&response)
    }
}

/// Decodifica la respuesta USB de `GET_DEVICE_ID`.
///
/// Los dos primeros bytes indican la longitud total en big-endian, incluyendo
/// esos dos bytes. Algunos dispositivos la envían en little-endian; si la
/// interpretación big-endian no es válida se intenta little-endian como
/// respaldo. Los bytes nulos finales se descartan y el resto se interpreta como
/// texto UTF-8 (con reemplazo si algún byte no es válido).
///
/// # Errors
///
/// Devuelve [`CoreError::InvalidData`] si la respuesta mide menos de dos bytes,
/// declara una longitud imposible o no contiene texto.
pub fn decode_device_id_response(response: &[u8]) -> Result<String> {
    if response.len() < 2 {
        return Err(CoreError::InvalidData(format!(
            "respuesta GET_DEVICE_ID demasiado corta ({} bytes)",
            response.len()
        )));
    }

    let declared_be = usize::from(u16::from_be_bytes([response[0], response[1]]));
    let declared_le = usize::from(u16::from_le_bytes([response[0], response[1]]));

    let total_len = if (2..=response.len()).contains(&declared_be) {
        declared_be
    } else if (2..=response.len()).contains(&declared_le) {
        declared_le
    } else {
        return Err(CoreError::InvalidData(format!(
            "longitud IEEE 1284 inválida ({} bytes declarados para {} recibidos)",
            declared_be,
            response.len()
        )));
    };

    let mut payload = &response[2..total_len];
    while let Some((&0, rest)) = payload.split_last() {
        payload = rest;
    }

    if payload.is_empty() {
        return Err(CoreError::InvalidData(
            "la cadena IEEE 1284 recibida está vacía".to_owned(),
        ));
    }

    Ok(String::from_utf8_lossy(payload).into_owned())
}

/// Formatea un puerto USB como `usb:<bus>:<dirección>`.
fn format_port(bus_id: &str, address: u8) -> String {
    format!("usb:{bus_id}:{address:03}")
}

/// Formatea una cadena de puertos USB (topología) como `usb:<p1>.<p2>...`.
#[cfg(any(test, target_os = "windows"))]
fn format_port_chain(chain: &[u8]) -> Option<String> {
    if chain.is_empty() {
        return None;
    }

    let ports = chain
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(".");
    Some(format!("usb:{ports}"))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn port_for(info: &DeviceInfo) -> String {
    // En Windows `bus_id` es una ruta de ubicación PCI larga; la cadena de
    // puertos es más corta y estable entre reconexiones.
    #[cfg(target_os = "windows")]
    if let Some(port) = format_port_chain(info.port_chain()) {
        return port;
    }

    format_port(info.bus_id(), info.device_address())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn port_for(info: &DeviceInfo) -> String {
    format!("usb:{:04x}:{:04x}", info.vendor_id(), info.product_id())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPSON_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;";

    fn response_with_big_endian_length(payload: &str) -> Vec<u8> {
        let total = u16::try_from(payload.len() + 2).expect("la carga cabe en u16");
        let mut response = total.to_be_bytes().to_vec();
        response.extend_from_slice(payload.as_bytes());
        response
    }

    #[test]
    fn decodes_big_endian_response() {
        let response = response_with_big_endian_length(EPSON_ID);

        let decoded = decode_device_id_response(&response).expect("debe decodificar");

        assert_eq!(decoded, EPSON_ID);
    }

    #[test]
    fn decodes_little_endian_length_when_needed() {
        // 259 bytes totales (0x0103): el dispositivo los declara en
        // little-endian como 0x03 0x01. Leídos en big-endian serían 769, mayor
        // que la respuesta recibida, así que se usa el respaldo little-endian.
        let mut payload = String::from("MFG:EPSON;MDL:");
        payload.push_str(&"X".repeat(242));
        payload.push(';');
        let total = u16::try_from(payload.len() + 2).expect("la carga cabe en u16");
        let mut response = total.to_le_bytes().to_vec();
        assert_eq!(response, [0x03, 0x01]);
        assert!(usize::from(u16::from_be_bytes([response[0], response[1]])) > usize::from(total));
        response.extend_from_slice(payload.as_bytes());

        let decoded = decode_device_id_response(&response).expect("debe decodificar");

        assert_eq!(decoded, payload);
    }

    #[test]
    fn ignores_trailing_nuls_and_extra_bytes() {
        let mut response = response_with_big_endian_length("MFG:EPSON;MDL:L220;\0");
        response.extend_from_slice(&[0, 0, 0xAA, 0xBB]);

        let decoded = decode_device_id_response(&response).expect("debe decodificar");

        assert_eq!(decoded, "MFG:EPSON;MDL:L220;");
    }

    #[test]
    fn accepts_declared_length_without_trailing_nul() {
        let payload = "MFG:EPSON;MDL:L220;";
        let total = payload.len() + 2;
        let mut response = payload.as_bytes().to_vec();
        response.splice(0..0, (total as u16).to_be_bytes());

        let decoded = decode_device_id_response(&response).expect("debe decodificar");

        assert_eq!(decoded, payload);
    }

    #[test]
    fn rejects_short_response() {
        assert!(matches!(
            decode_device_id_response(&[]),
            Err(CoreError::InvalidData(_))
        ));
        assert!(matches!(
            decode_device_id_response(&[0x00]),
            Err(CoreError::InvalidData(_))
        ));
    }

    #[test]
    fn rejects_declared_length_out_of_range() {
        // Declara 10 bytes pero solo llegan 4; en little-endian serían 2560.
        let response = [0x00, 0x0A, b'M', b'F'];
        assert!(matches!(
            decode_device_id_response(&response),
            Err(CoreError::InvalidData(_))
        ));

        // Declara 1 byte (menor que la propia cabecera).
        assert!(matches!(
            decode_device_id_response(&[0x00, 0x01, b'M']),
            Err(CoreError::InvalidData(_))
        ));
    }

    #[test]
    fn rejects_empty_payload() {
        assert!(matches!(
            decode_device_id_response(&[0x00, 0x02]),
            Err(CoreError::InvalidData(_))
        ));
        assert!(matches!(
            decode_device_id_response(&[0x00, 0x03, 0x00]),
            Err(CoreError::InvalidData(_))
        ));
    }

    #[test]
    fn replaces_non_utf8_bytes_lossily() {
        let response = [0x00, 0x05, b'M', 0xFF, b';'];

        let decoded = decode_device_id_response(&response).expect("debe decodificar");

        assert_eq!(decoded, "M\u{FFFD};");
    }

    #[test]
    fn formats_linux_style_port() {
        assert_eq!(format_port("001", 4), "usb:001:004");
        assert_eq!(format_port("01", 12), "usb:01:012");
    }

    #[test]
    fn formats_port_chain() {
        assert_eq!(format_port_chain(&[]), None);
        assert_eq!(format_port_chain(&[2, 1, 3]), Some("usb:2.1.3".to_owned()));
    }
}
