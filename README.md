Español | [English](README.en.md)

# Oxidink

Oxidink es una alternativa libre a Epson Adjustment Program escrita en Rust, con
una arquitectura pensada para soportar varios fabricantes (de momento solo
Epson). Su objetivo es ofrecer utilidades transparentes y auditables para el
mantenimiento de impresoras, empezando por la detección. La aplicación de
escritorio está pensada principalmente para Windows; Linux y macOS también son
compatibles gracias a que el transporte USB es multiplataforma.

> **Estado: Fase 1 (solo lectura).** Hay una aplicación gráfica
> (`oxidink-gui`) para usar con doble clic, sin comandos, y comandos de consola
> equivalentes (`oxidink detect [--json]` y `oxidink status [--json]`). Oxidink
> no escribe en la impresora, no resetea contadores, no lee ni modifica la
> EEPROM y no envía comandos de impresión.

## Advertencias importantes

- **El reseteo de contadores no vacía las almohadillas.** En fases futuras,
  poner el contador de tinta residual a cero **no** vacía ni sustituye las
  almohadillas ni el depósito de tinta residual. Si están saturados, la tinta
  puede derramarse y dañar la impresora o el entorno. El mantenimiento físico
  debe hacerlo personal cualificado.
- **Uso bajo tu propio riesgo.** Oxidink se distribuye sin garantía
  (AGPL-3.0-or-later). Un uso indebido puede dañar la impresora o anular su
  garantía.
- **Sin afiliación con Seiko Epson.** Oxidink no está afiliado, patrocinado ni
  respaldado por Seiko Epson Corporation. «Epson» es una marca de Seiko Epson
  Corporation y se usa únicamente para describir compatibilidad.
- Lee [`docs/SAFETY.md`](docs/SAFETY.md) antes de usar cualquier fase futura que
  escriba en la impresora.

## Inicio rápido en Windows

La aplicación principal es la ventana `oxidink-gui`, pensada para usar con doble
clic, sin comandos:

1. Si ya tienes el ejecutable, ábrelo con doble clic. Si compilas desde el
   código, ejecuta una vez `cargo build --release -p oxidink-gui` y abre
   `target\release\oxidink-gui.exe`.
2. Enciende y conecta la impresora Epson por USB.
3. Pulsa **Volver a buscar** si la conectaste después de abrir la aplicación.
   La tarjeta muestra el modelo, el puerto y el estado básico del puerto USB.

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

No se usa D4/EJL ni SNMP en esta fase. Si un dispositivo Epson no se puede abrir
o leer, se muestra con su `error` y el resto se sigue procesando. En Windows, la
vía `usbprint` no reclama la interfaz ni toca el driver de impresión. En Linux,
`nusb` reclama temporalmente la interfaz de impresora y vuelve a enlazar el
driver del kernel (`usblp`) al terminar.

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
ni errores detallados de mantenimiento de Epson, y no lee la EEPROM. Las
operaciones `backup_eeprom` y `reset_waste_counter` siguen sin estar
disponibles. Probado con una Epson L3210 Series (`04b8:1188`): en reposo
devuelve `0x18`.

## Aplicación gráfica (sin comandos)

`oxidink-gui` es una ventana de escritorio pensada para usar con doble clic,
sin escribir comandos:

- Al abrirse busca automáticamente impresoras Epson conectadas por USB y lee su
  estado básico (sin error, seleccionada y sin papel).
- Muestra una tarjeta por impresora con el modelo, el fabricante, el puerto, el
  ID USB y el estado básico del puerto; si una lectura falla, explica el motivo
  y ofrece una pista según el sistema operativo.
- El estado mostrado es el estándar del puerto USB: no incluye niveles de tinta,
  contadores ni errores detallados de Epson.
- El botón **Volver a buscar** repite la detección y la lectura de estado cuando
  conectes o enciendas la impresora.
