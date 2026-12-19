# Seguridad de Oxidink

Este documento describe las reglas de seguridad que Oxidink aplica ahora y las
que deberá cumplir cualquier fase futura que escriba en una impresora.

## Fase 1: solo lectura

La Fase 1 (la aplicación gráfica `oxidink-gui` y los comandos
`oxidink detect [--json]` y `oxidink status [--json]`) no modifica la impresora:

- Enumera dispositivos USB y lee la identificación IEEE 1284: en Windows,
  preferentemente mediante el IOCTL de solo lectura
  `IOCTL_USBPRINT_GET_1284_ID` del driver `usbprint` instalado (no reclama la
  interfaz ni sustituye el driver de impresión); como respaldo, y en Linux y
  macOS, mediante la petición estándar USB Printer Class `GET_DEVICE_ID`
  (transferencia de control IN, `bRequest = 0x00`).
- Lee el estado básico del puerto: en Windows, preferentemente mediante el
  IOCTL de solo lectura `IOCTL_USBPRINT_GET_LPT_STATUS` de `usbprint`; como
  respaldo, y en Linux y macOS, mediante la petición estándar USB Printer Class
  `GET_PORT_STATUS` (transferencia de control IN, `bRequest = 0x01`). Solo
  interpreta el byte estándar del puerto: sin error, seleccionada/en línea y sin
  papel. No obtiene niveles de tinta, el contador de tinta residual ni errores
  detallados de mantenimiento de Epson.
- No envía comandos D4/EJL, no imprime, no escribe en la EEPROM y no resetea
  contadores.
- `PrinterBackend::backup_eeprom` y `reset_waste_counter` tienen
  implementaciones por defecto que devuelven `CoreError::Unsupported`; el
  backend de Epson no las sobrescribe.
- En Linux, `nusb` puede desenlazar temporalmente el driver `usblp` para
  reclamar la interfaz y lo vuelve a enlazar al soltarla. Es un cambio temporal
  del lado del anfitrión, no una escritura en la impresora.

## Advertencia sobre el reseteo de contadores

En una fase futura, resetear el contador de tinta residual **solo pone el
contador a cero**. No vacía ni sustituye las almohadillas de tinta residual ni
el depósito de tinta residual. Si las almohadillas están saturadas, seguir
imprimiendo puede provocar derrames de tinta, manchas, fallos eléctricos y
daños a la impresora o al entorno. El mantenimiento físico de las almohadillas
debe realizarlo personal cualificado.

Oxidink se ofrece **bajo tu propio riesgo** y sin garantía. El usuario es
responsable de los daños que pueda causar, incluida la pérdida de garantía del
fabricante. Oxidink no está afiliado ni respaldado por Seiko Epson Corporation.

## Reglas obligatorias para cualquier escritura futura

Ninguna operación de escritura (EEPROM, contadores, ajustes persistentes,
firmware, etc.) podrá implementarse ni exponerse en la CLI sin cumplir las tres
condiciones siguientes **en este orden**:

1. **Copia de seguridad previa de la EEPROM.** Antes de escribir, Oxidink leerá
   la EEPROM y guardará una copia íntegra en disco. La copia deberá verificarse
   (por ejemplo, con una segunda lectura coincidente o una comprobación de
   integridad), mostrarse al usuario la ruta y el resumen, y conservarse para
   poder restaurarla. Si la copia de seguridad falla o no se puede verificar,
   la escritura se aborta.
2. **Confirmación explícita del usuario.** Antes de enviar la escritura, Oxidink
   mostrará el modelo, el puerto, la operación concreta y los riesgos, y pedirá
   una confirmación afirmativa explícita. No se permitirán valores por defecto
   que confirmen, ni modos no interactivos que se autoconfirmen, ni opciones
   que omitan la confirmación.
3. **Verificación posterior.** Después de escribir, Oxidink releerá la zona o
   el estado afectado y comprobará que el resultado es el esperado. Si la
   verificación falla, lo notificará claramente y facilitará la restauración
   desde la copia de seguridad previa.

Además, toda escritura futura deberá:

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
