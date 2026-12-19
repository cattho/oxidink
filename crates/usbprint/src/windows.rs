// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Implementación Windows basada en el driver `usbprint`.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED,
};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use winreg::RegKey;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};

/// `IOCTL_USBPRINT_GET_LPT_STATUS` de `usbprint.h`.
///
/// `CTL_CODE(FILE_DEVICE_UNKNOWN, USBPRINT_IOCTL_INDEX + 12, METHOD_BUFFERED,
/// FILE_ANY_ACCESS)` con `FILE_DEVICE_UNKNOWN = 0x22` y
/// `USBPRINT_IOCTL_INDEX = 0`. Es una operación de solo lectura que devuelve el
/// byte de estado estándar del puerto.
const IOCTL_USBPRINT_GET_LPT_STATUS: u32 = 0x0022_0030;

/// `IOCTL_USBPRINT_GET_1284_ID` de `usbprint.h`.
///
/// `CTL_CODE(FILE_DEVICE_UNKNOWN, USBPRINT_IOCTL_INDEX + 13, METHOD_BUFFERED,
/// FILE_ANY_ACCESS)` con `FILE_DEVICE_UNKNOWN = 0x22` y
/// `USBPRINT_IOCTL_INDEX = 0`. Es una operación de solo lectura.
const IOCTL_USBPRINT_GET_1284_ID: u32 = 0x0022_0034;

/// Tamaño máximo del búfer de salida. La documentación de Microsoft recomienda
/// no superar 4094 bytes para evitar el error 23 en algunas impresoras.
const DEVICE_ID_BUFFER_LEN: usize = 4094;

/// La documentación describe un DWORD de salida, aunque el driver devuelve un
/// único byte de estado; se reserva el DWORD completo y se toma el primer byte.
const LPT_STATUS_BUFFER_LEN: usize = 4;

/// `ERROR_IO_PENDING` de Win32: la E/S solapada quedó pendiente.
const ERROR_IO_PENDING: u32 = 997;

const USB_MONITOR_PORTS_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Print\Monitors\USB Monitor\Ports";

/// Lee la cadena IEEE 1284 de una impresora USB gestionada por `usbprint`.
///
/// Busca en el registro de Windows el puerto USB Monitor cuyo dispositivo
/// padre coincide con el VID/PID indicado y envía `IOCTL_USBPRINT_GET_1284_ID`
/// a su interfaz. Devuelve los bytes crudos tal como los entrega el driver.
///
/// Devuelve `None` si no hay ningún puerto coincidente, si no se puede abrir la
/// interfaz o si el IOCTL falla. No escribe en la impresora.
#[must_use]
pub fn read_ieee1284_id(vendor_id: u16, product_id: u16) -> Option<Vec<u8>> {
    for device_path in matching_device_paths(vendor_id, product_id) {
        if let Some(response) = read_ioctl(
            &device_path,
            IOCTL_USBPRINT_GET_1284_ID,
            DEVICE_ID_BUFFER_LEN,
        ) {
            return Some(response);
        }
    }

    None
}

/// Lee el estado básico del puerto de una impresora USB gestionada por
/// `usbprint`.
///
/// Envía `IOCTL_USBPRINT_GET_LPT_STATUS` (solo lectura) a la interfaz de
/// impresión y devuelve el byte de estado estándar. No escribe en la impresora.
#[must_use]
pub fn read_port_status(vendor_id: u16, product_id: u16) -> Option<u8> {
    for device_path in matching_device_paths(vendor_id, product_id) {
        if let Some(response) = read_ioctl(
            &device_path,
            IOCTL_USBPRINT_GET_LPT_STATUS,
            LPT_STATUS_BUFFER_LEN,
        ) {
            if let Some(&status) = response.first() {
                return Some(status);
            }
        }
    }

    None
}

