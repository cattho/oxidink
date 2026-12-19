Español | [English](README.en.md)

# Oxidink

Oxidink es una alternativa libre a Epson Adjustment Program escrita en Rust, con
una arquitectura pensada para soportar varios fabricantes (de momento solo
Epson). Su objetivo es ofrecer utilidades transparentes y auditables para el
mantenimiento de impresoras, empezando por la detección. La aplicación de
escritorio está pensada principalmente para Windows; Linux y macOS también son
compatibles gracias a que el transporte USB es multiplataforma.

> **Estado: Fase 2 (respaldo y reseteo).** Hay una aplicación gráfica
> (`oxidink-gui`) para usar con doble clic, sin comandos, y comandos de consola
> equivalentes:
>
> - `oxidink detect [--json]` y `oxidink status [--json]`: detección, estado
>   básico e identificación IEEE 1284 (solo lectura).
> - `oxidink backup [--port PUERTO] [--dir CARPETA] [--json]`: copia de
>   seguridad íntegra de la EEPROM, leída dos veces y verificada en disco. No
>   escribe en la impresora.
> - `oxidink reset [--port PUERTO] [--dir CARPETA] [--json]`: copia de seguridad
>   verificada, confirmación explícita escribiendo `RESETEAR`, escritura limitada
>   y verificación posterior con reversión si algo falla.
>
> La EEPROM D4 está validada en lectura con una **Epson L3210 Series** real
> (`04b8:1188`). Solo ese modelo tiene datos de EEPROM y reseteo verificados; la
> L220 y la L5590 siguen sin datos de EEPROM. El reseteo solo pone el contador a
> cero y **no** vacía las almohadillas.

## Advertencias importantes

- **El reseteo de contadores no vacía las almohadillas.** Poner el contador de
  tinta residual a cero **no** vacía ni sustituye las almohadillas ni el
  depósito de tinta residual. Si están saturados, la tinta puede derramarse y
  dañar la impresora o el entorno. El mantenimiento físico debe hacerlo personal
  cualificado.
- **Copia de seguridad primero.** Toda escritura exige una copia verificada de
  la EEPROM y una confirmación explícita mostrando modelo, puerto, operación y
  riesgos. Conserva siempre tus copias de seguridad.
- **Uso bajo tu propio riesgo.** Oxidink se distribuye sin garantía
  (AGPL-3.0-or-later). Un uso indebido puede dañar la impresora o anular su
  garantía.
- **Sin afiliación con Seiko Epson.** Oxidink no está afiliado, patrocinado ni
  respaldado por Seiko Epson Corporation. «Epson» es una marca de Seiko Epson
  Corporation y se usa únicamente para describir compatibilidad.
- Lee [`docs/SAFETY.md`](docs/SAFETY.md) antes de usar el respaldo o el reseteo.

## Inicio rápido en Windows

La aplicación principal es la ventana `oxidink-gui`, pensada para usar con doble
clic, sin comandos:

1. Si ya tienes el ejecutable, ábrelo con doble clic. Si compilas desde el
   código, ejecuta una vez `cargo build --release -p oxidink-gui` y abre
   `target\release\oxidink-gui.exe`.
2. Enciende y conecta la impresora Epson por USB.
3. Pulsa **Volver a buscar** si la conectaste después de abrir la aplicación.
   La tarjeta muestra el modelo, el puerto y el estado básico del puerto USB.
4. En la tarjeta de una EPSON L3210 Series:
   - **Crear copia de seguridad** lee la EEPROM dos veces, verifica el archivo
     (CRC-32) y muestra su ruta. No escribe en la impresora.
   - **Resetear contador...** crea antes una copia verificada, abre un diálogo
     con modelo, puerto, operación, cambios y riesgos, y solo escribe si
     escribes exactamente `RESETEAR` y pulsas **Escribir y verificar reseteo**.
     Después verifica todas las direcciones y revierte si algo falla.

