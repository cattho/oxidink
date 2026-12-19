// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Backend para impresoras Epson.
//!
//! Implementa:
//!
//! - [`PrinterBackend::detect`]: enumera los dispositivos USB con Vendor ID de
//!   Epson (`0x04b8`) y lee su cadena IEEE 1284.
//! - [`PrinterBackend::read_status`]: consulta el estado básico del puerto con
//!   la petición estándar USB Printer Class `GET_PORT_STATUS` (o el IOCTL de
//!   solo lectura de `usbprint` en Windows).
//! - [`PrinterBackend::backup_eeprom`]: lee dos veces la EEPROM completa del
//!   modelo verificado, comprueba que ambas lecturas coinciden y guarda una
//!   copia en disco que se relee y verifica (CRC-32) antes de darla por buena.
//! - [`PrinterBackend::prepare_waste_reset`]: valida la copia de seguridad,
//!   comprueba que la EEPROM actual coincide con ella y prepara el plan de
//!   reseteo sin escribir nada.
//! - [`PrinterBackend::reset_waste_counter`]: exige el plan y la confirmación
//!   explícita del usuario, escribe solo los bytes que difieren del objetivo,
//!   relee para verificar y restaura los valores previos si algo falla.
//!
//! Los datos de direcciones, valores de reseteo y clave de escritura de la
//! EPSON L3210 Series provienen de `oxidink-models` (reinkpy-fix, con permiso
//! explícito; véase `NOTICE` y `docs/SAFETY.md`). Las operaciones de escritura
//! siguen las reglas de `docs/SAFETY.md`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use oxidink_core::{
    CoreError, DetectedPrinter, DeviceId, EepromBackup, ExplicitConfirmation, PrinterBackend,
    PrinterStatus, Result, WasteResetEntry, WasteResetOutcome, WasteResetPlan,
};
use oxidink_models::{EepromSpec, ModelDatabase, PrinterModel};
use oxidink_transport::{Transport, UsbDevice};

/// Vendor ID USB de Seiko Epson Corporation.
pub const EPSON_VENDOR_ID: u16 = 0x04b8;

/// Número máximo de nombres de archivo que se prueban ante una colisión.
const MAX_BACKUP_NAME_ATTEMPTS: u32 = 1000;

/// Backend de impresoras Epson sobre un [`Transport`].
///
/// El transporte es genérico para poder usar [`UsbTransport`] en producción y
/// [`MockTransport`] en las pruebas.
///
/// [`UsbTransport`]: oxidink_transport::UsbTransport
/// [`MockTransport`]: oxidink_transport::MockTransport
#[derive(Debug, Clone)]
pub struct EpsonBackend<T: Transport> {
    transport: T,
    backup_dir: Option<PathBuf>,
}

