<!-- made from 9a60b53a, text 5a4f9d29ed4f -->
# Android

[English](../28-android.md)

Al final de este capítulo tendrás un Android que se usa desde el navegador, con el dedo en un teléfono o con el ratón en un ordenador. Antes, lee
[La primera máquina](02-first-machine.md). No necesitas nada más: ni disco, ni cuenta, ni licencia que aceptar.

## Qué obtienes

Android está hecho para teléfonos, y un teléfono no tiene instalador. Por eso Oxhive no te pide un disco: descarga un sistema que ya está instalado, lo prepara y lo arranca.

![Tu navegador envía manos y recibe imágenes. La máquina tiene un disco con el sistema, otro con tus archivos y una pantalla](img/28-inside.svg)

- Es **LineageOS 24.0**, que es Android 17, construido para máquinas virtuales. No es una imagen oficial de LineageOS: la hace una sola persona, a la vista de todos.
- Está hecho solo de partes libres. **No tiene Google Play ni los servicios de Google**, y las aplicaciones que los necesitan no funcionan.
- Su pantalla la dibujan los procesadores de la máquina, porque Oxhive no le presta la tarjeta gráfica del nodo. Por eso pide cuatro.

## Crea uno

1. Pulsa **New machine…** (nueva máquina).
2. En **Install from** (instalar desde), elige **Android (LineageOS)**. El diálogo rellena lo demás.
3. En **Screen** (pantalla), elige una forma. No se puede cambiar después.

   | Forma | Para |
   |---|---|
   | **Tablet, 1280 × 720** (tableta) | Casi todo. Es la mejor para empezar |
   | **Phone, 720 × 1280** (teléfono) | Aplicaciones que solo se ven bien en un teléfono, y usarlo desde uno |
   | **Computer, 1920 × 1080** (ordenador) | Una pantalla grande. Tiene el doble de puntos que dibujar, así que las películas y los juegos se mueven más despacio |

