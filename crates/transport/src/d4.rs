// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Oxidink: obra basada en reinkpy (https://codeberg.org/atufi/reinkpy)
// de Daniel Gerber y colaboradores, y modificada para Oxidink.
// Véase LICENSE y NOTICE.

//! Protocolo IEEE 1284.4 (D4) y acceso a la EEPROM de impresoras Epson.
//!
//! El flujo implementado aquí (entrar en D4, `Init`, `GetSocketID`,
//! `OpenChannel`, `CreditRequest`, lectura/escritura de EEPROM, `CloseChannel`
//! y `Exit`) se validó con una Epson L3210 real y sigue el formato de los
//! comandos de fábrica usado por reinkpy/reinkpy-fix (AGPL-3.0-or-later,
//! Daniel Gerber y colaboradores; LeFZdev y colaboradores). Los detalles de
//! cada comando están documentados junto a su codificación.
//!
//! La lectura usa la orden de fábrica `('|','A')` con `rkey` y la escritura
//! `('|','B')` con `rkey`, `wkey` y verificación `:OK;` del dispositivo.
//! Oxidink no llama a la escritura salvo tras una copia de seguridad verificada
//! y una confirmación explícita del usuario (véase `docs/SAFETY.md`).

use std::time::{Duration, Instant};

use oxidink_core::{CoreError, Result};

/// Orden de entrada al modo D4 (EJL + IEEE 1284.4).
const ENTER_D4: &[u8] = b"\x00\x00\x00\x1b\x01@EJL 1284.4\n@EJL\n@EJL\n";

/// Respuesta esperada del dispositivo al entrar en modo D4.
const ENTER_D4_REPLY: &[u8] = &[0x00, 0x00, 0x00, 0x08, 0x01, 0x00, 0xc5, 0x00];

/// Longitud de la cabecera D4: `>BBHBB` (psid, ssid, length, credit, control).
const HEADER_LEN: usize = 6;

/// Canal de transacción D4.
const TXN_CHANNEL: (u8, u8) = (0x00, 0x00);

/// Servicio del canal de control de Epson.
const CTRL_SERVICE: &str = "EPSON-CTRL";

/// Código de la orden de lectura de EEPROM: `('|','A')`.
const EEPROM_READ_CMD: u8 = b'A';
/// Código de la orden de escritura de EEPROM: `('|','B')`.
const EEPROM_WRITE_CMD: u8 = b'B';

/// Tiempo máximo de espera de un intercambio D4.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// Tiempo máximo de espera de la respuesta de entrada a D4.
const ENTER_TIMEOUT: Duration = Duration::from_secs(3);

/// Longitud máxima del búfer de recepción antes de considerar la respuesta
/// corrupta.
const MAX_RX_BUFFER: usize = 65_536;

/// Enlace de bytes subyacente (el puerto `usbprint` en Windows).
pub(crate) trait ByteLink {
    /// Escribe todos los bytes antes de que venza `timeout`.
    fn write_all(&mut self, data: &[u8], timeout: Duration) -> Result<()>;

    /// Lee al menos un byte antes de que venza `timeout`.
    ///
    /// Un vencimiento del plazo o una desconexión deben devolver error; no se
    /// admite devolver un vector vacío.
    fn read_chunk(&mut self, timeout: Duration) -> Result<Vec<u8>>;
}

/// Cabecera de un paquete D4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PacketHeader {
    psid: u8,
    ssid: u8,
    length: u16,
    credit: u8,
    control: u8,
}

impl PacketHeader {
    /// Longitud de la carga útil declarada por la cabecera.
    fn payload_len(self) -> Result<usize> {
        let length = usize::from(self.length);
        if length < HEADER_LEN {
            return Err(invalid(format!(
                "paquete D4 con longitud {length} menor que la cabecera ({HEADER_LEN})"
            )));
        }
        Ok(length - HEADER_LEN)
    }
}

/// Codifica un paquete D4 completo.
fn encode_packet(psid: u8, ssid: u8, credit: u8, control: u8, payload: &[u8]) -> Result<Vec<u8>> {
    let length = HEADER_LEN
        .checked_add(payload.len())
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| {
            invalid(format!(
                "carga útil D4 demasiado grande: {} bytes",
                payload.len()
            ))
        })?;
    let mut packet = Vec::with_capacity(usize::from(length));
    packet.push(psid);
    packet.push(ssid);
    packet.extend_from_slice(&length.to_be_bytes());
    packet.push(credit);
    packet.push(control);
    packet.extend_from_slice(payload);
    Ok(packet)
}

/// Codifica un comando del canal de transacción y espera su respuesta.
struct D4Session<L: ByteLink> {
    link: L,
    rx: Vec<u8>,
    txn_credit: i32,
    ctrl: Option<CtrlChannel>,
}

#[derive(Debug, Clone, Copy)]
struct CtrlChannel {
    sid: u8,
    credit: i32,
}