impl<T: Transport> EpsonBackend<T> {
    /// Crea un backend Epson que usa el transporte indicado y guarda las copias
    /// de seguridad en la carpeta predeterminada del usuario.
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            backup_dir: None,
        }
    }

    /// Crea un backend Epson que guarda las copias de seguridad en
    /// `backup_dir`.
    ///
    /// Útil para pruebas y para interfaces que permitan elegir la carpeta.
    pub fn with_backup_dir(transport: T, backup_dir: impl Into<PathBuf>) -> Self {
        Self {
            transport,
            backup_dir: Some(backup_dir.into()),
        }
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

    /// Resuelve el modelo verificado de la impresora y su especificación de
    /// EEPROM.
    fn resolve_eeprom(
        &self,
        printer: &DetectedPrinter,
    ) -> Result<(UsbDevice, PrinterModel, EepromSpec)> {
        if printer.vendor_id != Some(EPSON_VENDOR_ID) {
            return Err(CoreError::Transport(
                "el dispositivo no es una impresora Epson (VID 04b8)".to_owned(),
            ));
        }

        let device = self.find_device(printer)?;
        let info = device.info();
        let database = ModelDatabase::builtin().map_err(|error| {
            CoreError::Model(format!("no se pudo cargar la base de modelos: {error}"))
        })?;
        let model = database
            .find_by_usb_id(info.vendor_id, info.product_id)
            .cloned()
            .ok_or_else(|| {
                CoreError::Model(format!(
                    "el dispositivo USB {:04x}:{:04x} del puerto {} no tiene datos verificados en la base de modelos",
                    info.vendor_id, info.product_id, printer.port
                ))
            })?;

        if let Some(reported) = printer
            .model
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            && !model_names_match(reported, &model.name)
        {
            return Err(CoreError::Model(format!(
                "la impresora del puerto {} se identifica como «{reported}», pero su ID USB {:04x}:{:04x} corresponde a «{}»",
                printer.port, info.vendor_id, info.product_id, model.name
            )));
        }

        let eeprom = model.eeprom.clone().ok_or_else(|| {
            CoreError::Model(format!(
                "el modelo {} no tiene una EEPROM verificada",
                model.name
            ))
        })?;
        Ok((device, model, eeprom))
    }

    /// Lee los bytes de las direcciones indicadas y comprueba que el número de
    /// valores recibidos coincide con el de direcciones pedidas.
    fn read_eeprom_values(
        &self,
        device: &UsbDevice,
        rkey: u16,
        addresses: &[u16],
    ) -> Result<Vec<u8>> {
        let values = self.transport.read_eeprom(device, rkey, addresses)?;
        if values.len() != addresses.len() {
            return Err(CoreError::InvalidData(format!(
                "la impresora devolvió {} bytes de EEPROM para {} direcciones solicitadas",
                values.len(),
                addresses.len()
            )));
        }
        Ok(values)
    }

    /// Comprueba la copia de seguridad, la EEPROM actual y prepara el plan de
    /// reseteo sin escribir.
    fn prepare_plan(
        &self,
        printer: &DetectedPrinter,
        backup: &EepromBackup,
    ) -> Result<WasteResetPlan> {
        let (device, model, eeprom) = self.resolve_eeprom(printer)?;
        let waste_reset = model.waste_reset.as_ref().ok_or_else(|| {
            CoreError::Model(format!(
                "el modelo {} no tiene una operación de reseteo de contadores verificada",
                model.name
            ))
        })?;

        validate_backup(backup, &model.name, &printer.port, &eeprom)?;

        let addresses = waste_reset.addresses.clone();
        let current = self.read_eeprom_values(&device, eeprom.rkey, &addresses)?;
        let start = usize::from(eeprom.mem_low);
        for (index, &address) in addresses.iter().enumerate() {
            let offset = usize::from(address).checked_sub(start).ok_or_else(|| {
                CoreError::Model(format!(
                    "la dirección {address:#06x} queda antes del inicio de la EEPROM"
                ))
            })?;
            let backed_up = backup.bytes.get(offset).copied().ok_or_else(|| {
                CoreError::InvalidData(format!(
                    "la copia de seguridad no contiene la dirección {address:#06x}"
                ))
            })?;
            let actual = current[index];
            if actual != backed_up {
                return Err(CoreError::InvalidData(format!(
                    "la EEPROM actual no coincide con la copia de seguridad en {address:#06x} (copia {backed_up:#04x}, actual {actual:#04x}); crea una copia de seguridad nueva antes de continuar"
                )));
            }
        }

        let entries = waste_reset
            .entries()
            .enumerate()
            .map(|(index, (address, target))| WasteResetEntry {
                address,
                current: current[index],
                target,
            })
            .collect();

        Ok(WasteResetPlan {
            model: model.name,
            port: printer.port.clone(),
            description: waste_reset.description.clone(),
            backup_path: backup.path.clone(),
            backup_checksum: backup.checksum,
            entries,
        })
    }

    /// Restaura los valores previos de las direcciones indicadas y verifica la
    /// restauración con una relectura.
    fn restore_previous_values(
        &self,
        device: &UsbDevice,
        eeprom: &EepromSpec,
        addresses: &[u16],
        previous: &[(u16, u8)],
    ) -> Result<()> {
        let to_restore: Vec<(u16, u8)> =
            match self.read_eeprom_values(device, eeprom.rkey, addresses) {
                Ok(current) => previous
                    .iter()
                    .zip(current)
                    .filter_map(|(&(address, previous_value), current_value)| {
                        (current_value != previous_value).then_some((address, previous_value))
                    })
                    .collect(),
                Err(_) => previous.to_vec(),
            };

        if to_restore.is_empty() {
            return Ok(());
        }

        self.transport
            .write_eeprom(device, eeprom.rkey, eeprom.write_key_bytes(), &to_restore)
            .map_err(|error| {
                CoreError::Transport(format!(
                    "fallo al restaurar los valores previos de la EEPROM: {error}"
                ))
            })?;

        let restored = self.read_eeprom_values(device, eeprom.rkey, addresses)?;
        for (index, &(address, previous_value)) in previous.iter().enumerate() {
            let actual = restored[index];
            if actual != previous_value {
                return Err(CoreError::InvalidData(format!(
                    "la restauración no se verificó en {address:#06x}: se esperaba {previous_value:#04x} y se leyó {actual:#04x}"
                )));
            }
        }
        Ok(())
    }

    /// Carpeta en la que se guardan las copias de seguridad.
    fn effective_backup_dir(&self) -> PathBuf {
        self.backup_dir.clone().unwrap_or_else(default_backup_dir)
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

    fn backup_eeprom(&self, printer: &DetectedPrinter) -> Result<EepromBackup> {
        let (device, model, eeprom) = self.resolve_eeprom(printer)?;
        let addresses: Vec<u16> = (eeprom.mem_low..=eeprom.mem_high).collect();

        let first = self.read_eeprom_values(&device, eeprom.rkey, &addresses)?;
        let second = self.read_eeprom_values(&device, eeprom.rkey, &addresses)?;
        if let Some(index) = first
            .iter()
            .zip(&second)
            .position(|(first_byte, second_byte)| first_byte != second_byte)
        {
            let address = addresses[index];
            return Err(CoreError::InvalidData(format!(
                "la segunda lectura de la EEPROM no coincide en {address:#06x} ({:#04x} frente a {:#04x}); no se guarda la copia de seguridad",
                first[index], second[index]
            )));
        }

        let checksum = crc32fast::hash(&first);
        let backup_dir = self.effective_backup_dir();
        let path = save_verified_backup(&backup_dir, &model.name, &printer.port, &first, checksum)?;

        Ok(EepromBackup {
            model: model.name,
            port: printer.port.clone(),
            start: eeprom.mem_low,
            end: eeprom.mem_high,
            bytes: first,
            checksum,
            path,
        })
    }

    fn prepare_waste_reset(
        &self,
        printer: &DetectedPrinter,
        backup: &EepromBackup,
    ) -> Result<WasteResetPlan> {
        self.prepare_plan(printer, backup)
    }

    fn reset_waste_counter(
        &self,
        printer: &DetectedPrinter,
        backup: &EepromBackup,
        plan: &WasteResetPlan,
        confirmation: &ExplicitConfirmation,
    ) -> Result<WasteResetOutcome> {
        if confirmation.phrase() != ExplicitConfirmation::PHRASE {
            return Err(CoreError::InvalidData(
                "la confirmación explícita del usuario no es válida".to_owned(),
            ));
        }

        // Revalidar el plan contra la copia, el archivo y la EEPROM actual
        // evita que se escriba con un plan obsoleto o manipulado.
        let fresh_plan = self.prepare_plan(printer, backup)?;
        if &fresh_plan != plan {
            return Err(CoreError::InvalidData(
                "el plan de reseteo no coincide con el estado actual de la impresora o con la copia de seguridad; vuelve a preparar el reseteo".to_owned(),
            ));
        }

        let (device, model, eeprom) = self.resolve_eeprom(printer)?;
        let waste_reset = model.waste_reset.as_ref().ok_or_else(|| {
            CoreError::Model(format!(
                "el modelo {} no tiene una operación de reseteo de contadores verificada",
                model.name
            ))
        })?;
        let addresses = waste_reset.addresses.clone();
        let previous: Vec<(u16, u8)> = fresh_plan
            .entries
            .iter()
            .map(|entry| (entry.address, entry.current))
            .collect();
        let pending: Vec<(u16, u8)> = fresh_plan
            .pending()
            .map(|entry| (entry.address, entry.target))
            .collect();

        let mut written = Vec::new();
        if !pending.is_empty() {
            if let Err(error) = self.transport.write_eeprom(
                &device,
                eeprom.rkey,
                eeprom.write_key_bytes(),
                &pending,
            ) {
                let rollback =
                    self.restore_previous_values(&device, &eeprom, &addresses, &previous);
                let primary = CoreError::Transport(format!(
                    "fallo al escribir los contadores en la EEPROM: {error}"
                ));
                return Err(combine_failure(primary, rollback, &backup.path));
            }
            written = pending;
        }

        let values = match self.read_eeprom_values(&device, eeprom.rkey, &addresses) {
            Ok(values) => values,
            Err(error) => {
                let rollback =
                    self.restore_previous_values(&device, &eeprom, &addresses, &previous);
                let primary = CoreError::Transport(format!(
                    "no se pudo releer la EEPROM para verificar el reseteo: {error}"
                ));
                return Err(combine_failure(primary, rollback, &backup.path));
            }
        };

        if let Some((index, entry)) = fresh_plan
            .entries
            .iter()
            .enumerate()
            .find(|(index, entry)| values[*index] != entry.target)
        {
            let actual = values[index];
            let rollback = self.restore_previous_values(&device, &eeprom, &addresses, &previous);
            let primary = CoreError::InvalidData(format!(
                "la verificación posterior del reseteo falló en {:#06x}: se esperaba {:#04x} y se leyó {actual:#04x}",
                entry.address, entry.target
            ));
            return Err(combine_failure(primary, rollback, &backup.path));
        }

        let final_values = fresh_plan
            .entries
            .iter()
            .zip(values)
            .map(|(entry, value)| (entry.address, value))
            .collect();

        Ok(WasteResetOutcome {
            model: model.name,
            port: printer.port.clone(),
            backup_path: backup.path.clone(),
            backup_checksum: backup.checksum,
            written,
            final_values,
        })
    }
}

/// Normaliza un nombre de modelo para compararlo: ignora el prefijo de marca
/// «EPSON», las mayúsculas y los espacios sobrantes.
fn normalize_model_name(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().unwrap_or_default();
    let rest: Vec<&str> = if first.eq_ignore_ascii_case("epson") {
        words.collect()
    } else {
        std::iter::once(first).chain(words).collect()
    };
    rest.join(" ").to_lowercase()
}

/// Compara el nombre declarado por la impresora con el de la base de modelos.
///
/// La L3210 real declara `MDL:L3210 Series`, mientras que la base de modelos usa
/// `EPSON L3210 Series`; ambos deben aceptarse. La comprobación por VID/PID ya
/// identifica el modelo, y este nombre solo actúa como salvaguarda adicional.
fn model_names_match(reported: &str, expected: &str) -> bool {
    let reported = normalize_model_name(reported);
    !reported.is_empty() && reported == normalize_model_name(expected)
}

/// Valida que la copia de seguridad corresponde al modelo y puerto indicados,
/// cubre la EEPROM completa, su CRC-32 es correcto y el archivo en disco sigue
/// siendo idéntico.
fn validate_backup(
    backup: &EepromBackup,
    model_name: &str,
    port: &str,
    eeprom: &EepromSpec,
) -> Result<()> {
    if backup.model != model_name {
        return Err(CoreError::InvalidData(format!(
            "la copia de seguridad pertenece al modelo «{}», no a «{model_name}»",
            backup.model
        )));
    }
    if backup.port != port {
        return Err(CoreError::InvalidData(format!(
            "la copia de seguridad pertenece al puerto «{}», no a «{port}»",
            backup.port
        )));
    }
    if backup.start != eeprom.mem_low || backup.end != eeprom.mem_high {
        return Err(CoreError::InvalidData(format!(
            "la copia de seguridad cubre {:#06x}..={:#06x}, pero la EEPROM del modelo va de {:#06x} a {:#06x}",
            backup.start, backup.end, eeprom.mem_low, eeprom.mem_high
        )));
    }
    let expected_len = usize::try_from(eeprom.memory_size()).map_err(|_| {
        CoreError::Model("el tamaño de la EEPROM del modelo no cabe en memoria".to_owned())
    })?;
    if backup.bytes.len() != expected_len {
        return Err(CoreError::InvalidData(format!(
            "la copia de seguridad mide {} bytes y la EEPROM del modelo mide {expected_len}",
            backup.bytes.len()
        )));
    }
    let checksum = crc32fast::hash(&backup.bytes);
    if backup.checksum != checksum {
        return Err(CoreError::InvalidData(format!(
            "el CRC-32 de la copia de seguridad es {:#010x}, pero sus bytes dan {checksum:#010x}",
            backup.checksum
        )));
    }

    let on_disk = fs::read(&backup.path).map_err(|error| {
        CoreError::Storage(format!(
            "no se pudo leer el archivo de la copia de seguridad {}: {error}",
            backup.path.display()
        ))
    })?;
    if on_disk != backup.bytes {
        return Err(CoreError::Storage(format!(
            "el archivo de la copia de seguridad {} ya no coincide con la EEPROM respaldada",
            backup.path.display()
        )));
    }
    let disk_checksum = crc32fast::hash(&on_disk);
    if disk_checksum != backup.checksum {
        return Err(CoreError::Storage(format!(
            "el CRC-32 del archivo de la copia de seguridad {} ({disk_checksum:#010x}) no coincide con el esperado ({:#010x})",
            backup.path.display(),
            backup.checksum
        )));
    }
    Ok(())
}

/// Guarda la copia de seguridad, la relee del disco y verifica bytes y CRC-32.
fn save_verified_backup(
    dir: &Path,
    model: &str,
    port: &str,
    bytes: &[u8],
    checksum: u32,
) -> Result<PathBuf> {
    fs::create_dir_all(dir).map_err(|error| {
        CoreError::Storage(format!(
            "no se pudo crear la carpeta de copias de seguridad {}: {error}",
            dir.display()
        ))
    })?;

    let model_slug = sanitize_slug(model, "modelo");
    let port_slug = sanitize_slug(port, "puerto");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    let stem = format!("oxidink-eeprom-{model_slug}-{port_slug}-{stamp}");

    for attempt in 0..MAX_BACKUP_NAME_ATTEMPTS {
        let filename = if attempt == 0 {
            format!("{stem}.bin")
        } else {
            format!("{stem}-{attempt}.bin")
        };
        let path = dir.join(filename);

        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
                drop(file);
                if let Err(error) = write_result {
                    let _ = fs::remove_file(&path);
                    return Err(CoreError::Storage(format!(
                        "no se pudo escribir la copia de seguridad {}: {error}",
                        path.display()
                    )));
                }

                let verify_result = verify_saved_backup(&path, bytes, checksum);
                if let Err(error) = verify_result {
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(CoreError::Storage(format!(
                    "no se pudo crear el archivo de copia de seguridad {}: {error}",
                    path.display()
                )));
            }
        }
    }

    Err(CoreError::Storage(format!(
        "no se encontró un nombre libre para la copia de seguridad en {}",
        dir.display()
    )))
}