4. Deja **Also run applications for ARM (experimental)** (ejecutar también aplicaciones para ARM) como está, salvo que sepas que lo necesitas. [Más abajo](#aplicaciones-para-arm) se explica.
5. Pulsa **Create and start** (crear y arrancar).

![El diálogo de una máquina nueva con Android elegido en Install from, y la forma de su pantalla](../img/28-new-machine.png)

El primero de un nodo descarga 1,1 GiB, y los siguientes usan la misma imagen. Después tarda menos de un minuto en llegar a su pantalla de inicio. Tiene el idioma y la zona horaria de tu
navegador. Nadie tiene que tocar ningún menú.

## Úsalo

| | Desde un ordenador | Desde un teléfono |
|---|---|---|
| Tocar | Clic. Mantén el botón para una pulsación larga | Tu dedo, o varios |
| Mover una lista | La rueda, o arrastrarla | Tu dedo |
| **Back** (atrás) | El botón derecho, `Esc` o **Back** | **Back** |
| **Home** (inicio) | `Alt+H` o **Home** | **Home** |
| **Recent applications** (aplicaciones recientes) | `Alt+S` o su botón | Su botón |
| Girarlo | **Turn the screen** (girar la pantalla) | **Turn the screen** |
| Escribir | Tu teclado, con sus acentos | **Keyboard** (teclado) |

![Las aplicaciones del Android en la página de su máquina, con los cuatro botones de un teléfono debajo de la pantalla](../img/28-used.png)

Los botones están debajo de la pantalla. Android escribe lo que tú escribes: da igual qué teclado crea que tiene.

### Copiar y pegar

Desde un ordenador, `Ctrl+C` dentro del Android deja el texto también en tu portapapeles, y `Ctrl+V` pega allí lo que copiaste en tu ordenador. No se comparte nada más, salvo que lo pidas en **Clipboard** (portapapeles).

### Instalar una aplicación

Suelta su archivo `.apk` sobre la pantalla. Cuando diga que está instalada, estará entre sus aplicaciones.

> **Cuidado.** Una aplicación de una página que no conoces puede hacer dentro de ese Android todo lo que le permitas. [F-Droid](https://f-droid.org) las tiene libres y revisadas por personas.

### Archivos

Cualquier otro archivo que sueltes acaba en sus descargas, en **Files** (archivos). Para sacar uno, ponlo en las descargas del Android, abre **More about the screen** (más sobre la pantalla) y elige **Take a file out…** (sacar un archivo).
Va a las descargas de tu ordenador. La máquina no puede enviarte ninguno por su cuenta.

### Sonido

Elige **Sound** (sonido) en **More about the screen**.

## Aplicaciones para ARM

Los teléfonos tienen procesadores ARM, y tu nodo tiene de otra clase. A la mayoría de las aplicaciones les da igual. Algunos juegos y programas solo tienen código para ARM, y Android los rechaza.

Con **Also run applications for ARM (experimental)** se pone en el sistema un traductor libre que se llama Digitalis. Probamos seis aplicaciones que solo tienen código para ARM. Las seis se abren y funcionan, en menos de un segundo cada una.
Es experimental porque el traductor es joven. Se elige al crear la máquina, y no se puede añadir ni quitar después.

## Consérvalo

- **Suspend** (suspender) y **Snapshots** (instantáneas) funcionan como en cualquier otra máquina. Mira [Suspender y la memoria](25-suspend-and-memory.md) e [Instantáneas](24-snapshots.md).
- Las **Backups** (copias) también. Un Android no tiene agente, así que la copia queda como tras un corte de luz, y Android se repara al arrancar. Si quieres una en reposo, apágalo antes.
- **Shut down** (apagar) lo apaga en unos segundos.
- No se actualiza solo. Una versión nueva de Oxhive puede traer una imagen más nueva, para las máquinas nuevas.

## Todos los ajustes

| Ajuste | Lo que pone Oxhive | Por qué |
|---|---|---|
| Procesador | 4 núcleos | Dibujan la pantalla. Con menos se mueve más despacio |
| Memoria | 4 GiB, y 2 como mínimo | Con menos cierra aplicaciones para hacer sitio |
| Disco | 16 GiB para tus cosas, y 5 GiB para el sistema | 8 GiB como mínimo. El segundo se añade solo |
| Disco y tarjeta de red | VirtIO | Tiene sus controladores |
| Firmware | UEFI, sin Secure Boot | Su imagen no está firmada |
| Tarjeta de vídeo | VirtIO | Es la que conoce |
| Tarjeta de sonido | Sí | |
| **Clipboard and size** (portapapeles y tamaño) | Sí, siempre | Por ahí van los botones, el texto y los archivos |

## Qué falla

| Qué pasa | Por qué | Qué hacer |
|---|---|---|
| `Android did not install it: it only has code for ARM, and this machine has another processor` | La aplicación no tiene código para este procesador | Busca otra versión, o crea un Android con la casilla de ARM |
| `Android did not install it: it is only one part of an application that comes in several` | Salió de una tienda que las divide | Busca su `.apk` completo |
| `Android did not install it: one with the same name and another signature is installed. Remove that one first` | Dos personas construyeron la misma aplicación | Mantén pulsado su icono, quítala y suelta el archivo otra vez |
| Una aplicación dice que necesita Google Play | No hay | Busca una que no lo necesite, por ejemplo en F-Droid |
| Se mueve despacio | Sus procesadores están ocupados, o tiene menos de cuatro | Mira **Use** (uso) en su página, y las otras máquinas del nodo |

## Pruébalo

**1.** Crea un Android con forma de tableta e instala una aplicación de F-Droid sin abrir su navegador.

<details>
<summary>Respuesta</summary>

Descarga el `.apk` en tu ordenador desde la página de F-Droid y suéltalo sobre la pantalla de la máquina.

</details>

**2.** Quieres ver cómo queda tu página web en un teléfono. ¿Qué forma eliges, y qué ajuste cambias?

<details>
<summary>Respuesta</summary>

**Phone, 720 × 1280**, y ninguno. Si ya tienes una tableta, crea otra máquina: la imagen ya está y se tarda un minuto. La forma no se puede cambiar después.

</details>

**3.** Una aplicación no se deja instalar y dice que solo tiene código para ARM. ¿Qué dos caminos tienes?

<details>
<summary>Respuesta</summary>

Buscar una versión para x86_64, que va más rápida. O crear otro Android con **Also run applications for ARM (experimental)**. Al que tienes ya no se le puede poner.

</details>

## Para saber más

- [Android](../../ANDROID.md): qué imagen es, su licencia, qué se cambia en ella y todas las cifras.
- [La pantalla](../../SCREEN.md).
- [La pantalla y el teclado](14-screen-and-keyboard.md) para los demás sistemas.
