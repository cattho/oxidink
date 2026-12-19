# Seguridad de Oxidink

Este documento describe las reglas de seguridad que Oxidink aplica en la Fase 2
(respaldo y reseteo) y las que deberá cumplir cualquier operación futura de
escritura.

## Fase 1: solo lectura

Los comandos `oxidink detect [--json]` y `oxidink status [--json]`, y la
detección y lectura de estado de `oxidink-gui`, no modifican la impresora:

- Enumeran dispositivos USB y leen la identificación IEEE 1284: en Windows,
  preferentemente mediante el IOCTL de solo lectura
  `IOCTL_USBPRINT_GET_1284_ID` del driver `usbprint` instalado (no reclama la
  interfaz ni sustituye el driver de impresión); como respaldo, y en Linux y
  macOS, mediante la petición estándar USB Printer Class `GET_DEVICE_ID`
  (transferencia de control IN, `bRequest = 0x00`).
- Leen el estado básico del puerto: en Windows, preferentemente mediante el
  IOCTL de solo lectura `IOCTL_USBPRINT_GET_LPT_STATUS` de `usbprint`; como
  respaldo, y en Linux y macOS, mediante la petición estándar USB Printer Class
  `GET_PORT_STATUS` (transferencia de control IN, `bRequest = 0x01`). Solo
  interpretan el byte estándar del puerto: sin error, seleccionada/en línea y
  sin papel. No obtienen niveles de tinta, el contador de tinta residual ni
  errores detallados de mantenimiento de Epson.
- En Linux, `nusb` puede desenlazar temporalmente el driver `usblp` para
  reclamar la interfaz y lo vuelve a enlazar al soltarla. Es un cambio temporal
  del lado del anfitrión, no una escritura en la impresora.

## Fase 2: respaldo y reseteo

La Fase 2 añade dos operaciones en la CLI (`oxidink backup` y `oxidink reset`) y
en la aplicación gráfica (`oxidink-gui`). Ninguna de las dos se autoconfirma.

### Copia de seguridad de la EEPROM (`backup_eeprom`)

- Solo se admite un modelo con datos verificados en `crates/models`. Para la
  EPSON L3210 Series (`04b8:1188`) se lee la EEPROM completa (`0x0000..=0x07FF`,
  2048 bytes); los modelos sin EEPROM verificada (L220 y L5590) se rechazan sin
  leer ni escribir la EEPROM.
- Se lee la EEPROM completa dos veces y se comparan ambas lecturas byte a byte.
  Si difieren en cualquier dirección se aborta y no se guarda ningún archivo.
- Se calcula el CRC-32 de los bytes leídos y se crea un archivo **nuevo** (nunca
  se sobrescribe una copia existente) en la carpeta de copias elegida. En
  Windows, por defecto `%LOCALAPPDATA%\Oxidink\backups`; en otros sistemas,
  `$XDG_DATA_HOME/oxidink/backups` o `~/.local/share/oxidink/backups`.
- El archivo se relee del disco y se comparan los bytes y el CRC-32 con lo
  leído de la impresora. Si la escritura o la relectura fallan, se elimina el
  archivo y se devuelve el error.
- La salida muestra modelo, puerto, rango, tamaño, CRC-32 y ruta del archivo.
  La copia no escribe nada en la impresora.

### Confirmación explícita del reseteo (`prepare_waste_reset` y `reset_waste_counter`)

Antes de escribir, `reset` siempre realiza este flujo, en este orden:

1. **Copia de seguridad previa verificada.** Crea una copia nueva con el
   procedimiento anterior. Si el respaldo falla o no se puede verificar, no se
   continúa.
2. **Preparación del plan sin escribir.** Vuelve a validar la copia: modelo,
   puerto, rango completo, longitud, CRC-32 y que el archivo en disco sigue
   siendo idéntico. Comprueba que los valores actuales de las direcciones de
   contadores coinciden con la copia de seguridad; si la EEPROM cambió desde el
   respaldo, se aborta. Después lee las direcciones de contadores y calcula el
   plan (valor actual y valor objetivo de cada una). Todo esto es solo lectura.
3. **Presentación y confirmación explícita.** Se muestra el modelo, el puerto,
   la operación concreta, la ruta y el CRC-32 de la copia previa, los cambios
   pendientes y los riesgos. A continuación se pide al usuario una confirmación
   afirmativa explícita:
   - En la CLI: escribir exactamente `RESETEAR` y pulsar Intro. Cualquier otra
     respuesta, el fin de entrada o una entrada vacía cancelan sin escribir. No
     existe ninguna opción (`--yes`, `--force`, etc.) para omitir o automatizar
     la confirmación.
   - En la GUI: escribir exactamente `RESETEAR` en un campo que empieza vacío y
     pulsar el botón de confirmar. Ningún valor se rellena por defecto y la
     ventana no se confirma sola.