/// Sesión de E/S cruda sobre la interfaz `usbprint` de una impresora USB.
///
/// Abre el dispositivo de interfaz con `GENERIC_READ | GENERIC_WRITE` y envía
/// y recibe datos por los canales bulk de la impresora, igual que el monitor de
/// puerto USB de Windows. No sustituye el controlador de impresión ni instala
/// otro controlador; comparte el mismo conducto que `usbmon.dll`.
///
/// Esta sesión no imprime ni interpreta los datos: el llamador debe usarla
/// únicamente para sesiones de protocolo controladas (como IEEE 1284.4 / D4 y
/// acceso a la EEPROM) y no mientras haya un trabajo de impresión en curso. Las
/// lecturas y escrituras usan E/S solapada con tiempo de espera para no
/// bloquear indefinidamente.
///
/// La sesión es capaz de escribir en la impresora; el backend de Oxidink solo
/// la emplea tras una copia de seguridad verificada y una confirmación
/// explícita del usuario (véase `docs/SAFETY.md`).
pub struct RawPrinter {
    handle: HANDLE,
}

impl RawPrinter {
    /// Abre la primera interfaz `usbprint` que corresponda al VID/PID indicado.
    ///
    /// # Errors
    ///
    /// Devuelve un error de E/S si no hay ningún puerto USB Monitor con ese
    /// VID/PID o si Windows no permite abrir su interfaz en lectura y escritura.
    pub fn open(vendor_id: u16, product_id: u16) -> io::Result<Self> {
        let paths = matching_device_paths(vendor_id, product_id);
        if paths.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "no se encontró ninguna interfaz usbprint para {vendor_id:04x}:{product_id:04x}"
                ),
            ));
        }

        let mut last_error = None;
        for path in paths {
            match open_raw_handle(&path) {
                Ok(handle) => return Ok(Self { handle }),
                Err(error) => last_error = Some(error),
            }
        }

        Err(last_error.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no se pudo abrir ninguna interfaz usbprint",
            )
        }))
    }

    /// Escribe todos los bytes en la impresora antes de que venza `timeout`.
    ///
    /// # Errors
    ///
    /// Devuelve un error de E/S si Windows rechaza la escritura, si se agota el
    /// tiempo de espera o si la impresora deja de aceptar datos.
    pub fn write_all(&mut self, data: &[u8], timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        let mut offset = 0;
        while offset < data.len() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timeout_error("escritura"));
            }
            let written = overlapped_write(self.handle, &data[offset..], remaining)?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "usbprint aceptó una escritura de cero bytes",
                ));
            }
            offset += written;
        }
        Ok(())
    }

    /// Lee un bloque de datos de la impresora antes de que venza `timeout`.
    ///
    /// Los paquetes USB de longitud cero se ignoran y se sigue esperando hasta
    /// recibir datos o agotar el tiempo. Devuelve `Ok(None)` si vence `timeout`
    /// sin recibir datos, y `Ok(Some(bytes))` con los bytes recibidos.
    ///
    /// # Errors
    ///
    /// Devuelve un error de E/S si la transferencia falla o si el dispositivo
    /// se desconecta.
    pub fn read(&mut self, max_len: usize, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let max_len = max_len.clamp(1, 65_536);
        let mut buffer = vec![0u8; max_len];
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            match overlapped_read(self.handle, &mut buffer, remaining)? {
                // Paquete de longitud cero: seguir esperando datos.
                Some(0) => {}
                Some(received) => return Ok(Some(buffer[..received].to_vec())),
                None => return Ok(None),
            }
        }
    }
}

