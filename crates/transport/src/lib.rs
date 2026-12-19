// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Transportes de bajo nivel para Oxidink.
//!
//! Este crate define la abstracción [`Transport`] que usan los backends para
//! descubrir dispositivos USB, leer su cadena IEEE 1284 y consultar el estado
//! básico del puerto. Incluye:
//!
//! - [`UsbTransport`]: implementación real sobre [`nusb`], solo lectura.
//! - [`MockTransport`]: implementación simulada para pruebas sin impresora.
//!
//! La Fase 1 no expone ninguna operación de escritura hacia la impresora: las
//! únicas transferencias que se realizan son las peticiones estándar USB
//! Printer Class `GET_DEVICE_ID` y `GET_PORT_STATUS` (transferencias de control
//! IN). En Windows se usan primero los IOCTL de solo lectura equivalentes del
//! driver `usbprint`.

mod mock;
mod usb;

pub use mock::MockTransport;
pub use usb::{
    MAX_DEVICE_ID_RESPONSE_LEN, UsbTransport, decode_device_id_response,
    decode_port_status_response, decode_usbprint_response,
};

/// Información de un dispositivo USB obtenida durante la enumeración.
///
/// No requiere abrir el dispositivo. Los campos de texto provienen de los
/// descriptores USB y pueden faltar si el sistema no los expone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDeviceInfo {
    /// Identificador del puerto, por ejemplo `usb:001:004` en Linux.
    pub port: String,
    /// Vendor ID USB.
    pub vendor_id: u16,
    /// Product ID USB.
    pub product_id: u16,
    /// Fabricante según el descriptor USB, si está disponible.
    pub manufacturer: Option<String>,
    /// Producto según el descriptor USB, si está disponible.
    pub product: Option<String>,
}

impl UsbDeviceInfo {
    /// Crea la información básica de un dispositivo USB sin cadenas de
    /// descriptor.
    #[must_use]
    pub fn new(port: impl Into<String>, vendor_id: u16, product_id: u16) -> Self {
        Self {
            port: port.into(),
            vendor_id,
            product_id,
            manufacturer: None,
            product: None,
        }
    }
}

/// Dispositivo USB descubierto, listo para ser consultado por un backend.
///
/// Es una instantánea del dispositivo: [`Transport::read_ieee1284_id`] puede
/// abrirlo de nuevo por su cuenta.
#[derive(Debug, Clone)]
pub struct UsbDevice {
    pub(crate) info: UsbDeviceInfo,
    pub(crate) handle: DeviceHandle,
}

impl UsbDevice {
    /// Devuelve la información obtenida durante la enumeración.
    #[must_use]
    pub fn info(&self) -> &UsbDeviceInfo {
        &self.info
    }
}

/// Origen de los datos de un [`UsbDevice`].
#[derive(Debug, Clone)]
pub(crate) enum DeviceHandle {
    /// Dispositivo USB real (nusb).
    Usb(Box<nusb::DeviceInfo>),
    /// Dispositivo simulado para pruebas.
    Mock {
        response: std::result::Result<String, String>,
        status: std::result::Result<u8, String>,
    },
}

/// Transporte de bajo nivel, solo lectura.
///
/// Los backends dependen de este trait en lugar de [`UsbTransport`] para poder
/// probarse con [`MockTransport`].
pub trait Transport {
    /// Enumera los dispositivos USB conectados sin abrirlos.
    ///
    /// Solo devuelve `Err` si falla la enumeración completa.
    fn discover(&self) -> oxidink_core::Result<Vec<UsbDevice>>;

    /// Lee la cadena IEEE 1284 del dispositivo indicado.
    ///
    /// La implementación real usa la petición estándar USB Printer Class
    /// `GET_DEVICE_ID` (control IN). No se envía ningún comando de escritura,
    /// reseteo ni acceso a EEPROM.
    fn read_ieee1284_id(&self, device: &UsbDevice) -> oxidink_core::Result<String>;

    /// Lee el byte de estado básico del puerto del dispositivo indicado.
    ///
    /// La implementación real usa la petición estándar USB Printer Class
    /// `GET_PORT_STATUS` (control IN) o, en Windows, el IOCTL de solo lectura
    /// `IOCTL_USBPRINT_GET_LPT_STATUS` del driver `usbprint`. No escribe en la
    /// impresora ni accede a la EEPROM.
    fn read_port_status(&self, device: &UsbDevice) -> oxidink_core::Result<u8>;
}