impl<L: ByteLink> D4Session<L> {
    /// Entra en modo D4 y deja el enlace listo para paquetes D4.
    fn enter(mut link: L) -> Result<Self> {
        link.write_all(ENTER_D4, IO_TIMEOUT)?;

        let deadline = Instant::now() + ENTER_TIMEOUT;
        let mut scan = Vec::new();
        let leftover = loop {
            if let Some(position) = find_subslice(&scan, ENTER_D4_REPLY) {
                let after = position + ENTER_D4_REPLY.len();
                break scan[after..].to_vec();
            }

            // Conservar solo lo necesario por si la respuesta llega troceada.
            if scan.len() >= ENTER_D4_REPLY.len() {
                let keep_from = scan.len() - (ENTER_D4_REPLY.len() - 1);
                scan.drain(..keep_from);
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(transport(
                    "tiempo de espera agotado esperando la respuesta de entrada a D4",
                ));
            }
            let chunk = link.read_chunk(remaining)?;
            if chunk.is_empty() {
                continue;
            }
            scan.extend_from_slice(&chunk);
            if scan.len() > MAX_RX_BUFFER {
                return Err(invalid(
                    "la respuesta de entrada a D4 supera el tamaño máximo",
                ));
            }
        };

        Ok(Self {
            link,
            rx: leftover,
            txn_credit: 0,
            ctrl: None,
        })
    }

    /// Lee bytes del enlace hasta completar un paquete D4.
    fn read_packet(&mut self, deadline: Instant) -> Result<(PacketHeader, Vec<u8>)> {
        loop {
            if self.rx.len() >= HEADER_LEN {
                let header = PacketHeader {
                    psid: self.rx[0],
                    ssid: self.rx[1],
                    length: u16::from_be_bytes([self.rx[2], self.rx[3]]),
                    credit: self.rx[4],
                    control: self.rx[5],
                };
                header.payload_len()?;
                let total = usize::from(header.length);
                if self.rx.len() >= total {
                    let payload = self.rx[HEADER_LEN..total].to_vec();
                    self.rx.drain(..total);
                    return Ok((header, payload));
                }
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(transport(
                    "tiempo de espera agotado esperando un paquete D4",
                ));
            }
            let chunk = self.link.read_chunk(remaining)?;
            if chunk.is_empty() {
                continue;
            }
            self.rx.extend_from_slice(&chunk);
            if self.rx.len() > MAX_RX_BUFFER {
                return Err(invalid("la trama D4 recibida supera el tamaño máximo"));
            }
        }
    }

    /// Envía un paquete D4 por el enlace.
    fn write_packet(
        &mut self,
        psid: u8,
        ssid: u8,
        credit: u8,
        control: u8,
        payload: &[u8],
    ) -> Result<()> {
        let packet = encode_packet(psid, ssid, credit, control, payload)?;
        self.link.write_all(&packet, IO_TIMEOUT)
    }

    /// Envía un comando por el canal de transacción y devuelve su respuesta.
    ///
    /// Los comandos normales consumen un crédito del canal de transacción; los
    /// créditos recibidos en la cabecera de cada respuesta se acumulan en
    /// `txn_credit`. `Init` no consume crédito.
    fn txn_command(&mut self, payload: &[u8], cost: i32, require_credit: bool) -> Result<Vec<u8>> {
        if require_credit && self.txn_credit < cost {
            return Err(transport(
                "sin crédito suficiente en el canal de transacción D4",
            ));
        }
        self.txn_credit -= cost;

        self.write_packet(TXN_CHANNEL.0, TXN_CHANNEL.1, 1, 0, payload)?;

        let deadline = Instant::now() + IO_TIMEOUT;
        loop {
            let (header, reply) = self.read_packet(deadline)?;
            if (header.psid, header.ssid) != TXN_CHANNEL {
                continue;
            }
            self.txn_credit += i32::from(header.credit);
            if reply.is_empty() {
                continue;
            }
            if reply[0] == 0x84 {
                self.apply_credit_reply(&reply)?;
            }
            return Ok(reply);
        }
    }

    /// Aplica una respuesta `CreditRequestReply` al canal de control.
    fn apply_credit_reply(&mut self, reply: &[u8]) -> Result<()> {
        if reply.len() < 6 {
            return Err(invalid(format!(
                "respuesta CreditRequestReply demasiado corta ({} bytes)",
                reply.len()
            )));
        }
        let result = reply[1];
        if result != 0 {
            return Err(transport(format!(
                "la impresora rechazó CreditRequest (resultado 0x{result:02x})"
            )));
        }
        let sid_p = reply[2];
        let sid_s = reply[3];
        let add_credit = u16::from_be_bytes([reply[4], reply[5]]);
        if let Some(channel) = &mut self.ctrl
            && channel.sid == sid_p
            && channel.sid == sid_s
        {
            channel.credit += i32::from(add_credit);
        }
        Ok(())
    }