impl Drop for RawPrinter {
    fn drop(&mut self) {
        // SAFETY: `self.handle` se abrió correctamente en `RawPrinter::open` y
        // solo se cierra aquí.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

/// Abre la ruta de interfaz `usbprint` con acceso de lectura/escritura y E/S
/// solapada.
fn open_raw_handle(device_path: &str) -> io::Result<HANDLE> {
    let path: Vec<u16> = std::ffi::OsStr::new(device_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `path` termina en NUL y vive hasta después de la llamada. El
    // handle se comprueba antes de devolverlo.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(handle)
    }
}

/// Ejecuta una lectura solapada con tiempo de espera.
///
/// Devuelve `Ok(None)` si vence `timeout`, `Ok(Some(0))` para un paquete de
/// longitud cero y `Ok(Some(n))` con los bytes recibidos.
fn overlapped_read(
    handle: HANDLE,
    buffer: &mut [u8],
    timeout: Duration,
) -> io::Result<Option<usize>> {
    let event = create_event()?;
    let mut overlapped: OVERLAPPED = zeroed_overlapped(event);
    let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    let mut direct = 0u32;

    // SAFETY: `buffer` es válido para `len` bytes, `overlapped` es válido y el
    // handle se abrió para lectura con E/S solapada.
    let started = unsafe {
        ReadFile(
            handle,
            buffer.as_mut_ptr(),
            len,
            &mut direct,
            &mut overlapped,
        )
    };
    let outcome = if started != 0 {
        // La operación terminó de forma inmediata.
        Ok(Some(usize::try_from(direct).unwrap_or(usize::MAX)))
    } else {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            Err(error)
        } else {
            match wait_overlapped(handle, event, &overlapped, timeout)? {
                true => transferred(handle, &overlapped).map(Some),
                false => Ok(None),
            }
        }
    };

    // SAFETY: el evento se creó en esta función y la operación ya terminó o se
    // canceló y esperó antes de cerrarlo.
    unsafe {
        CloseHandle(event);
    }
    outcome
}

/// Ejecuta una escritura solapada con tiempo de espera y devuelve los bytes
/// escritos.
fn overlapped_write(handle: HANDLE, data: &[u8], timeout: Duration) -> io::Result<usize> {
    let event = create_event()?;
    let mut overlapped: OVERLAPPED = zeroed_overlapped(event);
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let mut direct = 0u32;

    // SAFETY: `data` es válido para `len` bytes, `overlapped` es válido y el
    // handle se abrió para escritura con E/S solapada.
    let started = unsafe { WriteFile(handle, data.as_ptr(), len, &mut direct, &mut overlapped) };
    let outcome = if started != 0 {
        Ok(usize::try_from(direct).unwrap_or(usize::MAX))
    } else {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            Err(error)
        } else {
            match wait_overlapped(handle, event, &overlapped, timeout)? {
                true => transferred(handle, &overlapped),
                false => Err(timeout_error("escritura")),
            }
        }
    };

    // SAFETY: el evento se creó en esta función y la operación ya terminó o se
    // canceló y esperó antes de cerrarlo.
    unsafe {
        CloseHandle(event);
    }
    outcome
}

/// Crea un evento manual para E/S solapada.
fn create_event() -> io::Result<HANDLE> {
    // SAFETY: todos los parámetros opcionales se pasan nulos.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(event)
    }
}

/// Prepara una estructura `OVERLAPPED` en cero asociada al evento indicado.
fn zeroed_overlapped(event: HANDLE) -> OVERLAPPED {
    // SAFETY: `OVERLAPPED` es una estructura plana de Win32; todos sus campos
    // admiten cero y `hEvent` se asigna al evento recién creado.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.hEvent = event;
    overlapped
}

/// Espera a que termine una operación solapada.
///
/// Devuelve `Ok(true)` si terminó, `Ok(false)` si venció el tiempo (tras
/// cancelar la operación y esperar a que el sistema la libere) y `Err` si falló
/// la espera.
fn wait_overlapped(
    handle: HANDLE,
    event: HANDLE,
    overlapped: &OVERLAPPED,
    timeout: Duration,
) -> io::Result<bool> {
    let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: `event` es un evento válido creado por `CreateEventW`.
    match unsafe { WaitForSingleObject(event, millis) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => {
            // SAFETY: `overlapped` pertenece a una operación pendiente sobre
            // `handle`; se cancela y se espera a que termine antes de que el
            // llamador libere el búfer o la estructura.
            unsafe {
                CancelIoEx(handle, overlapped);
                let mut ignored = 0u32;
                GetOverlappedResult(handle, overlapped, &mut ignored, 1);
            }
            Ok(false)
        }
        _ => Err(io::Error::last_os_error()),
    }
}

/// Obtiene el número de bytes transferidos por una operación solapada ya
/// completada.
fn transferred(handle: HANDLE, overlapped: &OVERLAPPED) -> io::Result<usize> {
    let mut count = 0u32;
    // SAFETY: `overlapped` corresponde a una operación ya completada o
    // cancelada sobre `handle`.
    let ok = unsafe { GetOverlappedResult(handle, overlapped, &mut count, 0) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }
}

