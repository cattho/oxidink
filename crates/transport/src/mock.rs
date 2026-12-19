// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Transporte simulado para pruebas sin impresora.

use oxidink_core::{CoreError, Result};

use crate::{DeviceHandle, Transport, UsbDevice, UsbDeviceInfo};

/// Estado estándar en reposo: sin error, seleccionada y con papel (`0x18`).
const IDLE_PORT_STATUS: u8 = 0x18;

/// Transporte en memoria que simula dispositivos USB.
///
/// Permite probar backends y la CLI sin hardware. Cada dispositivo se registra
/// con la respuesta IEEE 1284 y el estado de puerto que devolverá (o con los
/// errores que simulará).
#[derive(Debug, Clone, Default)]
pub struct MockTransport {
    devices: Vec<MockDevice>,
    discover_error: Option<String>,
}

#[derive(Debug, Clone)]
struct MockDevice {
    info: UsbDeviceInfo,
    response: std::result::Result<String, String>,
    status: std::result::Result<u8, String>,
}

impl MockTransport {
    /// Crea un transporte simulado sin dispositivos.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade un dispositivo simulado que responde con la cadena IEEE 1284
    /// indicada y el estado de puerto en reposo (`0x18`).
    #[must_use]
    pub fn with_ieee1284(mut self, info: UsbDeviceInfo, id: impl Into<String>) -> Self {
        self.devices.push(MockDevice {
            info,
            response: Ok(id.into()),
            status: Ok(IDLE_PORT_STATUS),
        });
        self
    }

    /// Añade un dispositivo simulado con la cadena IEEE 1284 y el estado de
    /// puerto indicados.
    #[must_use]
    pub fn with_ieee1284_and_status(
        mut self,
        info: UsbDeviceInfo,
        id: impl Into<String>,
        status: u8,
    ) -> Self {
        self.devices.push(MockDevice {
            info,
            response: Ok(id.into()),
            status: Ok(status),
        });
        self
    }

    /// Añade un dispositivo simulado cuya lectura IEEE 1284 falla con `error`.
    ///
    /// El estado de puerto queda en reposo (`0x18`).
    #[must_use]
    pub fn with_read_error(mut self, info: UsbDeviceInfo, error: impl Into<String>) -> Self {
        self.devices.push(MockDevice {
            info,
            response: Err(error.into()),
            status: Ok(IDLE_PORT_STATUS),
        });
        self
    }

    /// Añade un dispositivo simulado que solo responde a
    /// [`Transport::read_port_status`] con el byte indicado.
    #[must_use]
    pub fn with_port_status(mut self, info: UsbDeviceInfo, status: u8) -> Self {
        self.devices.push(MockDevice {
            info,
            response: Err("lectura IEEE 1284 no configurada".to_owned()),
            status: Ok(status),
        });
        self
    }

    /// Añade un dispositivo simulado cuya lectura de estado falla con `error`.
    #[must_use]
    pub fn with_status_error(mut self, info: UsbDeviceInfo, error: impl Into<String>) -> Self {
        self.devices.push(MockDevice {
            info,
            response: Err("lectura IEEE 1284 no configurada".to_owned()),
            status: Err(error.into()),
        });
        self
    }

    /// Hace que [`Transport::discover`] falle con el mensaje indicado.
    #[must_use]
    pub fn failing_discover(mut self, error: impl Into<String>) -> Self {
        self.discover_error = Some(error.into());
        self
    }

    /// Número de dispositivos simulados registrados.
    #[must_use]
    pub fn len(&self) -> usize {
        self.devices.len()
    }

    /// Indica si no hay dispositivos simulados registrados.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
}

impl Transport for MockTransport {
    fn discover(&self) -> Result<Vec<UsbDevice>> {
        if let Some(error) = &self.discover_error {
            return Err(CoreError::Transport(error.clone()));
        }

        Ok(self
            .devices
            .iter()
            .map(|device| UsbDevice {
                info: device.info.clone(),
                handle: DeviceHandle::Mock {
                    response: device.response.clone(),
                    status: device.status.clone(),
                },
            })
            .collect())
    }