    /// Negocia la revisión D4 y entra en el protocolo 0x10.
    ///
    /// Se solicita primero la revisión 0x20 (la L3210 responde `result=2` con
    /// revisión 0x10); entonces se envía `Init 0x10`, que devuelve `result=0`.
    fn init(&mut self) -> Result<()> {
        let reply = self.txn_command(&[0x00, 0x20], 0, false)?;
        let (result, revision) = parse_init_reply(&reply)?;
        match (result, revision) {
            (0, 0x10) => return Ok(()),
            (0, 0x20) => {
                return Err(transport(
                    "la impresora eligió la revisión D4 0x20, no soportada por Oxidink",
                ));
            }
            (0x01 | 0x0b, _) => {
                return Err(transport(
                    "la impresora pidió reintentar más tarde la entrada en D4",
                ));
            }
            (0x02, 0x10) => {}
            (other, revision) => {
                return Err(transport(format!(
                    "respuesta Init D4 inesperada: resultado 0x{other:02x}, revisión 0x{revision:02x}"
                )));
            }
        }

        let reply = self.txn_command(&[0x00, 0x10], 0, false)?;
        let (result, revision) = parse_init_reply(&reply)?;
        if result != 0 || revision != 0x10 {
            return Err(transport(format!(
                "la impresora rechazó Init 0x10: resultado 0x{result:02x}, revisión 0x{revision:02x}"
            )));
        }
        Ok(())
    }

    /// Obtiene el socket del servicio indicado con `GetSocketID`.
    fn get_socket_id(&mut self, service: &str) -> Result<u8> {
        let mut payload = Vec::with_capacity(1 + service.len());
        payload.push(0x09);
        payload.extend_from_slice(service.as_bytes());

        let reply = self.txn_command(&payload, 1, true)?;
        if reply.len() < 3 || reply[0] != 0x89 {
            return Err(invalid(format!(
                "respuesta GetSocketID D4 inesperada: {}",
                hex_preview(&reply)
            )));
        }
        if reply[1] != 0 {
            return Err(transport(format!(
                "la impresora no conoce el servicio D4 {service} (resultado 0x{:02x})",
                reply[1]
            )));
        }
        Ok(reply[2])
    }

    /// Abre el canal de control `EPSON-CTRL` (revisión D4 0x10).
    ///
    /// `OpenChannel` lleva `sidP`, `sidS`, `maxPTS=0x0100`, `maxSTP=0x0100`,
    /// `maxCredit=0` e `initCredit=0`, todos big-endian.
    fn open_ctrl_channel(&mut self, sid: u8) -> Result<()> {
        let mut payload = Vec::with_capacity(11);
        payload.push(0x01);
        payload.push(sid);
        payload.push(sid);
        for value in [0x0100u16, 0x0100, 0x0000, 0x0000] {
            payload.extend_from_slice(&value.to_be_bytes());
        }

        let reply = self.txn_command(&payload, 1, true)?;
        if reply.len() < 2 || reply[0] != 0x81 {
            return Err(invalid(format!(
                "respuesta OpenChannel D4 inesperada: {}",
                hex_preview(&reply)
            )));
        }
        if reply[1] != 0 {
            return Err(transport(format!(
                "la impresora rechazó OpenChannel (resultado 0x{:02x})",
                reply[1]
            )));
        }
        self.ctrl = Some(CtrlChannel { sid, credit: 0 });
        Ok(())
    }

    /// Solicita un crédito para el canal de control si no hay ninguno.
    fn ensure_ctrl_credit(&mut self) -> Result<()> {
        let Some(channel) = self.ctrl else {
            return Err(transport("el canal de control D4 no está abierto"));
        };
        if channel.credit >= 1 {
            return Ok(());
        }

        // La impresora concede como máximo un crédito por solicitud y no los
        // acumula si no se consumen, así que se pide solo cuando faltan.
        for _ in 0..3 {
            let sid = channel.sid;
            let request = [0x04, sid, sid, 0x00, 0x80, 0xff, 0xff];
            let reply = self.txn_command(&request, 1, false)?;
            if reply.first() != Some(&0x84) {
                return Err(invalid(format!(
                    "respuesta CreditRequestReply inesperada: {}",
                    hex_preview(&reply)
                )));
            }
            if self.ctrl.is_some_and(|ctrl| ctrl.credit >= 1) {
                return Ok(());
            }
        }

        Err(transport(
            "la impresora no concedió crédito para el canal de control D4",
        ))
    }

    /// Envía una carga útil por el canal de control y devuelve la respuesta.
    ///
    /// Cada envío consume un crédito; la cabecera de la respuesta puede
    /// devolver crédito adicional (en la L3210 devuelve 0).
    fn ctrl_exchange(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        self.ensure_ctrl_credit()?;
        let sid = self
            .ctrl
            .ok_or_else(|| transport("el canal de control D4 no está abierto"))?
            .sid;

        if let Some(channel) = &mut self.ctrl {
            channel.credit -= 1;
        }
        self.write_packet(sid, sid, 1, 0, payload)?;

        let deadline = Instant::now() + IO_TIMEOUT;
        loop {
            let (header, reply) = self.read_packet(deadline)?;
            if (header.psid, header.ssid) != (sid, sid) {
                continue;
            }
            if let Some(channel) = &mut self.ctrl {
                channel.credit += i32::from(header.credit);
            }
            if reply.is_empty() {
                continue;
            }
            return Ok(reply);
        }
    }

    /// Cierra el canal de control y sale del modo D4.
    ///
    /// Intenta ambas operaciones aunque falle la primera y devuelve el primer
    /// error encontrado.
    fn close(&mut self) -> Result<()> {
        let mut first_error = None;

        if let Some(channel) = self.ctrl.take() {
            let payload = [0x02, channel.sid, channel.sid, 0x00];
            let outcome = self
                .txn_command(&payload, 1, true)
                .and_then(|reply| expect_result(&reply, 0x82, "CloseChannel"));
            if let Err(error) = outcome {
                first_error = Some(error);
            }
        }

        let outcome = self
            .txn_command(&[0x08], 1, true)
            .and_then(|reply| expect_result(&reply, 0x88, "Exit"));
        if let Err(error) = outcome
            && first_error.is_none()
        {
            first_error = Some(error);
        }

        first_error.map_or(Ok(()), Err)
    }
}