/// Error de tiempo de espera agotado.
fn timeout_error(operation: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("tiempo de espera agotado en la {operation} usbprint"),
    )
}

/// Devuelve las rutas de los puertos USB Monitor cuyo `Parent Device Id`
/// coincide con el VID/PID indicado.
///
/// Puede haber entradas obsoletas en el registro; por eso se devuelven todas
/// para intentar abrirlas en orden hasta que una responda.
fn matching_device_paths(vendor_id: u16, product_id: u16) -> Vec<String> {
    let Ok(ports) =
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(USB_MONITOR_PORTS_KEY, KEY_READ)
    else {
        return Vec::new();
    };

    let mut paths = Vec::new();
    for name in ports.enum_keys().flatten() {
        let Ok(port) = ports.open_subkey_with_flags(&name, KEY_READ) else {
            continue;
        };
        let Ok(parent) = port.get_value::<String, _>("Parent Device Id") else {
            continue;
        };
        if !parent_matches(&parent, vendor_id, product_id) {
            continue;
        }
        if let Ok(device_path) = port.get_value::<String, _>("Device Path") {
            paths.push(device_path);
        }
    }

    paths
}

/// Comprueba si un `Parent Device Id` de USB Monitor corresponde al VID/PID.
fn parent_matches(parent: &str, vendor_id: u16, product_id: u16) -> bool {
    let wanted = format!("VID_{vendor_id:04X}&PID_{product_id:04X}");
    parent.to_ascii_uppercase().contains(&wanted)
}

/// Abre la interfaz `usbprint` con acceso 0 y envía un IOCTL de solo lectura.
///
/// No se aporta búfer de entrada y el handle se cierra siempre antes de volver.
/// Devuelve los bytes escritos por el driver o `None` si algo falla.
fn read_ioctl(device_path: &str, ioctl: u32, output_len: usize) -> Option<Vec<u8>> {
    let output_len_u32 = u32::try_from(output_len).ok()?;
    let path: Vec<u16> = std::ffi::OsStr::new(device_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `path` termina en NUL y vive hasta después de la llamada.
    // Se abre con acceso 0 porque los IOCTL usados son FILE_ANY_ACCESS y no se
    // leen ni escriben datos de impresión. El handle se comprueba y se cierra
    // al final.
    let handle: HANDLE = unsafe {
        CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }

    let mut buffer = vec![0u8; output_len];
    let mut returned = 0u32;

    // SAFETY: `handle` es un handle válido abierto arriba; el búfer de salida
    // es válido para `output_len` bytes y `returned` apunta a una variable
    // local. Los IOCTL usados solo leen de la impresora.
    let ok = unsafe {
        DeviceIoControl(
            handle,
            ioctl,
            std::ptr::null(),
            0,
            buffer.as_mut_ptr().cast::<c_void>(),
            output_len_u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };

    // SAFETY: el handle se abrió en esta función y no se ha cerrado todavía;
    // se cierra exactamente una vez.
    unsafe {
        CloseHandle(handle);
    }

    if ok == 0 {
        return None;
    }

    let returned = usize::try_from(returned).ok()?;
    if returned == 0 || returned > buffer.len() {
        return None;
    }
    buffer.truncate(returned);
    Some(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_composite_and_simple_parent_ids() {
        assert!(parent_matches(
            r"USB\VID_04B8&PID_1188\584147433134333404",
            0x04b8,
            0x1188
        ));
        assert!(parent_matches(
            r"USB\VID_04B8&PID_1188&MI_01\7&1e249702&0&0001",
            0x04B8,
            0x1188
        ));
        assert!(parent_matches(
            r"usb\vid_04b8&pid_1188\serial",
            0x04b8,
            0x1188
        ));
    }

    #[test]
    fn rejects_other_vendor_or_product() {
        assert!(!parent_matches(
            r"USB\VID_04B8&PID_0007\serial",
            0x04b8,
            0x1188
        ));
        assert!(!parent_matches(
            r"USB\VID_046D&PID_1188\serial",
            0x04b8,
            0x1188
        ));
        assert!(!parent_matches(
            r"USB\ROOT_HUB30\5&1888FBF0&0&0",
            0x04b8,
            0x1188
        ));
    }
}