/// Relee el archivo guardado y comprueba sus bytes y su CRC-32.
fn verify_saved_backup(path: &Path, bytes: &[u8], checksum: u32) -> Result<()> {
    let read_back = fs::read(path).map_err(|error| {
        CoreError::Storage(format!(
            "no se pudo releer la copia de seguridad {} para verificarla: {error}",
            path.display()
        ))
    })?;
    if read_back != bytes {
        return Err(CoreError::Storage(format!(
            "la copia de seguridad {} no coincide con la EEPROM leída al releerla del disco",
            path.display()
        )));
    }
    let read_checksum = crc32fast::hash(&read_back);
    if read_checksum != checksum {
        return Err(CoreError::Storage(format!(
            "el CRC-32 de la copia de seguridad {} ({read_checksum:#010x}) no coincide con el esperado ({checksum:#010x})",
            path.display()
        )));
    }
    Ok(())
}

/// Convierte un texto en un componente de nombre de archivo seguro.
fn sanitize_slug(input: &str, fallback: &str) -> String {
    let mut slug = String::new();
    for character in input.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        fallback.to_owned()
    } else {
        slug
    }
}

/// Carpeta predeterminada de copias de seguridad del usuario actual.
fn default_backup_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(base) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            return PathBuf::from(base).join("Oxidink").join("backups");
        }
        if let Some(base) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
            return PathBuf::from(base).join("Oxidink").join("backups");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(base) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
            return PathBuf::from(base).join("oxidink").join("backups");
        }
        if let Some(base) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            return PathBuf::from(base)
                .join(".local")
                .join("share")
                .join("oxidink")
                .join("backups");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("oxidink-backups")
}