El ejecutable es portable y no necesita Rust instalado en el equipo donde se
use. En Windows no hay que configurar reglas udev ni permisos de Linux: las
secciones de Linux y macOS son para quien use esos sistemas o para el CI.

## Qué hace `oxidink detect`

`oxidink detect` (Fase 1, solo lectura):

1. Enumera los dispositivos USB conectados mediante
   [`nusb`](https://github.com/kevinmehall/nusb).
2. Filtra los que tienen Vendor ID `0x04b8` (Seiko Epson).
3. Lee la cadena IEEE 1284. En Windows usa primero el IOCTL de solo lectura
   `IOCTL_USBPRINT_GET_1284_ID` del driver `usbprint` instalado, sin reclamar la
   interfaz; como respaldo (y en Linux/macOS) usa `nusb` con la petición
   estándar USB Printer Class `GET_DEVICE_ID` (transferencia de control **IN**,
   `bRequest = 0x00`).
4. Extrae `MFG` (fabricante) y `MDL` (modelo) de la cadena, con respaldo en los
   descriptores USB si faltan.
5. Muestra fabricante, modelo y puerto.

`detect` y `status` no usan D4/EJL ni SNMP. Si un dispositivo Epson no se puede
abrir o leer, se muestra con su `error` y el resto se sigue procesando. En
Windows, la vía `usbprint` no reclama la interfaz ni toca el driver de
impresión. En Linux, `nusb` reclama temporalmente la interfaz de impresora y
vuelve a enlazar el driver del kernel (`usblp`) al terminar.

## Qué hace `oxidink status`

`oxidink status` (Fase 1, solo lectura) detecta las impresoras Epson igual que
`detect` y, para cada una, lee el estado básico del puerto:

- En Windows usa primero el IOCTL de solo lectura
  `IOCTL_USBPRINT_GET_LPT_STATUS` del driver `usbprint` instalado.
- Como respaldo, y en Linux/macOS, usa `nusb` con la petición estándar USB
  Printer Class `GET_PORT_STATUS` (transferencia de control **IN**,
  `bRequest = 0x01`).
- Interpreta el byte estándar: bit 3 sin error, bit 4 seleccionada (en línea) y
  bit 5 sin papel. El byte crudo se muestra como `0x18`, por ejemplo.

Es un estado básico: **no** da niveles de tinta, el contador de tinta residual
ni errores detallados de mantenimiento de Epson, y no lee la EEPROM. Probado con
una Epson L3210 Series (`04b8:1188`): en reposo devuelve `0x18`.

## Qué hace `oxidink backup`

`oxidink backup [--port PUERTO] [--dir CARPETA] [--json]` crea una copia de
seguridad verificada de la EEPROM sin escribir en la impresora:

1. Resuelve el modelo por VID/PID y comprueba que tiene datos de EEPROM
   verificados. Solo la EPSON L3210 Series (`04b8:1188`) los tiene; otros
   modelos se rechazan con un error claro.
2. Entra en la sesión D4/EJL sobre la interfaz de impresora y lee la EEPROM
   completa (`0x0000..=0x07FF`, 2048 bytes) dos veces.
3. Compara ambas lecturas byte a byte; si difieren, aborta sin guardar nada.
4. Crea un archivo nuevo (nunca sobrescribe) en la carpeta indicada o, por
   defecto, en `%LOCALAPPDATA%\Oxidink\backups` (Windows),
   `$XDG_DATA_HOME/oxidink/backups` o `~/.local/share/oxidink/backups`.
5. Relee el archivo del disco y comprueba bytes y CRC-32 antes de mostrar la
   ruta, el rango y el resumen.

La salida legible muestra (ejemplo orientativo, con CRC y ruta ilustrativos):

```text
Copia de seguridad de la EEPROM completada y verificada.
Modelo     : EPSON L3210 Series
Puerto     : usb:001:004
Rango      : 0x0000..=0x07ff (2048 bytes)
CRC-32     : 0x1234abcd
Archivo    : C:\Users\...\Oxidink\backups\oxidink-eeprom-epson-l3210-series-....bin
No se escribió nada en la impresora.
```

Con `--json` se muestra un objeto con `model`, `port`, `start`, `end`,
`length`, `checksum` (cadena hexadecimal) y `path`. Si hay varias impresoras
Epson conectadas, hay que indicar `--port`; si se omite con una sola, se usa
esa.

## Qué hace `oxidink reset`

`oxidink reset [--port PUERTO] [--dir CARPETA] [--json]` resetea el contador de
tinta residual de una EPSON L3210 Series. El flujo es siempre el mismo y no
tiene opciones para omitir ninguna comprobación:

1. Crea una copia de seguridad verificada nueva (igual que `backup`). Si falla,
   aborta.
2. Prepara el plan de reseteo sin escribir: valida la copia, comprueba que la
   EEPROM actual de los contadores coincide con ella y calcula qué bytes
   difieren del objetivo.
3. Muestra modelo, puerto, operación, ruta y CRC-32 de la copia, cambios
   pendientes y riesgos, y pide escribir exactamente `RESETEAR`. Cualquier otra
   respuesta o el fin de entrada (Ctrl+Z/Ctrl+D) cancelan sin escribir.
4. Vuelve a validar el plan contra la copia y la EEPROM actual, escribe **solo**
   los bytes cuyo valor difiere del objetivo, relee todas las direcciones y
   verifica el resultado. Si la escritura o la verificación fallan, restaura
   los valores previos y verifica la restauración; si la restauración también
   falla, el error indica la ruta de la copia para restaurarla.

En modo `--json`, el texto de confirmación se escribe por `stderr` y el
resultado JSON por `stdout` (con `"cancelled": true` si no se confirmó).
No existe ninguna opción `--yes`, `--force` ni similar.

**Advertencia:** el reseteo solo pone el contador a cero; no vacía ni sustituye
las almohadillas de tinta residual. Uso bajo tu propio riesgo; véase
[`docs/SAFETY.md`](docs/SAFETY.md).

## Aplicación gráfica (sin comandos)

`oxidink-gui` es una ventana de escritorio pensada para usar con doble clic,
sin escribir comandos:

- Al abrirse busca automáticamente impresoras Epson conectadas por USB y lee su
  estado básico (sin error, seleccionada y sin papel).
- Muestra una tarjeta por impresora con el modelo, el fabricante, el puerto, el
  ID USB y el estado básico del puerto; si una lectura falla, explica el motivo.
- El estado mostrado es el estándar del puerto USB: no incluye niveles de tinta,
  contadores ni errores detallados de Epson.
- El botón **Volver a buscar** repite la detección y la lectura de estado cuando
  conectes o enciendas la impresora.
- La identificación IEEE 1284 completa se puede desplegar dentro de cada tarjeta.
- **Crear copia de seguridad** guarda una copia verificada de la EEPROM (doble
  lectura, archivo nuevo releído y CRC-32) y muestra la ruta en una tarjeta de
  resultado. No escribe en la impresora.
- **Resetear contador...** crea primero la copia de seguridad verificada,
  prepara el plan sin escribir y abre un diálogo de confirmación con modelo,
  puerto, operación, ruta y CRC-32 de la copia, cambios pendientes y riesgos.
  El campo de confirmación empieza vacío; el botón **Escribir y verificar
  reseteo** solo se habilita al escribir exactamente `RESETEAR`. **Cancelar sin
  escribir** cierra el diálogo sin tocar la impresora. Tras confirmar, el
  resultado muestra las escrituras y la verificación posterior.
- Las operaciones se ejecutan en segundo plano para que la ventana siga
  respondiendo mientras se consulta el USB, y se bloquean entre sí para evitar
  dos accesos simultáneos a la EEPROM.
- Indica claramente que el reseteo solo pone el contador a cero y que no vacía
  ni sustituye las almohadillas de tinta residual.

## Requisitos

- Rust 1.85 o superior (edition 2024), con `rustfmt` y `clippy` para desarrollo.
- En Windows con el toolchain GNU (`x86_64-pc-windows-gnu`), `nusb` compila
  `windows-sys` y necesita `dlltool.exe` de MinGW-w64 en el `PATH` (por ejemplo,
  el paquete `mingw-w64-x86_64-binutils` de MSYS2). Con el toolchain MSVC y
  Visual Studio Build Tools no hace falta nada adicional.

## Compilar y ejecutar

### Aplicación gráfica

```sh
cargo run -p oxidink-gui --release
```

El ejecutable queda en `target/release/oxidink-gui.exe` en Windows (o
`target/release/oxidink-gui` en Linux/macOS). En Windows release no abre consola:
puedes copiarlo donde quieras y ejecutarlo con doble clic.

### Línea de comandos

```sh
cargo run -p oxidink-cli -- detect
cargo run -p oxidink-cli -- detect --json
cargo run -p oxidink-cli -- backup
cargo run -p oxidink-cli -- reset
```

El binario se genera en `target/release/oxidink` (`oxidink.exe` en Windows).
También puedes instalarlo en `~/.cargo/bin`:

```sh
cargo install --path crates/cli
oxidink detect
```

## Uso de la línea de comandos

```text
oxidink detect [--json]
oxidink status [--json]
oxidink backup [--port PUERTO] [--dir CARPETA] [--json]
oxidink reset [--port PUERTO] [--dir CARPETA] [--json]
```

| Opción | Descripción |
| --- | --- |
| `--json` | Muestra el resultado como JSON (`stderr` se usa para la confirmación en `reset`). |
| `--port PUERTO` | Selecciona la impresora por puerto USB si hay más de una detectada. |
| `--dir CARPETA` | Carpeta donde guardar la copia de seguridad (`backup` y `reset`). |

`reset` no tiene ninguna opción para saltar o automatizar la confirmación:
siempre pide escribir `RESETEAR` por la entrada estándar.

Códigos de salida: `0` si la operación termina (incluida la cancelación del
reseteo o que no haya impresoras) y `1` si falla la detección, la operación, la
verificación o la salida. Un fallo de escritura o verificación tras confirmar
devuelve código `1` aunque la reversión se haya completado correctamente; el
mensaje indica el resultado.

### Salida esperada con una Epson L220

Ejemplo orientativo en Linux. El texto exacto del modelo, el Product ID, el
puerto y la cadena IEEE 1284 dependen del firmware y de la conexión; en Windows
el puerto suele tener la forma `usb:<cadena de puertos>`, por ejemplo `usb:1.4`:

```text
$ oxidink detect
Impresoras Epson detectadas: 1

Fabricante : EPSON
Modelo     : EPSON L220 Series
Puerto     : usb:001:004
ID USB     : 04b8:XXXX
```

`XXXX` es el Product ID que devuelva tu impresora; no se incluye en el
repositorio porque no se ha verificado con hardware. Si la lectura de la cadena
IEEE 1284 falla, la salida incluye una línea adicional con el detalle y una
pista según el sistema operativo:

```text
Error      : no se pudo abrir usb:001:004: <detalle> (<pista de permisos>)
```

La versión JSON tiene esta forma (ejemplo con datos simulados; `product_id: 1` y
la cadena IEEE 1284 son ilustrativos):

```json
[
  {
    "error": null,
    "manufacturer": "EPSON",
    "model": "EPSON L220 Series",
    "port": "usb:001:004",
    "product_id": 1,
    "raw_device_id": "MFG:EPSON;CMD:ESCPL2,BDC;MDL:EPSON L220 Series;CLS:PRINTER;DES:EPSON L220 Series;",
    "vendor_id": 1208
  }
]
```

`vendor_id` y `product_id` son números decimales en JSON (`1208` = `0x04b8`). Si
no hay impresoras Epson, `detect` imprime un mensaje y `detect --json` devuelve
`[]`.

### Salida esperada de `oxidink status`

Ejemplo orientativo con una Epson en línea:

```text
$ oxidink status
Impresoras Epson detectadas: 1

Fabricante : EPSON
Modelo     : EPSON L220 Series
Puerto     : usb:001:004
ID USB     : 04b8:XXXX
Estado     : En línea, sin errores (0x18)
```

Si hay un problema, `Estado` muestra `Sin papel`, `Error` o `No seleccionada`
según los bits estándar del puerto. Si el estado no se puede leer, aparece
`No disponible: <detalle>` sin abortar el resto de impresoras. La versión JSON
añade `raw_status`, `selected`, `not_error`, `paper_empty` y `error` (con
`null` en los campos de estado si la lectura falla):

```json
[
  {
    "error": null,
    "manufacturer": "EPSON",
    "model": "EPSON L220 Series",
    "not_error": true,
    "paper_empty": false,
    "port": "usb:001:004",
    "product_id": 1,
    "raw_status": 24,
    "selected": true,
    "vendor_id": 1208
  }
]
```

`raw_status` es el byte de estado en decimal (`24` = `0x18`).

## Permisos USB por sistema operativo

### Windows

En Windows, Oxidink usa el driver `usbprint` que Windows instala con la
impresora: para la identificación IEEE 1284 y el estado básico emplea los IOCTL
de solo lectura `IOCTL_USBPRINT_GET_1284_ID` e `IOCTL_USBPRINT_GET_LPT_STATUS`, y
para el respaldo y el reseteo de la Fase 2 abre la ruta `usbprint` del puerto y
habla D4/EJL (incluida la escritura en la EEPROM cuando el usuario confirma).
No hace falta instalar nada, no se sustituye el driver de Epson y la impresión
normal no se ve afectada. La impresora debe estar instalada en Windows (con su
puerto USB Monitor); si no lo está o la lectura nativa falla, Oxidink intenta la
vía USB genérica con `nusb`/WinUSB.

Solo si ambas vías fallan y el error indica falta de acceso o de WinUSB, puedes
instalar el driver WinUSB con [Zadig](https://zadig.akeo.ie/) para la interfaz
de la impresora. **Advertencia:** sustituir el driver de impresión por WinUSB
puede hacer que la impresora deje de imprimir por USB con Windows y con el
software de Epson; para volver atrás, desinstala el dispositivo en el
Administrador de dispositivos y reinstala el driver de Epson. Cierra Epson
Status Monitor y cualquier aplicación que esté usando la impresora antes de
ejecutar `oxidink`.

### Linux

Las reglas udev incluidas en
[`packaging/linux/99-oxidink.rules`](packaging/linux/99-oxidink.rules) dan
acceso al usuario a los dispositivos USB de Epson:

```sh
sudo cp packaging/linux/99-oxidink.rules /etc/udev/rules.d/99-oxidink.rules
sudo udevadm control --reload-rules
sudo udevadm trigger
```

Desconecta y vuelve a conectar la impresora. La regla usa `GROUP="plugdev"` y
`TAG+="uaccess"`: asegúrate de pertenecer al grupo `plugdev` (`sudo usermod -aG
plugdev "$USER"` y vuelve a iniciar sesión) o de tener una sesión local activa
con systemd-logind. Si tu distribución usa otro grupo, ajusta la regla.

`detect`, `status`, `backup`, `reset` y `oxidink-gui` reclaman temporalmente la
interfaz de impresora: si hay un trabajo de impresión en curso, espera a que
termine o pausa la cola. En Windows, usa la ruta `usbprint` sin reclamar la
interfaz; cierra Epson Status Monitor y cualquier aplicación que esté usando la
impresora antes de ejecutar `backup` o `reset`.

### macOS

`detect`, `status`, `backup`, `reset` y `oxidink-gui` usan el transporte USB
temporalmente: si el driver de impresión tiene reclamada la interfaz, pueden
mostrar un error; cierra las aplicaciones de impresión o elimina temporalmente
la impresora en *Ajustes > Impresoras y escáneres* y vuelve a intentarlo.

## Pruebas y calidad

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

Las pruebas no necesitan impresora: usan `MockTransport`. La integración continua
(`.github/workflows/ci.yml`) ejecuta formato, Clippy, pruebas y compilación en
Linux, Windows y macOS.

## Estructura del proyecto

| Crate | Descripción |
| --- | --- |
| `crates/core` | Tipos comunes, errores, trait `PrinterBackend`, confirmación explícita y parser IEEE 1284. |
| `crates/transport` | Trait `Transport`, `UsbTransport` (IEEE 1284/estado y EEPROM D4/EJL) y `MockTransport` con EEPROM simulada. |
| `crates/usbprint` | Acceso nativo en Windows a `usbprint`: lectura de identificación y estado, y transporte D4 de lectura/escritura de EEPROM. |
| `crates/backend-epson` | Backend Epson: `detect`, `read_status`, `backup_eeprom` verificado, `prepare_waste_reset` y `reset_waste_counter` con verificación y reversión. |
| `crates/models` | Base de datos TOML de modelos: L3210 con USB `04b8:1188` y EEPROM/reseteo verificados en lectura; L220/L5590 pendientes. |
| `crates/cli` | Binario `oxidink` con `detect`, `status`, `backup` y `reset`. |
| `crates/gui` | Aplicación gráfica `oxidink-gui` con egui/eframe: detección, estado, respaldo y reseteo con confirmación explícita. |

## Seguridad de la Fase 2

La Fase 2 implementa las reglas de [`docs/SAFETY.md`](docs/SAFETY.md):

- El respaldo lee la EEPROM completa dos veces, exige lecturas coincidentes,
  crea un archivo nuevo, lo relee y comprueba bytes y CRC-32. Si algo falla, no
  deja copia y no continúa.
- El reseteo exige ese respaldo verificado, valida que la EEPROM actual coincide
  con él, muestra modelo, puerto, operación, cambios y riesgos, y pide una
  confirmación explícita escribiendo `RESETEAR`. No hay auto-confirmación ni
  opciones para omitirla.
- Solo se escriben los bytes que difieren del objetivo. Después se releen todas
  las direcciones y, si la escritura o la verificación fallan, se restauran los
  valores previos y se verifica la restauración.
- El reseteo solo pone el contador a cero; **no** vacía ni sustituye las
  almohadillas de tinta residual.

Las direcciones de contadores, los valores objetivo y la clave de escritura de
la EPSON L3210 Series provienen de reinkpy-fix (AGPL-3.0-or-later) con permiso
explícito, y están documentados en `crates/models/data/models.toml` y `NOTICE`.

## Licencia y créditos

Oxidink se distribuye bajo **AGPL-3.0-or-later**. Consulta [`LICENSE`](LICENSE) y
[`NOTICE`](NOTICE).

Oxidink es una obra basada en [reinkpy](https://codeberg.org/atufi/reinkpy) de
Daniel Gerber y colaboradores, y modificada para Oxidink. `NOTICE` reconoce
también a otros proyectos de referencia (reinkpy-fix, ReInk y
epson-printer-snmp). Con permiso explícito, Oxidink reutiliza y verifica con
hardware datos del modelo EPSON L3210 Series de reinkpy-fix (direcciones de
contadores, valores de reseteo `0x5E`/`0x00` y clave de escritura), manteniendo
su licencia AGPL-3.0-or-later y atribución; el resto de la base de modelos y los
datos de L220/L5590 están pendientes de verificación con hardware.