    fn read_ieee1284_id(&self, device: &UsbDevice) -> Result<String> {
        match &device.handle {
            DeviceHandle::Mock { response, .. } => response.clone().map_err(CoreError::Transport),
            DeviceHandle::Usb(_) => Err(CoreError::Transport(
                "el dispositivo no pertenece a MockTransport".to_owned(),
            )),
        }
    }

    fn read_port_status(&self, device: &UsbDevice) -> Result<u8> {
        match &device.handle {
            DeviceHandle::Mock { status, .. } => status.clone().map_err(CoreError::Transport),
            DeviceHandle::Usb(_) => Err(CoreError::Transport(
                "el dispositivo no pertenece a MockTransport".to_owned(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_devices_in_registration_order() {
        let first = UsbDeviceInfo::new("usb:001:002", 0x04b8, 0x0001);
        let second = UsbDeviceInfo::new("usb:001:003", 0x046d, 0xc52b);
        let transport = MockTransport::new()
            .with_ieee1284(first.clone(), "MFG:EPSON;MDL:L220;")
            .with_read_error(second.clone(), "permiso denegado");

        assert_eq!(transport.len(), 2);
        assert!(!transport.is_empty());

        let devices = transport.discover().expect("discover debe funcionar");
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].info(), &first);
        assert_eq!(devices[1].info(), &second);
    }

    #[test]
    fn returns_registered_ieee1284_id() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x0001);
        let transport = MockTransport::new().with_ieee1284(info, "MFG:EPSON;MDL:L220;");
        let devices = transport.discover().expect("discover debe funcionar");

        let id = transport
            .read_ieee1284_id(&devices[0])
            .expect("la lectura debe funcionar");

        assert_eq!(id, "MFG:EPSON;MDL:L220;");
    }

    #[test]
    fn returns_registered_read_error() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x0001);
        let transport = MockTransport::new().with_read_error(info, "dispositivo ocupado");
        let devices = transport.discover().expect("discover debe funcionar");

        let error = transport
            .read_ieee1284_id(&devices[0])
            .expect_err("la lectura debe fallar");

        assert_eq!(
            error,
            CoreError::Transport("dispositivo ocupado".to_owned())
        );
    }

    #[test]
    fn returns_idle_status_by_default() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x0001);
        let transport = MockTransport::new().with_ieee1284(info, "MFG:EPSON;MDL:L220 Series;");
        let devices = transport.discover().expect("discover debe funcionar");

        let status = transport
            .read_port_status(&devices[0])
            .expect("la lectura de estado debe funcionar");

        assert_eq!(status, 0x18);
    }

    #[test]
    fn returns_registered_port_status() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x0001);
        let transport = MockTransport::new().with_port_status(info, 0x38);
        let devices = transport.discover().expect("discover debe funcionar");

        let status = transport
            .read_port_status(&devices[0])
            .expect("la lectura de estado debe funcionar");

        assert_eq!(status, 0x38);
    }

    #[test]
    fn returns_registered_status_error() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x0001);
        let transport = MockTransport::new().with_status_error(info, "sin respuesta de estado");
        let devices = transport.discover().expect("discover debe funcionar");

        let error = transport
            .read_port_status(&devices[0])
            .expect_err("la lectura de estado debe fallar");

        assert_eq!(
            error,
            CoreError::Transport("sin respuesta de estado".to_owned())
        );
    }

    #[test]
    fn propagates_discover_failure() {
        let transport = MockTransport::new().failing_discover("sin acceso al bus USB");

        let error = transport.discover().expect_err("discover debe fallar");

        assert_eq!(
            error,
            CoreError::Transport("sin acceso al bus USB".to_owned())
        );
    }

    #[test]
    fn empty_transport_is_empty() {
        let transport = MockTransport::new();

        assert!(transport.is_empty());
        assert!(
            transport
                .discover()
                .expect("discover debe funcionar")
                .is_empty()
        );
    }
}
