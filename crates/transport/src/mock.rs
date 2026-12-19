// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Transporte simulado para pruebas sin impresora.

use std::sync::{Arc, Mutex};

use oxidink_core::{CoreError, Result};

use crate::{DeviceHandle, Transport, UsbDevice, UsbDeviceInfo};

/// Estado estándar en reposo: sin error, seleccionada y con papel (`0x18`).
const IDLE_PORT_STATUS: u8 = 0x18;

/// EEPROM simulada en memoria para [`MockTransport`].
#[derive(Debug)]
pub(crate) struct MockEeprom {
    rkey: u16,
    wkey: Vec<u8>,
    memory: Vec<u8>,
    fail_read_at: Option<u16>,
    fail_write_at: Option<u16>,
    fail_next_write: Option<u16>,
    corrupt_next_write: Option<u16>,
    read_count: usize,
    flip_reads_from: Option<usize>,
    write_log: Vec<(u16, u8)>,
}

impl MockEeprom {
    fn new(rkey: u16, wkey: Vec<u8>, memory: Vec<u8>) -> Self {
        Self {
            rkey,
            wkey,
            memory,
            fail_read_at: None,
            fail_write_at: None,
            fail_next_write: None,
            corrupt_next_write: None,
            read_count: 0,
            flip_reads_from: None,
            write_log: Vec::new(),
        }
    }

    fn read(&mut self, rkey: u16, address: u16) -> Result<u8> {
        if rkey != self.rkey {
            return Err(CoreError::Transport(format!(
                "clave de lectura incorrecta en la EEPROM simulada (se esperaba 0x{:04x})",
                self.rkey
            )));
        }
        if self.fail_read_at == Some(address) {
            return Err(CoreError::Transport(format!(
                "fallo de lectura simulado en 0x{address:04x}"
            )));
        }
        let completed_reads = self.read_count;
        self.read_count += 1;
        let value = self
            .memory
            .get(usize::from(address))
            .copied()
            .ok_or_else(|| {
                CoreError::Transport(format!(
                    "dirección 0x{address:04x} fuera de la EEPROM simulada"
                ))
            })?;
        if self
            .flip_reads_from
            .is_some_and(|from| completed_reads >= from)
        {
            Ok(value ^ 0xff)
        } else {
            Ok(value)
        }
    }

    fn write(&mut self, rkey: u16, wkey: &[u8], address: u16, value: u8) -> Result<()> {
        if rkey != self.rkey {
            return Err(CoreError::Transport(format!(
                "clave de lectura incorrecta en la EEPROM simulada (se esperaba 0x{:04x})",
                self.rkey
            )));
        }
        if wkey != self.wkey.as_slice() {
            return Err(CoreError::Transport(
                "clave de escritura incorrecta en la EEPROM simulada".to_owned(),
            ));
        }
        if self.fail_write_at == Some(address) {
            return Err(CoreError::Transport(format!(
                "fallo de escritura simulado en 0x{address:04x}"
            )));
        }
        if self.fail_next_write == Some(address) {
            self.fail_next_write = None;
            return Err(CoreError::Transport(format!(
                "fallo de escritura simulado (una vez) en 0x{address:04x}"
            )));
        }
        let offset = usize::from(address);
        if offset >= self.memory.len() {
            return Err(CoreError::Transport(format!(
                "dirección 0x{address:04x} fuera de la EEPROM simulada"
            )));
        }
        self.write_log.push((address, value));
        if self.corrupt_next_write == Some(address) {
            self.corrupt_next_write = None;
        } else {
            self.memory[offset] = value;
        }
        Ok(())
    }
}