/// Sesión de acceso a la EEPROM sobre un canal D4 abierto.
struct EepromSession<L: ByteLink> {
    session: D4Session<L>,
    rkey: u16,
}

impl<L: ByteLink> EepromSession<L> {
    /// Entra en D4, negocia la revisión y abre el canal de control.
    fn open(link: L, rkey: u16) -> Result<Self> {
        let mut session = D4Session::enter(link)?;
        let setup = (|| {
            session.init()?;
            let sid = session.get_socket_id(CTRL_SERVICE)?;
            session.open_ctrl_channel(sid)
        })();
        if let Err(error) = setup {
            let _ = session.close();
            return Err(error);
        }
        Ok(Self { session, rkey })
    }

    /// Lee un byte de la dirección indicada.
    fn read_byte(&mut self, address: u16) -> Result<u8> {
        let mut body = Vec::with_capacity(2);
        body.extend_from_slice(&address.to_le_bytes());
        let payload = encode_eeprom_request(self.rkey, EEPROM_READ_CMD, &body)?;

        let reply = self.session.ctrl_exchange(&payload).map_err(|error| {
            transport(format!(
                "fallo al leer la EEPROM en 0x{address:04x}: {error}"
            ))
        })?;
        parse_eeprom_read_reply(&reply, address)
    }

    /// Escribe un byte y exige la confirmación `:OK;` de la impresora.
    fn write_byte(&mut self, address: u16, value: u8, wkey: &[u8]) -> Result<()> {
        if wkey.len() != 8 {
            return Err(invalid(format!(
                "la clave de escritura debe medir 8 bytes (mide {})",
                wkey.len()
            )));
        }
        let mut body = Vec::with_capacity(11);
        body.extend_from_slice(&address.to_le_bytes());
        body.push(value);
        body.extend_from_slice(wkey);
        let payload = encode_eeprom_request(self.rkey, EEPROM_WRITE_CMD, &body)?;

        let reply = self.session.ctrl_exchange(&payload).map_err(|error| {
            transport(format!(
                "fallo al escribir la EEPROM en 0x{address:04x}: {error}"
            ))
        })?;
        if !contains_subslice(&reply, b":OK;") {
            return Err(invalid(format!(
                "la impresora no confirmó la escritura en 0x{address:04x}: {}",
                String::from_utf8_lossy(&reply)
            )));
        }
        Ok(())
    }

    /// Cierra ordenadamente el canal y la sesión D4.
    fn close(mut self) -> Result<()> {
        self.session.close()
    }
}

/// Lee los bytes de las direcciones indicadas en una única sesión D4.
///
/// El resultado tiene un byte por cada dirección, en el mismo orden.
///
/// # Errors
///
/// Devuelve [`CoreError::Transport`] si falla la comunicación D4 o la impresora
/// rechaza un comando, y [`CoreError::InvalidData`] si una respuesta tiene un
/// formato inesperado o no coincide con la dirección pedida.
pub(crate) fn read_eeprom<L: ByteLink>(link: L, rkey: u16, addresses: &[u16]) -> Result<Vec<u8>> {
    let mut session = EepromSession::open(link, rkey)?;
    let mut values = Vec::with_capacity(addresses.len());
    for &address in addresses {
        match session.read_byte(address) {
            Ok(value) => values.push(value),
            Err(error) => {
                let _ = session.close();
                return Err(error);
            }
        }
    }
    session.close()?;
    Ok(values)
}

/// Escribe pares `(dirección, valor)` en una única sesión D4.
///
/// La escritura se envía en el orden indicado y cada byte debe recibir `:OK;`.
/// Esta función no lee de vuelta ni restaura valores previos: el backend es
/// quien verifica y revierte (véase `docs/SAFETY.md`).
///
/// # Errors
///
/// Devuelve [`CoreError::InvalidData`] si la clave no mide 8 bytes o una
/// respuesta no tiene el formato esperado, y [`CoreError::Transport`] si falla
/// la comunicación o la impresora no confirma la escritura.
pub(crate) fn write_eeprom<L: ByteLink>(
    link: L,
    rkey: u16,
    wkey: &[u8],
    writes: &[(u16, u8)],
) -> Result<()> {
    if wkey.len() != 8 {
        return Err(invalid(format!(
            "la clave de escritura debe medir 8 bytes (mide {})",
            wkey.len()
        )));
    }
    if writes.is_empty() {
        return Ok(());
    }

    let mut session = EepromSession::open(link, rkey)?;
    for &(address, value) in writes {
        if let Err(error) = session.write_byte(address, value, wkey) {
            let _ = session.close();
            return Err(error);
        }
    }
    session.close()
}