### Escritura limitada, verificación y reversión

- Solo se escriben las direcciones cuyo valor actual difiere del objetivo. Si
  todas coinciden, no se envía ninguna escritura a la EEPROM.
- Antes de escribir se revalidan la confirmación, el plan, la copia de
  seguridad, el archivo en disco y que la EEPROM actual sigue coincidiendo con
  la copia. Un plan manipulado u obsoleto se rechaza.
- Después de escribir se releen todas las direcciones del plan y se comprueba
  que cada valor es el esperado. Si la escritura o la verificación fallan,
  Oxidink restaura los valores previos de todas las direcciones afectadas y
  verifica la restauración con una nueva lectura. El error distingue si la
  restauración se completó y verificó o si también falló; en este último caso
  indica la ruta de la copia de seguridad para restaurar la EEPROM.
- El resultado final muestra modelo, puerto, ruta y CRC-32 de la copia, los
  bytes escritos y la verificación de todas las direcciones.

### Datos de la EPSON L3210 Series

Las direcciones de contadores, los valores objetivo y la clave ASCII de
escritura de la EPSON L3210 Series se tomaron de **reinkpy-fix**
(`https://github.com/LeFZdev/reinkpy-fix`, AGPL-3.0-or-later, LeFZdev y
colaboradores), con permiso explícito del proyecto y manteniendo su licencia y
atribución. Están documentados con su fuente en `crates/models/data/models.toml`
y en `NOTICE`. El protocolo D4/EJL y el acceso a la EEPROM se reimplementaron en
Rust a partir de las referencias citadas en `NOTICE`.

La lectura D4 de la EEPROM está validada con una L3210 real. La escritura de
reseteo está cubierta con pruebas simuladas (incluidos fallos y reversión) y se
verifica con hardware identificado antes de considerarla validada.

## Advertencia sobre el reseteo de contadores

Resetear el contador de tinta residual **solo pone el contador a cero**. No
vacía ni sustituye las almohadillas de tinta residual ni el depósito de tinta
residual. Si las almohadillas están saturadas, seguir imprimiendo puede provocar
derrames de tinta, manchas, fallos eléctricos y daños a la impresora o al
entorno. El mantenimiento físico de las almohadillas debe realizarlo personal
cualificado.

Oxidink se ofrece **bajo tu propio riesgo** y sin garantía. El usuario es
responsable de los daños que pueda causar, incluida la pérdida de garantía del
fabricante. Oxidink no está afiliado ni respaldado por Seiko Epson Corporation.

## Reglas obligatorias para operaciones futuras de escritura

Cualquier operación nueva de escritura (otras zonas de la EEPROM, ajustes
persistentes, firmware, etc.) deberá cumplir, en este orden:

1. **Copia de seguridad previa de la EEPROM** íntegra y verificada en disco,
   mostrando ruta y resumen, y abortando si falla.
2. **Confirmación explícita del usuario** tras mostrar modelo, puerto, operación
   y riesgos, sin valores por defecto que confirmen, sin auto-confirmación y sin
   opciones que la omitan.
3. **Verificación posterior** de lo escrito, notificando el fallo y facilitando
   o aplicando la restauración desde la copia previa.

Además, toda operación futura deberá:

- Estar justificada y documentada (qué se escribe, dónde y por qué), indicando
  la fuente de cada dirección o valor y sin reutilizar datos de terceros sin
  permiso o licencia compatible.
- Probarse primero con `MockTransport` y después con hardware identificado.
- Ser lo más limitada y reversible posible, y registrar en la salida qué
  operación se realizó.
- Respetar la licencia AGPL-3.0-or-later y los créditos de `NOTICE`.

## Recomendaciones para el usuario

- No interrumpas la alimentación ni desconectes el cable durante una operación
  de escritura.
- Conserva siempre tus copias de seguridad de la EEPROM.
- Si el contador de tinta residual está agotado, acude a un servicio técnico
  para vaciar o sustituir las almohadillas antes de seguir imprimiendo.
- Si detectas un problema de seguridad, no publiques datos sensibles de tu
  impresora (volcados completos de EEPROM, números de serie) en un issue
  público.