/// Combina el error principal con el resultado de la restauración.
fn combine_failure(primary: CoreError, rollback: Result<()>, backup_path: &Path) -> CoreError {
    match rollback {
        Ok(()) => {
            let suffix =
                "se restauraron los valores previos de la EEPROM y se verificó la restauración";
            match primary {
                CoreError::Transport(message) => {
                    CoreError::Transport(format!("{message}; {suffix}"))
                }
                CoreError::InvalidData(message) => {
                    CoreError::InvalidData(format!("{message}; {suffix}"))
                }
                other => CoreError::Storage(format!("{other}; {suffix}")),
            }
        }
        Err(rollback_error) => CoreError::Storage(format!(
            "{primary}; además falló la restauración de los valores previos: {rollback_error}; conserva la copia de seguridad {} para restaurar la EEPROM",
            backup_path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use oxidink_transport::{MockTransport, UsbDeviceInfo};

    const L220_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;";
    const L3210_ID: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L3210 Series;CLS:PRINTER;DES:EPSON L3210 Series;";
    const L3210_ID_WITHOUT_BRAND: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:L3210 Series;CLS:PRINTER;DES:L3210 Series;";
    const L3210_ID_WRONG_MODEL: &str =
        "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L3250 Series;CLS:PRINTER;DES:EPSON L3250 Series;";
    const L3210_PORT: &str = "usb:001:004";
    const L3210_RKEY: u16 = 0x364a;
    const L3210_WKEY: &[u8] = b"Nbsjcbzb";
    const EEPROM_SIZE: usize = 0x800;

    fn epson_info(port: &str, product_id: u16) -> UsbDeviceInfo {
        let mut info = UsbDeviceInfo::new(port, EPSON_VENDOR_ID, product_id);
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
        memory[0x00fd] = 0x00;
        memory[0x00fe] = 0x00;
        memory[0x00ff] = 0x5e;
        memory[0x0100] = 0xa5;
        memory
    }

    fn l3210_transport(memory: Vec<u8>) -> MockTransport {
        MockTransport::new().with_eeprom(
            epson_info(L3210_PORT, 0x1188),
            L3210_ID,
            L3210_RKEY,
            L3210_WKEY,
            memory,
        )
    }

    fn l3210_backend(
        transport: MockTransport,
        dir: &tempfile::TempDir,
    ) -> EpsonBackend<MockTransport> {
        EpsonBackend::with_backup_dir(transport, dir.path())
    }

    fn confirmation() -> ExplicitConfirmation {
        ExplicitConfirmation::from_user_input("RESETEAR").expect("confirmación válida")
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
    fn model_names_ignore_brand_prefix_case_and_extra_spaces() {
        assert!(model_names_match("L3210 Series", "EPSON L3210 Series"));
        assert!(model_names_match("EPSON L3210 Series", "L3210 Series"));
        assert!(model_names_match(
            "  epson   l3210   series ",
            "EPSON L3210 Series"
        ));
        assert!(!model_names_match(
            "EPSON L3250 Series",
            "EPSON L3210 Series"
        ));
        assert!(!model_names_match("L3210", "EPSON L3210 Series"));
        assert!(!model_names_match("", "EPSON L3210 Series"));
    }

    #[test]
    fn backup_accepts_model_name_reported_without_epson_prefix() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = MockTransport::new().with_eeprom(
            epson_info(L3210_PORT, 0x1188),
            L3210_ID_WITHOUT_BRAND,
            L3210_RKEY,
            L3210_WKEY,
            l3210_memory(),
        );
        let backend = l3210_backend(transport, &dir);
        let printers = backend.detect().expect("detect debe funcionar");

        assert_eq!(printers[0].model.as_deref(), Some("L3210 Series"));
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("el nombre sin prefijo debe aceptarse");
        assert_eq!(backup.model, "EPSON L3210 Series");
    }

    #[test]
    fn backup_rejects_a_different_model_name_without_reading_eeprom() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = MockTransport::new().with_eeprom(
            epson_info(L3210_PORT, 0x1188),
            L3210_ID_WRONG_MODEL,
            L3210_RKEY,
            L3210_WKEY,
            l3210_memory(),
        );
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");

        let error = backend
            .backup_eeprom(&printers[0])
            .expect_err("un modelo distinto debe rechazarse");

        assert!(matches!(error, CoreError::Model(message) if message.contains("se identifica")));
        assert_eq!(transport.eeprom_read_count(L3210_PORT), 0);
        assert_eq!(fs::read_dir(dir.path()).expect("carpeta").count(), 0);
    }

    #[test]
    fn backup_eeprom_reads_twice_and_saves_a_verified_file() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let memory = l3210_memory();
        let transport = l3210_transport(memory.clone());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");

        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("el respaldo debe funcionar");

        assert_eq!(backup.model, "EPSON L3210 Series");
        assert_eq!(backup.port, L3210_PORT);
        assert_eq!(backup.start, 0x0000);
        assert_eq!(backup.end, 0x07ff);
        assert_eq!(backup.bytes, memory);
        assert_eq!(backup.checksum, crc32fast::hash(&memory));
        assert!(backup.path.starts_with(dir.path()));
        assert_eq!(
            fs::read(&backup.path).expect("la copia debe existir"),
            memory
        );
        assert_eq!(
            transport.eeprom_read_count(L3210_PORT),
            EEPROM_SIZE * 2,
            "debe hacer dos lecturas completas de verificación"
        );
        assert!(
            transport.eeprom_write_log(L3210_PORT).is_empty(),
            "el respaldo no debe escribir"
        );
    }

    #[test]
    fn backup_eeprom_aborts_if_the_two_reads_differ_without_leaving_a_file() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport =
            l3210_transport(l3210_memory()).flipping_eeprom_reads_from(L3210_PORT, EEPROM_SIZE);
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");

        let error = backend
            .backup_eeprom(&printers[0])
            .expect_err("lecturas distintas deben abortar el respaldo");

        assert!(
            matches!(error, CoreError::InvalidData(message) if message.contains("segunda lectura"))
        );
        assert_eq!(
            fs::read_dir(dir.path()).expect("la carpeta existe").count(),
            0,
            "no debe quedar ninguna copia parcial"
        );
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
    }

    #[test]
    fn backup_eeprom_reports_unverified_models_without_reading_eeprom() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport =
            MockTransport::new().with_ieee1284(epson_info("usb:001:004", 0x0001), L220_ID);
        let backend = l3210_backend(transport, &dir);
        let printers = backend.detect().expect("detect debe funcionar");

        let error = backend
            .backup_eeprom(&printers[0])
            .expect_err("la L220 no tiene EEPROM verificada");

        assert!(
            matches!(error, CoreError::Model(message) if message.contains("no tiene datos verificados"))
        );
        assert_eq!(fs::read_dir(dir.path()).expect("carpeta").count(), 0);
    }

    #[test]
    fn backup_eeprom_reports_storage_failure_when_directory_cannot_be_created() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let blocker = dir.path().join("no-es-carpeta");
        fs::write(&blocker, b"x").expect("archivo de bloqueo");
        let transport = l3210_transport(l3210_memory());
        let backend = EpsonBackend::with_backup_dir(transport, &blocker);
        let printers = backend.detect().expect("detect debe funcionar");

        let error = backend
            .backup_eeprom(&printers[0])
            .expect_err("debe fallar al crear la carpeta");

        assert!(
            matches!(error, CoreError::Storage(message) if message.contains("no se pudo crear la carpeta"))
        );
    }

    #[test]
    fn prepare_waste_reset_builds_a_plan_without_writing() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");

        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("el plan debe prepararse");

        assert_eq!(plan.model, "EPSON L3210 Series");
        assert_eq!(plan.port, L3210_PORT);
        assert_eq!(
            plan.description,
            "Todos los contadores de tinta residual conocidos (reinkpy-fix)"
        );
        assert_eq!(plan.backup_path, backup.path);
        assert_eq!(plan.backup_checksum, backup.checksum);
        assert_eq!(plan.entries.len(), 14);

        let pending: Vec<(u16, u8)> = plan
            .pending()
            .map(|entry| (entry.address, entry.target))
            .collect();
        assert_eq!(pending, pending_l3210_changes());

        let entry = plan
            .entries
            .iter()
            .find(|entry| entry.address == 0x0030)
            .expect("debe incluir 0x0030");
        assert_eq!(entry.current, 0x8d);
        assert_eq!(entry.target, 0x00);
        assert!(entry.needs_write());

        let already_zero = plan
            .entries
            .iter()
            .find(|entry| entry.address == 0x0036)
            .expect("debe incluir 0x0036");
        assert_eq!(already_zero.current, 0x5e);
        assert_eq!(already_zero.target, 0x5e);
        assert!(!already_zero.needs_write());

        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
    }

    #[test]
    fn prepare_waste_reset_rejects_models_without_verified_eeprom() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport =
            MockTransport::new().with_ieee1284(epson_info("usb:001:004", 0x0001), L220_ID);
        let backend = l3210_backend(transport, &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = EepromBackup {
            model: "EPSON L220 Series".to_owned(),
            port: "usb:001:004".to_owned(),
            start: 0,
            end: 0,
            bytes: vec![0],
            checksum: crc32fast::hash(&[0]),
            path: dir.path().join("falsa.bin"),
        };

        let error = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect_err("la L220 no tiene datos verificados");

        assert!(matches!(error, CoreError::Model(_)));
    }

    #[test]
    fn prepare_waste_reset_rejects_invalid_or_modified_backups() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");

        let mut wrong_model = backup.clone();
        wrong_model.model = "EPSON L5590 Series".to_owned();
        let error = backend
            .prepare_waste_reset(&printers[0], &wrong_model)
            .expect_err("modelo ajeno");
        assert!(matches!(error, CoreError::InvalidData(message) if message.contains("modelo")));

        let mut wrong_port = backup.clone();
        wrong_port.port = "usb:001:099".to_owned();
        let error = backend
            .prepare_waste_reset(&printers[0], &wrong_port)
            .expect_err("puerto ajeno");
        assert!(matches!(error, CoreError::InvalidData(message) if message.contains("puerto")));

        let mut wrong_checksum = backup.clone();
        wrong_checksum.checksum ^= 0xffff_ffff;
        let error = backend
            .prepare_waste_reset(&printers[0], &wrong_checksum)
            .expect_err("CRC incorrecto");
        assert!(matches!(error, CoreError::InvalidData(message) if message.contains("CRC-32")));

        let mut incomplete = backup.clone();
        incomplete.start = 0x0001;
        let error = backend
            .prepare_waste_reset(&printers[0], &incomplete)
            .expect_err("copia incompleta");
        assert!(matches!(error, CoreError::InvalidData(message) if message.contains("cubre")));

        let mut tampered_bytes = backup.clone();
        tampered_bytes.bytes[0] ^= 0xff;
        tampered_bytes.checksum = crc32fast::hash(&tampered_bytes.bytes);
        let error = backend
            .prepare_waste_reset(&printers[0], &tampered_bytes)
            .expect_err("el archivo en disco no coincide");
        assert!(matches!(error, CoreError::Storage(message) if message.contains("ya no coincide")));

        let missing = EepromBackup {
            path: dir.path().join("no-existe.bin"),
            ..backup.clone()
        };
        let error = backend
            .prepare_waste_reset(&printers[0], &missing)
            .expect_err("falta el archivo");
        assert!(
            matches!(error, CoreError::Storage(message) if message.contains("no se pudo leer"))
        );

        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
    }

    #[test]
    fn prepare_waste_reset_rejects_eeprom_changed_since_backup() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let backup_transport = l3210_transport(l3210_memory());
        let backup_backend = l3210_backend(backup_transport, &dir);
        let printers = backup_backend.detect().expect("detect debe funcionar");
        let backup = backup_backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");

        let mut changed = l3210_memory();
        changed[0x0030] = 0x00;
        let changed_transport = l3210_transport(changed);
        let changed_backend = l3210_backend(changed_transport.clone(), &dir);
        let printers = changed_backend.detect().expect("detect debe funcionar");

        let error = changed_backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect_err("la EEPROM cambió");

        assert!(
            matches!(error, CoreError::InvalidData(message) if message.contains("no coincide con la copia"))
        );
        assert!(changed_transport.eeprom_write_log(L3210_PORT).is_empty());
    }

    #[test]
    fn reset_waste_counter_writes_only_pending_bytes_and_verifies() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan válido");

        let outcome = backend
            .reset_waste_counter(&printers[0], &backup, &plan, &confirmation())
            .expect("el reseteo debe funcionar");

        let expected_pending = pending_l3210_changes();
        assert_eq!(outcome.model, "EPSON L3210 Series");
        assert_eq!(outcome.port, L3210_PORT);
        assert_eq!(outcome.backup_path, backup.path);
        assert_eq!(outcome.backup_checksum, backup.checksum);
        assert_eq!(outcome.written, expected_pending);
        assert_eq!(outcome.final_values.len(), 14);
        for entry in &plan.entries {
            let final_value = outcome
                .final_values
                .iter()
                .find(|(address, _)| *address == entry.address)
                .map(|(_, value)| *value)
                .expect("debe verificar todas las direcciones");
            assert_eq!(final_value, entry.target);
        }
        assert_eq!(
            transport.eeprom_write_log(L3210_PORT),
            expected_pending,
            "solo deben escribirse los bytes que difieren del objetivo"
        );

        let memory = transport
            .eeprom_bytes(L3210_PORT)
            .expect("memoria simulada");
        for entry in &plan.entries {
            assert_eq!(memory[usize::from(entry.address)], entry.target);
        }
        assert_eq!(memory[0x0100], 0xa5, "no debe tocar otras direcciones");
    }

    #[test]
    fn reset_waste_counter_with_nothing_pending_does_not_write() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let mut memory = vec![0u8; EEPROM_SIZE];
        memory[0x001c] = 0x00;
        memory[0x0034] = 0x00;
        memory[0x0035] = 0x00;
        memory[0x0036] = 0x5e;
        memory[0x0037] = 0x5e;
        memory[0x00ff] = 0x5e;
        memory[0x0100] = 0xa5;
        let transport = l3210_transport(memory.clone());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan válido");
        assert_eq!(plan.pending().count(), 0);

        let outcome = backend
            .reset_waste_counter(&printers[0], &backup, &plan, &confirmation())
            .expect("sin cambios pendientes debe completar");

        assert!(outcome.written.is_empty());
        assert_eq!(outcome.final_values.len(), 14);
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());
        assert_eq!(transport.eeprom_bytes(L3210_PORT), Some(memory));
    }

    #[test]
    fn reset_waste_counter_rejects_a_tampered_or_stale_plan() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let transport = l3210_transport(l3210_memory());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan válido");

        let mut tampered = plan.clone();
        tampered.entries[0].target = 0xff;
        let error = backend
            .reset_waste_counter(&printers[0], &backup, &tampered, &confirmation())
            .expect_err("un plan manipulado debe rechazarse");
        assert!(
            matches!(error, CoreError::InvalidData(message) if message.contains("no coincide con el estado actual"))
        );
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());

        let mut wrong_port = plan.clone();
        wrong_port.port = "usb:001:099".to_owned();
        let error = backend
            .reset_waste_counter(&printers[0], &backup, &wrong_port, &confirmation())
            .expect_err("un plan de otro puerto debe rechazarse");
        assert!(matches!(error, CoreError::InvalidData(_)));
        assert!(transport.eeprom_write_log(L3210_PORT).is_empty());

        // Cambiar la EEPROM tras preparar el plan deja el plan obsoleto.
        let devices = transport.discover().expect("discover");
        transport
            .write_eeprom(&devices[0], L3210_RKEY, L3210_WKEY, &[(0x001c, 0x33)])
            .expect("cambio directo en el mock");
        let error = backend
            .reset_waste_counter(&printers[0], &backup, &plan, &confirmation())
            .expect_err("el plan obsoleto debe rechazarse");
        assert!(
            matches!(error, CoreError::InvalidData(message) if message.contains("no coincide con la copia"))
        );
        assert_eq!(
            transport.eeprom_write_log(L3210_PORT),
            vec![(0x001c, 0x33)],
            "no debe escribir nada más"
        );
    }

    #[test]
    fn reset_waste_counter_rolls_back_when_a_write_fails() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let original = l3210_memory();
        let transport = l3210_transport(original.clone());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan válido");

        // Falla la escritura de 0x0030 una sola vez: ya se han escrito
        // 0x001C, 0x0034 y 0x0035, que deben restaurarse.
        let _ = transport
            .clone()
            .failing_next_eeprom_write_at(L3210_PORT, 0x0030);

        let error = backend
            .reset_waste_counter(&printers[0], &backup, &plan, &confirmation())
            .expect_err("la escritura debe fallar");

        assert!(
            matches!(error, CoreError::Transport(message) if message.contains("se restauraron los valores previos"))
        );
        assert_eq!(
            transport.eeprom_bytes(L3210_PORT),
            Some(original),
            "la restauración debe dejar la EEPROM como al principio"
        );
    }

    #[test]
    fn reset_waste_counter_rolls_back_when_post_write_verification_fails() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let original = l3210_memory();
        let transport = l3210_transport(original.clone());
        let backend = l3210_backend(transport.clone(), &dir);
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan válido");

        // La escritura de 0x00FC responde éxito pero no se aplica: la
        // verificación posterior debe detectarlo y restaurar el resto.
        let _ = transport
            .clone()
            .corrupting_next_eeprom_write_at(L3210_PORT, 0x00fc);

        let error = backend
            .reset_waste_counter(&printers[0], &backup, &plan, &confirmation())
            .expect_err("la verificación debe fallar");

        assert!(
            matches!(error, CoreError::InvalidData(message) if message.contains("verificación posterior") && message.contains("se restauraron los valores previos"))
        );
        assert_eq!(
            transport.eeprom_bytes(L3210_PORT),
            Some(original),
            "la restauración debe revertir los bytes ya escritos"
        );
    }

    /// Envuelve un [`MockTransport`] para inyectar un fallo en una llamada de
    /// escritura concreta.
    struct FailingWriteTransport {
        inner: MockTransport,
        write_calls: Arc<AtomicUsize>,
        fail_on_call: usize,
    }

    impl Transport for FailingWriteTransport {
        fn discover(&self) -> Result<Vec<UsbDevice>> {
            self.inner.discover()
        }

        fn read_ieee1284_id(&self, device: &UsbDevice) -> Result<String> {
            self.inner.read_ieee1284_id(device)
        }

        fn read_port_status(&self, device: &UsbDevice) -> Result<u8> {
            self.inner.read_port_status(device)
        }

        fn read_eeprom(&self, device: &UsbDevice, rkey: u16, addresses: &[u16]) -> Result<Vec<u8>> {
            self.inner.read_eeprom(device, rkey, addresses)
        }

        fn write_eeprom(
            &self,
            device: &UsbDevice,
            rkey: u16,
            wkey: &[u8],
            writes: &[(u16, u8)],
        ) -> Result<()> {
            let call = self.write_calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == self.fail_on_call {
                return Err(CoreError::Transport(
                    "fallo inyectado al restaurar la EEPROM".to_owned(),
                ));
            }
            self.inner.write_eeprom(device, rkey, wkey, writes)
        }
    }

    #[test]
    fn reset_waste_counter_reports_rollback_failure_with_backup_path() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let inner =
            l3210_transport(l3210_memory()).corrupting_next_eeprom_write_at(L3210_PORT, 0x00fc);
        let transport = FailingWriteTransport {
            inner,
            write_calls: Arc::new(AtomicUsize::new(0)),
            // La primera llamada es el reseteo; la segunda, la restauración.
            fail_on_call: 2,
        };
        let backend = EpsonBackend::with_backup_dir(transport, dir.path());
        let printers = backend.detect().expect("detect debe funcionar");
        let backup = backend
            .backup_eeprom(&printers[0])
            .expect("respaldo válido");
        let plan = backend
            .prepare_waste_reset(&printers[0], &backup)
            .expect("plan válido");

        let error = backend
            .reset_waste_counter(&printers[0], &backup, &plan, &confirmation())
            .expect_err("el reseteo y la restauración deben fallar");

        match error {
            CoreError::Storage(message) => {
                assert!(message.contains("verificación posterior"));
                assert!(message.contains("falló la restauración"));
                assert!(message.contains(&backup.path.display().to_string()));
            }
            other => panic!("se esperaba CoreError::Storage, se obtuvo {other:?}"),
        }
    }
}