/// Codifica una petición de EEPROM: `||`, longitud, `rkey`, comando de fábrica
/// y cuerpo.
///
/// Formato observado en la L3210:
/// - Lectura: `7c 7c 07 00 rkey(LE) 41 be a0 dirección(LE)`.
/// - Escritura: `7c 7c 10 00 rkey(LE) 42 bd 21 dirección(LE) valor wkey(8)`.
///
/// Los tres bytes del comando de fábrica derivan de la letra (`c`):
/// `c`, `~c & 0xff` y `((c >> 1) & 0x7f) | ((c << 7) & 0x80)`.
fn encode_eeprom_request(rkey: u16, command: u8, body: &[u8]) -> Result<Vec<u8>> {
    let transformed_1 = !command;
    let transformed_2 = ((command >> 1) & 0x7f) | ((command << 7) & 0x80);

    let inner_len = 2 + 3 + body.len();
    let inner_len_u16 = u16::try_from(inner_len).map_err(|_| {
        invalid(format!(
            "petición EEPROM demasiado grande: {inner_len} bytes"
        ))
    })?;

    let mut payload = Vec::with_capacity(4 + inner_len);
    payload.extend_from_slice(b"||");
    payload.extend_from_slice(&inner_len_u16.to_le_bytes());
    payload.extend_from_slice(&rkey.to_le_bytes());
    payload.push(command);
    payload.push(transformed_1);
    payload.push(transformed_2);
    payload.extend_from_slice(body);
    Ok(payload)
}

/// Campos de la respuesta `InitReply`: `(resultado, revisión)`.
fn parse_init_reply(reply: &[u8]) -> Result<(u8, u8)> {
    if reply.len() < 3 || reply[0] != 0x80 {
        return Err(invalid(format!(
            "respuesta InitReply D4 inesperada: {}",
            hex_preview(reply)
        )));
    }
    Ok((reply[1], reply[2]))
}

/// Comprueba una respuesta con código `code` y primer byte de resultado.
fn expect_result(reply: &[u8], code: u8, command: &str) -> Result<()> {
    if reply.len() < 2 || reply[0] != code {
        return Err(invalid(format!(
            "respuesta {command}Reply D4 inesperada: {}",
            hex_preview(reply)
        )));
    }
    if reply[1] != 0 {
        return Err(transport(format!(
            "la impresora rechazó {command} (resultado 0x{:02x})",
            reply[1]
        )));
    }
    Ok(())
}

/// Extrae y valida la dirección y el valor de una respuesta de lectura.
///
/// La L3210 responde algo como `@BDC PS\r\nEE:001800;`: tras `EE:` hay seis
/// dígitos hexadecimales que codifican la dirección (16 bits big-endian) y el
/// valor leído (8 bits).
fn parse_eeprom_read_reply(reply: &[u8], expected_address: u16) -> Result<u8> {
    let mut index = 0;
    while index + 9 <= reply.len() {
        if &reply[index..index + 3] == b"EE:" && reply[index + 9] == b';' {
            let digits = &reply[index + 3..index + 9];
            if let Some(decoded) = parse_address_value(digits) {
                let (address, value) = decoded;
                if address != expected_address {
                    return Err(invalid(format!(
                        "respuesta EEPROM para 0x{address:04x} cuando se pidió 0x{expected_address:04x}"
                    )));
                }
                return Ok(value);
            }
        }
        index += 1;
    }

    Err(invalid(format!(
        "respuesta de lectura EEPROM sin 'EE:xxxxxx;' válido: {}",
        String::from_utf8_lossy(reply)
    )))
}

/// Decodifica los seis dígitos hexadecimales `AAAABB` de una respuesta EEPROM.
fn parse_address_value(digits: &[u8]) -> Option<(u16, u8)> {
    if digits.len() != 6 {
        return None;
    }
    let mut bytes = [0u8; 3];
    for (slot, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        *slot = (high << 4) | low;
    }
    let address = u16::from_be_bytes([bytes[0], bytes[1]]);
    let value = bytes[2];
    Some((address, value))
}

/// Convierte un dígito hexadecimal ASCII en su valor.
fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Busca una subsecuencia de bytes.
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Indica si una secuencia contiene a otra.
fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    find_subslice(haystack, needle).is_some()
}

/// Representación hexadecimal corta de una respuesta para los errores.
fn hex_preview(bytes: &[u8]) -> String {
    let mut text = String::new();
    for (index, byte) in bytes.iter().take(32).enumerate() {
        if index > 0 {
            text.push(' ');
        }
        text.push_str(&format!("{byte:02x}"));
    }
    if bytes.len() > 32 {
        text.push_str(" ...");
    }
    if text.is_empty() {
        text.push_str("(vacía)");
    }
    text
}

