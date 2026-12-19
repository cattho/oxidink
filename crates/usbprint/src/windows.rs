// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Implementación Windows basada en el driver `usbprint`.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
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