/// Transporte en memoria que simula dispositivos USB.
///
/// Permite probar backends y la CLI sin hardware. Cada dispositivo se registra
/// con la respuesta IEEE 1284 y el estado de puerto que devolverá (o con los
/// errores que simulará). Opcionalmente puede incluir una EEPROM simulada para
/// probar el respaldo y el reseteo de contadores sin tocar hardware.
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
    eeprom: Option<Arc<Mutex<MockEeprom>>>,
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
            eeprom: None,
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
            eeprom: None,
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
            eeprom: None,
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
            eeprom: None,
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
            eeprom: None,
        });
        self
    }

    /// Añade un dispositivo simulado con EEPROM en memoria.
    ///
    /// La memoria se direcciona desde `0x0000`; las lecturas y escrituras
    /// comprueban `rkey` y `wkey` igual que el protocolo real.
    #[must_use]
    pub fn with_eeprom(
        mut self,
        info: UsbDeviceInfo,
        id: impl Into<String>,
        rkey: u16,
        wkey: impl Into<Vec<u8>>,
        memory: Vec<u8>,
    ) -> Self {
        self.devices.push(MockDevice {
            info,
            response: Ok(id.into()),
            status: Ok(IDLE_PORT_STATUS),
            eeprom: Some(Arc::new(Mutex::new(MockEeprom::new(
                rkey,
                wkey.into(),
                memory,
            )))),
        });
        self
    }

    fn eeprom_by_port(&self, port: &str) -> Option<&Arc<Mutex<MockEeprom>>> {
        self.devices
            .iter()
            .find(|device| device.info.port == port)
            .and_then(|device| device.eeprom.as_ref())
    }

    /// Hace que la lectura de la dirección indicada falle en la EEPROM
    /// simulada del dispositivo `port`.
    #[must_use]
    pub fn failing_eeprom_read_at(self, port: &str, address: u16) -> Self {
        if let Some(eeprom) = self.eeprom_by_port(port).cloned()
            && let Ok(mut state) = eeprom.lock()
        {
            state.fail_read_at = Some(address);
        }
        self
    }

    /// Hace que la escritura de la dirección indicada falle en la EEPROM
    /// simulada del dispositivo `port`.
    #[must_use]
    pub fn failing_eeprom_write_at(self, port: &str, address: u16) -> Self {
        if let Some(eeprom) = self.eeprom_by_port(port).cloned()
            && let Ok(mut state) = eeprom.lock()
        {
            state.fail_write_at = Some(address);
        }
        self
    }

    /// Hace que la próxima escritura en la dirección indicada falle una sola
    /// vez en la EEPROM simulada del dispositivo `port`.
    #[must_use]
    pub fn failing_next_eeprom_write_at(self, port: &str, address: u16) -> Self {
        if let Some(eeprom) = self.eeprom_by_port(port).cloned()
            && let Ok(mut state) = eeprom.lock()
        {
            state.fail_next_write = Some(address);
        }
        self
    }

    /// Hace que la próxima escritura en la dirección indicada devuelva éxito
    /// pero no modifique la EEPROM simulada, para probar la verificación
    /// posterior.
    #[must_use]
    pub fn corrupting_next_eeprom_write_at(self, port: &str, address: u16) -> Self {
        if let Some(eeprom) = self.eeprom_by_port(port).cloned()
            && let Ok(mut state) = eeprom.lock()
        {
            state.corrupt_next_write = Some(address);
        }
        self
    }

    /// Hace que las lecturas posteriores a las primeras `completed_reads`
    /// devuelvan el byte complementado, para probar lecturas inestables.
    #[must_use]
    pub fn flipping_eeprom_reads_from(self, port: &str, completed_reads: usize) -> Self {
        if let Some(eeprom) = self.eeprom_by_port(port).cloned()
            && let Ok(mut state) = eeprom.lock()
        {
            state.flip_reads_from = Some(completed_reads);
        }
        self
    }

    /// Copia del contenido actual de la EEPROM simulada del dispositivo `port`.
    #[must_use]
    pub fn eeprom_bytes(&self, port: &str) -> Option<Vec<u8>> {
        let eeprom = self.eeprom_by_port(port)?;
        let state = eeprom.lock().ok()?;
        Some(state.memory.clone())
    }

    /// Número de lecturas de bytes completadas en la EEPROM simulada del
    /// dispositivo `port`.
    #[must_use]
    pub fn eeprom_read_count(&self, port: &str) -> usize {
        self.eeprom_by_port(port)
            .and_then(|eeprom| eeprom.lock().ok().map(|state| state.read_count))
            .unwrap_or_default()
    }

    /// Direcciones y valores de las escrituras aceptadas por la EEPROM
    /// simulada del dispositivo `port`, en orden.
    #[must_use]
    pub fn eeprom_write_log(&self, port: &str) -> Vec<(u16, u8)> {
        self.eeprom_by_port(port)
            .and_then(|eeprom| eeprom.lock().ok().map(|state| state.write_log.clone()))
            .unwrap_or_default()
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
                    eeprom: device.eeprom.clone(),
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

    fn read_eeprom(&self, device: &UsbDevice, rkey: u16, addresses: &[u16]) -> Result<Vec<u8>> {
        let DeviceHandle::Mock {
            eeprom: Some(eeprom),
            ..
        } = &device.handle
        else {
            return Err(match &device.handle {
                DeviceHandle::Mock { eeprom: None, .. } => CoreError::Transport(
                    "la EEPROM simulada no está configurada para este dispositivo".to_owned(),
                ),
                _ => CoreError::Transport("el dispositivo no pertenece a MockTransport".to_owned()),
            });
        };
        let mut state = eeprom.lock().map_err(|_| {
            CoreError::Transport("el estado de la EEPROM simulada está bloqueado".to_owned())
        })?;
        addresses
            .iter()
            .map(|&address| state.read(rkey, address))
            .collect()
    }

    fn write_eeprom(
        &self,
        device: &UsbDevice,
        rkey: u16,
        wkey: &[u8],
        writes: &[(u16, u8)],
    ) -> Result<()> {
        if wkey.len() != 8 {
            return Err(CoreError::InvalidData(format!(
                "la clave de escritura debe medir 8 bytes (mide {})",
                wkey.len()
            )));
        }
        let DeviceHandle::Mock {
            eeprom: Some(eeprom),
            ..
        } = &device.handle
        else {
            return Err(match &device.handle {
                DeviceHandle::Mock { eeprom: None, .. } => CoreError::Transport(
                    "la EEPROM simulada no está configurada para este dispositivo".to_owned(),
                ),
                _ => CoreError::Transport("el dispositivo no pertenece a MockTransport".to_owned()),
            });
        };
        let mut state = eeprom.lock().map_err(|_| {
            CoreError::Transport("el estado de la EEPROM simulada está bloqueado".to_owned())
        })?;
        for &(address, value) in writes {
            state.write(rkey, wkey, address, value)?;
        }
        Ok(())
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

    #[test]
    fn mock_eeprom_reads_and_writes_with_matching_keys() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x1188);
        let memory = vec![0x11, 0x22, 0x33, 0x44];
        let transport = MockTransport::new().with_eeprom(
            info,
            "MFG:EPSON;MDL:EPSON L3210 Series;",
            0x364a,
            b"Nbsjcbzb",
            memory,
        );
        let devices = transport.discover().expect("discover debe funcionar");
        let device = &devices[0];

        let values = transport
            .read_eeprom(device, 0x364a, &[0x0000, 0x0002, 0x0003])
            .expect("la lectura debe funcionar");
        assert_eq!(values, vec![0x11, 0x33, 0x44]);

        transport
            .write_eeprom(
                device,
                0x364a,
                b"Nbsjcbzb",
                &[(0x0001, 0xaa), (0x0003, 0x00)],
            )
            .expect("la escritura debe funcionar");

        assert_eq!(
            transport.eeprom_bytes("usb:001:004"),
            Some(vec![0x11, 0xaa, 0x33, 0x00])
        );
        assert_eq!(
            transport.eeprom_write_log("usb:001:004"),
            vec![(0x0001, 0xaa), (0x0003, 0x00)]
        );
    }

    #[test]
    fn mock_eeprom_rejects_wrong_keys_and_invalid_addresses() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x1188);
        let transport = MockTransport::new().with_eeprom(
            info,
            "MFG:EPSON;MDL:EPSON L3210 Series;",
            0x364a,
            b"Nbsjcbzb",
            vec![0x11, 0x22],
        );
        let devices = transport.discover().expect("discover debe funcionar");
        let device = &devices[0];

        assert!(matches!(
            transport.read_eeprom(device, 0x0000, &[0x0000]),
            Err(CoreError::Transport(_))
        ));
        assert!(matches!(
            transport.read_eeprom(device, 0x364a, &[0x0002]),
            Err(CoreError::Transport(_))
        ));
        assert!(matches!(
            transport.write_eeprom(device, 0x364a, b"WrongKey", &[(0x0000, 0x00)]),
            Err(CoreError::Transport(_))
        ));
        assert!(matches!(
            transport.write_eeprom(device, 0x364a, b"short", &[(0x0000, 0x00)]),
            Err(CoreError::InvalidData(_))
        ));
        assert!(matches!(
            transport.write_eeprom(device, 0x364a, b"Nbsjcbzb", &[(0x0002, 0x00)]),
            Err(CoreError::Transport(_))
        ));
        assert_eq!(
            transport.eeprom_bytes("usb:001:004"),
            Some(vec![0x11, 0x22])
        );
        assert!(transport.eeprom_write_log("usb:001:004").is_empty());
    }

    #[test]
    fn mock_eeprom_simulates_read_write_and_verification_failures() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x1188);
        let transport = MockTransport::new()
            .with_eeprom(
                info,
                "MFG:EPSON;MDL:EPSON L3210 Series;",
                0x364a,
                b"Nbsjcbzb",
                vec![0x10, 0x20, 0x30],
            )
            .failing_eeprom_read_at("usb:001:004", 0x0001)
            .failing_eeprom_write_at("usb:001:004", 0x0002)
            .corrupting_next_eeprom_write_at("usb:001:004", 0x0000);
        let devices = transport.discover().expect("discover debe funcionar");
        let device = &devices[0];

        assert!(matches!(
            transport.read_eeprom(device, 0x364a, &[0x0000, 0x0001]),
            Err(CoreError::Transport(message)) if message.contains("fallo de lectura simulado")
        ));
        assert!(matches!(
            transport.write_eeprom(device, 0x364a, b"Nbsjcbzb", &[(0x0000, 0x99)]),
            Ok(())
        ));
        assert_eq!(
            transport.eeprom_bytes("usb:001:004"),
            Some(vec![0x10, 0x20, 0x30]),
            "la escritura corrupta no debe aplicarse"
        );
        assert!(matches!(
            transport.write_eeprom(
                device,
                0x364a,
                b"Nbsjcbzb",
                &[(0x0001, 0xaa), (0x0002, 0xbb)]
            ),
            Err(CoreError::Transport(message)) if message.contains("fallo de escritura simulado")
        ));
        assert_eq!(
            transport.eeprom_bytes("usb:001:004"),
            Some(vec![0x10, 0xaa, 0x30]),
            "la escritura anterior al fallo sí se aplica"
        );
    }

    #[test]
    fn mock_without_eeprom_reports_eeprom_not_configured() {
        let info = UsbDeviceInfo::new("usb:001:004", 0x04b8, 0x0001);
        let transport = MockTransport::new().with_ieee1284(info, "MFG:EPSON;MDL:L220;");
        let devices = transport.discover().expect("discover debe funcionar");

        assert!(matches!(
            transport.read_eeprom(&devices[0], 0x0282, &[0x0000]),
            Err(CoreError::Transport(message)) if message.contains("no está configurada")
        ));
        assert!(matches!(
            transport.write_eeprom(&devices[0], 0x0282, b"Hfscfsb+", &[(0x0000, 0x00)]),
            Err(CoreError::Transport(message)) if message.contains("no está configurada")
        ));
    }
}