fn transport(message: impl Into<String>) -> CoreError {
    CoreError::Transport(message.into())
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidData(message.into())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::*;

    const RKEY: u16 = 0x364a;
    const WKEY: &[u8; 8] = b"Nbsjcbzb";

    #[derive(Debug)]
    struct SimState {
        eeprom: Vec<u8>,
        base: u16,
        rkey: u16,
        wkey: Vec<u8>,
        entered: bool,
        exited: bool,
        ctrl_open: bool,
        host_credit: i32,
        credit_requests: usize,
        inbuf: Vec<u8>,
        outbuf: VecDeque<u8>,
        max_chunk: Option<usize>,
        fail_read_at: Option<u16>,
        fail_write_at: Option<u16>,
        corrupt_next_write: Option<u16>,
        write_log: Vec<(u16, u8)>,
        protocol_violations: usize,
    }

    impl SimState {
        fn new(eeprom: Vec<u8>) -> Self {
            Self {
                eeprom,
                base: 0,
                rkey: RKEY,
                wkey: WKEY.to_vec(),
                entered: false,
                exited: false,
                ctrl_open: false,
                host_credit: 0,
                credit_requests: 0,
                inbuf: Vec::new(),
                outbuf: VecDeque::new(),
                max_chunk: None,
                fail_read_at: None,
                fail_write_at: None,
                corrupt_next_write: None,
                write_log: Vec::new(),
                protocol_violations: 0,
            }
        }

        fn push_packet(&mut self, psid: u8, ssid: u8, credit: u8, control: u8, payload: &[u8]) {
            let packet = encode_packet(psid, ssid, credit, control, payload).expect("encode");
            self.outbuf.extend(packet);
        }

        fn push_txn_reply(&mut self, payload: &[u8]) {
            self.push_packet(0, 0, 1, 0, payload);
        }

        fn push_ctrl_reply(&mut self, payload: &[u8]) {
            self.push_packet(2, 2, 0, 1, payload);
        }

        fn ingest(&mut self, bytes: &[u8]) {
            self.inbuf.extend_from_slice(bytes);
            self.process();
        }

        fn process(&mut self) {
            loop {
                if !self.entered {
                    if self.inbuf.starts_with(ENTER_D4) {
                        self.inbuf.drain(..ENTER_D4.len());
                        self.entered = true;
                        self.outbuf.extend(ENTER_D4_REPLY);
                        continue;
                    }
                    if ENTER_D4.starts_with(&self.inbuf) {
                        return;
                    }
                    self.inbuf.clear();
                    return;
                }

                if self.inbuf.len() < HEADER_LEN {
                    return;
                }
                let length = usize::from(u16::from_be_bytes([self.inbuf[2], self.inbuf[3]]));
                if length < HEADER_LEN {
                    self.inbuf.clear();
                    return;
                }
                if self.inbuf.len() < length {
                    return;
                }
                let packet: Vec<u8> = self.inbuf.drain(..length).collect();
                let psid = packet[0];
                let ssid = packet[1];
                let payload = &packet[HEADER_LEN..];
                self.handle_packet(psid, ssid, payload);
            }
        }

        fn handle_packet(&mut self, psid: u8, ssid: u8, payload: &[u8]) {
            if (psid, ssid) == TXN_CHANNEL {
                self.handle_txn(payload);
            } else if (psid, ssid) == (2, 2) {
                self.handle_ctrl(payload);
            }
        }

        fn handle_txn(&mut self, payload: &[u8]) {
            let Some(&code) = payload.first() else {
                return;
            };
            match code {
                0x00 => {
                    let revision = payload.get(1).copied().unwrap_or(0);
                    if revision == 0x20 {
                        self.push_txn_reply(&[0x80, 0x02, 0x10]);
                    } else if revision == 0x10 {
                        self.push_txn_reply(&[0x80, 0x00, 0x10]);
                    } else {
                        self.push_txn_reply(&[0x80, 0x05, 0x10]);
                    }
                }
                0x09 => {
                    let name = &payload[1..];
                    if name == CTRL_SERVICE.as_bytes() {
                        let mut reply = vec![0x89, 0x00, 0x02];
                        reply.extend_from_slice(name);
                        self.push_txn_reply(&reply);
                    } else {
                        self.push_txn_reply(&[0x89, 0x01, 0x00]);
                    }
                }
                0x01 => {
                    if payload.len() >= 11 && payload[1] == 2 && payload[2] == 2 {
                        self.ctrl_open = true;
                        self.push_txn_reply(&[
                            0x81, 0x00, 0x02, 0x02, 0x00, 0x40, 0x01, 0x00, 0x00, 0x00,
                        ]);
                    } else {
                        self.push_txn_reply(&[0x81, 0x01, 0x00, 0x00]);
                    }
                }
                0x04 => {
                    self.credit_requests += 1;
                    if payload.len() >= 7
                        && self.ctrl_open
                        && payload[1] == 2
                        && payload[2] == 2
                        && self.host_credit == 0
                    {
                        self.host_credit = 1;
                        self.push_txn_reply(&[0x84, 0x00, 0x02, 0x02, 0x00, 0x01]);
                    } else {
                        self.push_txn_reply(&[0x84, 0x00, 0x02, 0x02, 0x00, 0x00]);
                    }
                }
                0x02 => {
                    self.ctrl_open = false;
                    self.push_txn_reply(&[0x82, 0x00, 0x02, 0x02]);
                }
                0x08 => {
                    self.exited = true;
                    self.push_txn_reply(&[0x88, 0x00]);
                }
                _ => {
                    self.protocol_violations += 1;
                    self.push_txn_reply(&[0x7f, 0x00, 0x00, 0x00]);
                }
            }
        }

        fn handle_ctrl(&mut self, payload: &[u8]) {
            if self.host_credit < 1 {
                self.protocol_violations += 1;
                self.push_ctrl_reply(b"@BDC PS\r\nNO CREDIT;");
                return;
            }
            self.host_credit -= 1;

            if payload.len() < 4 || &payload[..2] != b"||" {
                self.push_ctrl_reply(b"@BDC PS\r\nBAD;");
                return;
            }
            let inner_len = usize::from(u16::from_le_bytes([payload[2], payload[3]]));
            if payload.len() < 4 + inner_len || inner_len < 7 {
                self.push_ctrl_reply(b"@BDC PS\r\nBAD;");
                return;
            }
            let inner = &payload[4..4 + inner_len];
            let rkey = u16::from_le_bytes([inner[0], inner[1]]);
            if rkey != self.rkey
                || inner[2..5] != [0x41, 0xbe, 0xa0] && inner[2..5] != [0x42, 0xbd, 0x21]
            {
                self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                return;
            }

            let address = u16::from_le_bytes([inner[5], inner[6]]);
            if inner[2..5] == [0x41, 0xbe, 0xa0] {
                if inner_len != 7 || self.fail_read_at == Some(address) {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                }
                let Some(offset) = address.checked_sub(self.base).map(usize::from) else {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                };
                let Some(&value) = self.eeprom.get(offset) else {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                };
                let reply = format!("@BDC PS\r\nEE:{address:04X}{value:02X};");
                self.push_ctrl_reply(reply.as_bytes());
            } else {
                if inner_len != 16 || inner.len() < 16 {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                }
                let value = inner[7];
                let wkey = &inner[8..16];
                if wkey != self.wkey.as_slice() || self.fail_write_at == Some(address) {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                }
                let Some(offset) = address.checked_sub(self.base).map(usize::from) else {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                };
                if offset >= self.eeprom.len() {
                    self.push_ctrl_reply(b"@BDC PS\r\nNG;");
                    return;
                }
                self.write_log.push((address, value));
                if self.corrupt_next_write == Some(address) {
                    self.corrupt_next_write = None;
                } else {
                    self.eeprom[offset] = value;
                }
                self.push_ctrl_reply(b"@BDC PS\r\n:OK;");
            }
        }
    }

    struct SimLink {
        state: Rc<RefCell<SimState>>,
    }

    impl SimLink {
        fn new(state: Rc<RefCell<SimState>>) -> Self {
            Self { state }
        }
    }

    impl ByteLink for SimLink {
        fn write_all(&mut self, data: &[u8], _timeout: Duration) -> Result<()> {
            self.state.borrow_mut().ingest(data);
            Ok(())
        }

        fn read_chunk(&mut self, _timeout: Duration) -> Result<Vec<u8>> {
            let mut state = self.state.borrow_mut();
            if state.outbuf.is_empty() {
                return Err(transport("sin datos simulados"));
            }
            let available = state.outbuf.len();
            let take = state.max_chunk.map_or(available, |max| max.min(available));
            Ok(state.outbuf.drain(..take).collect())
        }
    }

    fn sample_memory() -> Vec<u8> {
        let mut memory = vec![0u8; 0x800];
        for (index, byte) in memory.iter_mut().enumerate() {
            *byte = u8::try_from(index % 251).expect("cabe en u8");
        }
        memory[0x0018] = 0x00;
        memory[0x0030] = 0x8d;
        memory[0x0031] = 0x05;
        memory[0x034a] = 0xa5;
        memory
    }

    #[test]
    fn encodes_eeprom_read_request_like_the_printer() {
        let request = encode_eeprom_request(RKEY, EEPROM_READ_CMD, &[0x00, 0x00]).expect("encode");
        assert_eq!(
            request,
            [
                0x7c, 0x7c, 0x07, 0x00, 0x4a, 0x36, 0x41, 0xbe, 0xa0, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn encodes_eeprom_write_request_like_the_printer() {
        let mut body = Vec::new();
        body.extend_from_slice(&0x001cu16.to_le_bytes());
        body.push(0x00);
        body.extend_from_slice(WKEY);
        let request = encode_eeprom_request(RKEY, EEPROM_WRITE_CMD, &body).expect("encode");
        assert_eq!(
            request,
            [
                0x7c, 0x7c, 0x10, 0x00, 0x4a, 0x36, 0x42, 0xbd, 0x21, 0x1c, 0x00, 0x00, b'N', b'b',
                b's', b'j', b'c', b'b', b'z', b'b'
            ]
        );
    }

    #[test]
    fn parses_eeprom_read_reply_and_rejects_wrong_address() {
        assert_eq!(
            parse_eeprom_read_reply(b"@BDC PS\r\nEE:001800;", 0x0018).expect("parsea"),
            0x00
        );
        assert_eq!(
            parse_eeprom_read_reply(b"EE:07FF5E;", 0x07ff).expect("parsea"),
            0x5e
        );
        assert!(matches!(
            parse_eeprom_read_reply(b"@BDC PS\r\nEE:001900;", 0x0018),
            Err(CoreError::InvalidData(_))
        ));
        assert!(matches!(
            parse_eeprom_read_reply(b"@BDC PS\r\nEE:0018;", 0x0018),
            Err(CoreError::InvalidData(_))
        ));
    }

    #[test]
    fn reads_arbitrary_eeprom_addresses_through_d4() {
        let state = Rc::new(RefCell::new(SimState::new(sample_memory())));
        let addresses = [0x0000u16, 0x0018, 0x0030, 0x0031, 0x034a, 0x07ff];

        let values = read_eeprom(SimLink::new(Rc::clone(&state)), RKEY, &addresses).expect("lee");

        let expected: Vec<u8> = addresses
            .iter()
            .map(|&address| state.borrow().eeprom[usize::from(address)])
            .collect();
        assert_eq!(values, expected);

        let state = state.borrow();
        assert!(state.entered);
        assert!(state.exited);
        assert!(!state.ctrl_open);
        assert_eq!(state.protocol_violations, 0);
        // Un crédito por lectura: nunca se piden créditos de más ni se envía
        // sin crédito.
        assert_eq!(state.credit_requests, addresses.len());
    }

    #[test]
    fn reads_correctly_with_fragmented_transport_chunks() {
        let state = Rc::new(RefCell::new(SimState::new(sample_memory())));
        state.borrow_mut().max_chunk = Some(3);

        let values = read_eeprom(
            SimLink::new(Rc::clone(&state)),
            RKEY,
            &[0x0000, 0x034a, 0x07ff],
        )
        .expect("lee");

        assert_eq!(values, vec![0x00, 0xa5, 0x27]);
        assert_eq!(state.borrow().protocol_violations, 0);
    }

    #[test]
    fn rejects_wrong_read_key() {
        let state = Rc::new(RefCell::new(SimState::new(sample_memory())));

        let error = read_eeprom(SimLink::new(Rc::clone(&state)), 0x1234, &[0x0000])
            .expect_err("debe fallar");

        assert!(matches!(error, CoreError::InvalidData(_)));
        let state = state.borrow();
        assert!(state.exited);
        assert_eq!(state.protocol_violations, 0);
    }

    #[test]
    fn writes_bytes_with_the_correct_key() {
        let state = Rc::new(RefCell::new(SimState::new(sample_memory())));
        let writes = [(0x001cu16, 0x00u8), (0x0030, 0x00), (0x0031, 0x00)];

        write_eeprom(SimLink::new(Rc::clone(&state)), RKEY, WKEY, &writes).expect("escribe");

        let state = state.borrow();
        assert_eq!(state.eeprom[0x001c], 0x00);
        assert_eq!(state.eeprom[0x0030], 0x00);
        assert_eq!(state.eeprom[0x0031], 0x00);
        assert_eq!(state.write_log, writes);
        assert!(state.exited);
        assert_eq!(state.credit_requests, writes.len());
        assert_eq!(state.protocol_violations, 0);
    }

    #[test]
    fn rejects_wrong_write_key_without_changing_memory() {
        let state = Rc::new(RefCell::new(SimState::new(sample_memory())));
        let before = state.borrow().eeprom.clone();

        let error = write_eeprom(
            SimLink::new(Rc::clone(&state)),
            RKEY,
            b"WrongKey",
            &[(0x001c, 0x00)],
        )
        .expect_err("debe fallar");

        assert!(matches!(error, CoreError::InvalidData(_)));
        let state = state.borrow();
        assert_eq!(state.eeprom, before);
        assert!(state.write_log.is_empty());
        assert!(state.exited);
    }

    #[test]
    fn rejects_invalid_write_key_length_before_opening_the_link() {
        struct PanicLink;
        impl ByteLink for PanicLink {
            fn write_all(&mut self, _data: &[u8], _timeout: Duration) -> Result<()> {
                panic!("no debe abrirse el enlace");
            }
            fn read_chunk(&mut self, _timeout: Duration) -> Result<Vec<u8>> {
                panic!("no debe abrirse el enlace");
            }
        }

        let error =
            write_eeprom(PanicLink, RKEY, b"short", &[(0x001c, 0x00)]).expect_err("debe fallar");
        assert!(matches!(error, CoreError::InvalidData(_)));
        write_eeprom(PanicLink, RKEY, WKEY, &[]).expect("sin escrituras no abre el enlace");
    }

    #[test]
    fn stops_at_first_failed_read_and_closes_session() {
        let mut sim = SimState::new(sample_memory());
        sim.fail_read_at = Some(0x0031);
        let state = Rc::new(RefCell::new(sim));

        let error = read_eeprom(
            SimLink::new(Rc::clone(&state)),
            RKEY,
            &[0x0030, 0x0031, 0x0032],
        )
        .expect_err("debe fallar");

        assert!(matches!(error, CoreError::InvalidData(_)));
        let state = state.borrow();
        assert!(state.exited);
        assert_eq!(state.credit_requests, 2);
    }

    #[test]
    fn write_protocol_does_not_verify_by_itself() {
        // Si la impresora confirma :OK pero no aplica el cambio, write_eeprom
        // no lo detecta: la verificación posterior corresponde al backend.
        let mut sim = SimState::new(sample_memory());
        sim.corrupt_next_write = Some(0x001c);
        let before = sim.eeprom[0x001c];
        let state = Rc::new(RefCell::new(sim));

        write_eeprom(
            SimLink::new(Rc::clone(&state)),
            RKEY,
            WKEY,
            &[(0x001c, before ^ 0xff)],
        )
        .expect("la impresora confirmó la escritura");

        assert_eq!(state.borrow().eeprom[0x001c], before);
    }
}