- La identificación IEEE 1284 completa se puede desplegar dentro de cada tarjeta.
- Indica claramente que la Fase 1 es de solo lectura y que el reseteo de
  contadores (en fases futuras) no vacía las almohadillas.

La búsqueda se ejecuta en segundo plano, así que la ventana sigue respondiendo
mientras se consulta el USB.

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
```

| Opción | Descripción |
| --- | --- |
| `--json` | Muestra el resultado como un array JSON. |

Códigos de salida: `0` si la operación termina (aunque no haya impresoras) y `1`
si falla la enumeración USB o la escritura de la salida.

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

En Windows, Oxidink lee la identificación IEEE 1284 y el estado básico a través
del driver `usbprint` que Windows instala con la impresora, usando los IOCTL de
solo lectura `IOCTL_USBPRINT_GET_1284_ID` e `IOCTL_USBPRINT_GET_LPT_STATUS`. No
hace falta instalar nada, no se sustituye el driver de Epson y la impresión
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

`detect` y `oxidink-gui` reclaman temporalmente la interfaz de impresora: si hay
un trabajo de impresión en curso, espera a que termine o pausa la cola.

### macOS

`nusb` usa IOKit y normalmente no requiere permisos especiales. Si el driver de
impresión tiene reclamada la interfaz, `detect` o `oxidink-gui` pueden mostrar un
error: cierra las aplicaciones de impresión o elimina temporalmente la impresora
en *Ajustes > Impresoras y escáneres* y vuelve a intentarlo.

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
| `crates/core` | Tipos comunes, errores, trait `PrinterBackend` y parser IEEE 1284. |
| `crates/transport` | Trait `Transport`, `UsbTransport` (solo lectura) y `MockTransport`. |
| `crates/usbprint` | Lectura nativa en Windows de la identificación IEEE 1284 y del estado del puerto (IOCTL de solo lectura de `usbprint`). |
| `crates/backend-epson` | Backend Epson: `detect` y `read_status` estándar sobre el transporte; `backup_eeprom` y `reset_waste_counter` devuelven `Unsupported`. |
| `crates/models` | Base de datos TOML de modelos con serde; L3210 con USB `04b8:1188` verificado y L220/L5590 pendientes de verificación. |
| `crates/cli` | Binario `oxidink` con `detect [--json]` y `status [--json]`. |
| `crates/gui` | Aplicación gráfica `oxidink-gui` con egui/eframe: detección, estado básico y solo lectura. |

## Seguridad y fases futuras

La Fase 1 es estrictamente de solo lectura. `read_status` está implementado en
el backend Epson mediante la petición estándar `GET_PORT_STATUS` (o el IOCTL de
solo lectura equivalente en Windows). Cualquier escritura futura (copia de
seguridad de EEPROM, reseteo de contadores, etc.) deberá cumplir las reglas de
[`docs/SAFETY.md`](docs/SAFETY.md): copia de seguridad previa de la EEPROM,
confirmación explícita del usuario y verificación posterior. Las operaciones
`backup_eeprom` y `reset_waste_counter` ya existen en el trait `PrinterBackend`,
pero devuelven `CoreError::Unsupported`.

## Licencia y créditos

Oxidink se distribuye bajo **AGPL-3.0-or-later**. Consulta [`LICENSE`](LICENSE) y
[`NOTICE`](NOTICE).

Oxidink es una obra basada en [reinkpy](https://codeberg.org/atufi/reinkpy) de
Daniel Gerber y colaboradores, y modificada para Oxidink. `NOTICE` reconoce
también a otros proyectos de referencia (reinkpy-fix, ReInk y
epson-printer-snmp). Oxidink no copia la base de datos de modelos, direcciones
de memoria ni claves de escritura de esos proyectos; las entradas de L220 y
L5590 están pendientes de verificación con hardware y de la L3210 solo se ha
verificado con hardware su ID USB (`04b8:1188`), sin direcciones de contadores.
