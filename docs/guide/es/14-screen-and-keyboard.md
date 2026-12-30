<!-- made from 9a60b53a, text 94cb5729f2fc -->
# La pantalla y el teclado

[English](../14-screen-and-keyboard.md)

Al final de este capítulo trabajarás dentro de una máquina desde el navegador como si estuvieras sentado delante de ella: escribir en cualquier idioma, copiar y pegar, enviar archivos, y entrar cuando no tiene red. Antes,
lee [Máquinas](10-machines.md).

La pantalla, el teclado, **Type text** (escribir texto) y la consola de texto se miraron con un Ubuntu 24.04 para este capítulo. Lo que se dice del portapapeles, los archivos, el sonido, el teléfono, pasar el teclado y el menú de arranque viene del programa y
de [su documento](../../SCREEN.md), en inglés, que dice cómo se probó cada cosa.

## Cuándo usarla

La pantalla de la página muestra lo que mostraría un monitor, desde el primer mensaje del firmware. No necesita nada dentro de la máquina. Por eso es para estos momentos:

- Para instalar un sistema.
- Para reparar uno que no arranca, o que ha perdido la red.
- Para usar un escritorio de vez en cuando.

Para el trabajo diario en un Linux es mejor `ssh`, y en un Windows, su propio Escritorio remoto. Están hechos para eso. Esta pantalla es la puerta que siempre está ahí.

## Cómo funciona

![Las teclas van de tu navegador a Oxhive y a la máquina, y las imágenes vuelven por el mismo camino](img/14-way.svg)

Muchos sistemas abren un puerto para la pantalla de cada máquina. Aquí no hay ninguno: Oxhive da a la máquina un extremo de una conexión, y habla con tu navegador a través de la página en la que ya has iniciado sesión. Si termina tu permiso o tu sesión, la
pantalla se cierra en pocos segundos, aunque estuviera abierta.

Cuando no se mueve nada, no se envía nada. Cuando ocultas la página, también se para.

### Las teclas viajan por su lugar

Esta es la idea que explica casi todas las sorpresas.

![La tecla junto a la L escribe ñ en una máquina puesta en español, y un punto y coma en una puesta en inglés](img/14-places.svg)

Tu navegador no dice "ñ". Dice "la tecla que está junto a la L". El sistema de dentro decide qué letra tiene esa tecla, como con un teclado real. Así que:

- Si la máquina tiene puesto el mismo teclado que el tuyo, todo sale como lo pulsas, también `@`, `~` y AltGr.
- Si no, algunos signos cambian de lugar. Las letras salen casi todas bien, y los signos no.

La solución está dentro de la máquina: pon su teclado igual que el tuyo. En Debian y Ubuntu:

```sh
sudo dpkg-reconfigure keyboard-configuration
```

> **Cuidado.** Los instaladores empiezan en inglés. Si escribes una contraseña con signos antes de elegir el teclado, puede que no sea la que crees. Escríbela una vez donde puedas verla.

## Úsala

![La página de una máquina, con su pantalla a la izquierda y su estado, su sistema y su hardware a la derecha](../img/14-page.png)

1. Abre la página de la máquina. Su pantalla está ahí, y se conecta sola.
2. Haz clic en ella. Un marco muestra que tiene el teclado. Ahora todo lo que escribes va a la máquina.
3. Para salir, haz clic en cualquier otro lugar de la página. Sin ratón, pulsa `Ctrl` y `Alt` a la vez, las de la izquierda, y suéltalas: `Tab` también va a la máquina, pero después de eso sigue por la página.

Algunos sistemas antiguos quieren los movimientos de un ratón y no su posición. Entonces la línea de debajo dice **Click the screen to use its mouse. Esc gives it back** (haz clic en la pantalla para usar su ratón; Esc lo devuelve). También la ves un momento
en cualquier otro sistema, hasta que ha arrancado su controlador.

### Las teclas que se queda el navegador

`Ctrl+Alt+Del` (`Ctrl+Alt+Supr`), `Alt+Tab` o `Ctrl+W` no llegan a la máquina: tu propio ordenador las usa antes. Hay dos maneras:

- **Keys** (teclas) las tiene en un menú: `Ctrl+Alt+Del`, `Ctrl+Shift+Esc`, `Alt+Tab`, `Alt+F4`, `Ctrl+W`, la tecla Windows sola, con R y con L, `Print Screen` (`Impr Pant`), y de `Ctrl+Alt+F1` a `F3`.
- **Full screen** (pantalla completa) da a la máquina casi todas directamente, en Chrome y Edge y con la página en HTTPS. `Ctrl+Alt+Del` siempre necesita el menú.

### Pegar donde no hay portapapeles

La primera pantalla de un sistema, un instalador o una consola de texto no tienen portapapeles. **Type text** escribe por ti, tecla a tecla.

1. Haz clic en la máquina, donde tiene que ir el texto.
2. Pulsa **Type text** y pégalo ahí. **Hide what I write** (ocultar lo que escribo) es para contraseñas.
3. En **Keyboard set in the machine** (teclado puesto en la máquina), elige el que está puesto dentro, y no el tuyo.
4. **Type it** (escribirlo).

Si ese teclado no puede escribir un carácter, no se escribe nada, y dice cuál es. El texto no se guarda en ningún sitio, tampoco en el registro de auditoría. Admite hasta 20,000 teclas. Para más, envía un archivo.

Hay nueve teclados: inglés (Estados Unidos y Reino Unido), español (España y Latinoamérica), alemán, francés, italiano y portugués (Portugal y Brasil).

### Portapapeles

Necesita un programa dentro, el mismo que usan otros sistemas: `spice-vdagent` en un Linux con escritorio, y las [herramientas de VirtIO](15-windows.md) en Windows. Cuando responde, aparece un botón **Clipboard** (portapapeles):

- **Copy mine to the machine** (copiar el mío a la máquina). Después pega allí.
- **Copy the one of the machine** (copiar el de la máquina). Se puede pulsar cuando se ha copiado algo dentro.
- **Share it while I use this machine** (compartirlo mientras uso esta máquina) hace las dos cosas solo. Se recuerda en este navegador, para esta máquina.

Solo texto, hasta 1 MiB. No se copia nada hasta que lo pides. Es a propósito: tu portapapeles puede tener una contraseña que no es para esa máquina.

### Enviar un archivo

Suéltalo sobre la pantalla, o elige **Send a file…** (enviar un archivo) en el menú **More about the screen** (más sobre la pantalla), al final de la barra. Necesita el mismo programa dentro, y a alguien con la sesión iniciada en su escritorio. Va de uno en uno, hasta 4 GiB, y llega al escritorio o a las descargas.

No hay camino en el otro sentido, también a propósito. Una máquina que ha sido atacada no debe poder dejar un archivo en tu ordenador. Para sacar archivos, usa la red, o
[explora una copia de seguridad](31-restore.md). Solo un [Android](28-android.md) tiene una salida, para un archivo que tú eliges.

### Tamaño

**Fit in its place** (ajustar a su lugar) hace la imagen más grande o más pequeña para llenar su espacio. **Point by point** (punto por punto) la muestra en su tamaño real.

Es mejor que la máquina cambie su propio tamaño. Con la tarjeta de vídeo **VirtIO** y el programa del portapapeles, un escritorio toma solo el tamaño de tu ventana, y las letras se ven nítidas. Si falta el programa, elige **The machine takes this size** (la máquina toma este tamaño). Una
pantalla de texto de Linux no lo hace sola, porque perdería sus últimas líneas.

### Sonido

Está apagado. Elige **Sound** (sonido) en el menú. La máquina necesita una **Sound card** (tarjeta de sonido) en sus ajustes, que recibe en su próximo arranque.

### Desde un teléfono

- Un toque es un clic. Uno largo es el otro botón. Dos dedos desplazan o amplían.
- **Larger** (más grande) hace que la imagen ocupe toda la altura, para leerla. Entonces un dedo la mueve.
- **Keyboard** (teclado) abre el del teléfono, con una fila para las teclas que un teléfono no tiene. `Ctrl`, `Alt`, `Shift` y `Win` se quedan pulsadas hasta la tecla siguiente.
- La primera tecla de esa fila, por ejemplo **US**, es el teclado que está puesto en la máquina. Es una suposición. Si los signos salen mal, cámbialo.

## Varias personas

Hasta ocho personas pueden mirar la misma máquina. Solo una tiene el teclado. Las demás leen **ana has the keyboard. You are only looking** (ana tiene el teclado; tú solo miras), y pueden pulsar **Ask for it** (pedirlo).

Quien lo tiene ve la petición y elige **Give it** (darlo) o **Keep it** (quedárselo). Si no hay respuesta en 15 segundos, cambia de manos. Nadie puede dejar bloqueado el teclado por irse a comer.

Es una buena manera de enseñar: una persona trabaja, la otra mira, y después cambian.

## El menú de arranque

El firmware puede preguntar desde dónde arrancar, una vez, sin cambiar ningún ajuste. Es para un disco de reparación.

1. Apaga la máquina.
2. En su menú, elige **Start in its boot menu** (arrancar en su menú de arranque).
3. El firmware espera 20 segundos. Debajo de la pantalla hay un botón, **Open the boot menu** (abrir el menú de arranque). Púlsalo.
4. Elige con las flechas y Enter.

## La consola de texto

Además de la pantalla, cada máquina tiene un puerto serie, como los ordenadores antiguos. Lo que pasa por él es texto y no una imagen: puedes seleccionarlo, buscar en él y guardarlo. Conserva los últimos 256 KiB, también de antes de que la abrieras. Elige
**Text console** (consola de texto) en el menú, y **Screen** (pantalla) para volver. `Ctrl` y `Alt` a la vez salen de ella, como de la pantalla.

Es la mejor herramienta para un servidor que no arranca, porque los mensajes no desaparecen.

Un Linux escribe ahí si se le dice. Las imágenes hechas para la nube ya vienen así. En otro, edita `/etc/default/grub`, añade `console=tty0 console=ttyS0` a `GRUB_CMDLINE_LINUX`, y ejecuta `sudo update-grub`. La última que se nombra recibe los
mensajes del arranque.

![La consola de texto con los mensajes de un Linux que acaba de arrancar y pregunta quién entra](../img/14-text-console.png)

| Botón | |
|---|---|
| **Search** (buscar) | Busca una palabra en todo lo que conserva |
| **Fit** (ajustar) | Escribe una orden, `stty`, que dice al sistema el tamaño de esta ventana. Úsalo cuando las líneas largas salen cortadas, con el sistema esperando una orden |
| **Save** (guardar) | Todo el texto, en un archivo |
| **Screen** | Vuelve a la imagen |

## Cuánto tarda una tecla

![Una tecla tarda 38 ms en verse sin retraso en la red, 58 con 20 ms y 121 con 80 ms](img/14-key-to-picture.svg)

Es el tiempo desde que se pulsa una tecla hasta que se ve su letra, con una máquina en modo de texto. El servidor y el navegador estaban en un mismo ordenador ocupado, y el retraso de la red se añadió para ver su efecto. Las cifras son de [SCREEN.md](../../SCREEN.md#numbers), en inglés, que tiene más.

Lo que más notas es la red. Con 20 ms de ida y vuelta, como dentro de un país, es cómodo. Con 80, como al otro lado de un océano, se puede usar y lo notas.

Una película en una ventana se puede ver, con unas 14 imágenes por segundo. Cuando escribes, la película espera y las letras no. Para vídeo a pantalla completa o juegos, usa un programa hecho para eso dentro de la máquina.

## Qué queda registrado

El [registro de auditoría](54-audit.md) anota quién abrió una pantalla, durante cuánto tiempo, si se escribió o se hizo clic en algo, quién cambió el teclado, y los nombres y tamaños de los archivos. Nunca tiene lo que se escribió, ni lo que había en el portapapeles.

## Qué puede ir mal

**Connecting…** (conectando) que no termina, o **The connection was cut. Trying again…** (Se cortó la conexión. Intentándolo otra vez…) La página funciona y la pantalla no. Entre tú y el nodo suele haber un proxy que no deja pasar los WebSockets. Para saberlo, abre directamente la página
del nodo. Si ahí funciona, configura el proxy.

**Pictures, about 4 a second.** (Imágenes, unas 4 por segundo.) En lugar de la pantalla en vivo hay fotografías de ella. El motivo viene después, en la misma línea. Si la arrancó una versión anterior, apaga la máquina y arráncala desde la página. Si el navegador es demasiado antiguo, actualízalo.

**La máquina muestra otros signos.** El teclado de dentro no es el tuyo. Mira [más arriba](#las-teclas-viajan-por-su-lugar).

**Nothing was typed: that keyboard does not have …** (No se escribió nada: ese teclado no tiene …) En **Type text**, ese carácter no existe en el teclado elegido. Mira cuál está puesto dentro.

**Here the clipboard is not shared: spice-vdagent does not answer inside.** (Aquí no se comparte el portapapeles: spice-vdagent no responde dentro.) Es una nota, dos minutos después del arranque, sobre lo que esta máquina podría tener y no tiene. Si es un servidor sin escritorio, olvídala. Las otras notas son parecidas:

| Dice | Qué hacer |
|---|---|
| **the machine has no port for it (Hardware, Edit)** (la máquina no tiene un puerto para eso) | En **Clipboard and size** (portapapeles y tamaño), elige **Through the tools of its system** (mediante las herramientas de su sistema) |
| **spice-vdagent does not answer inside** (spice-vdagent no responde dentro) | Instálalo: `sudo apt install spice-vdagent`, y vuelve a entrar en el escritorio |
| **its driver is missing** (falta su controlador) | Tiene la tarjeta VirtIO y su sistema no la conoce. En Windows, instala las [herramientas de VirtIO](15-windows.md) |
| **the video card cannot (Hardware, Edit)** (la tarjeta de vídeo no puede) | La tarjeta es **Standard** (normal) o **Cirrus**. Cámbiala a **VirtIO** si su sistema tiene el controlador |

**You do not have the keyboard of the machine.** (No tienes el teclado de la máquina.) Lo tiene otra persona. Pídelo.

**… was not sent. Nobody is logged in inside.** (… no se envió. Dentro no hay nadie con la sesión iniciada.) El archivo necesita un escritorio con una persona en él. **The session inside is locked: unlock it first** (la sesión de dentro está bloqueada: desbloquéala antes) y **There is no room for it inside** (dentro no hay sitio para él) dicen el resto.

**The connection was cut before the file was whole. Send it again.** (La conexión se cortó antes de que el archivo estuviera entero. Envíalo otra vez.) No sigue desde donde estaba.

**Too many people are looking at this machine.** (Demasiadas personas están mirando esta máquina.) Ya hay ocho.

**Your permission to see this machine has ended.** (Tu permiso para ver esta máquina ha terminado.) Alguien ha cambiado tu rol, o tu sesión ha terminado.

**La pantalla está negra.** Haz clic en ella y pulsa una tecla: muchos sistemas apagan la imagen para ahorrar. Si sigue negra después del arranque, mira en la consola de texto, y si el sistema tiene un controlador para su tarjeta de vídeo. **Standard** es la que conocen todos los sistemas.

**Nothing was written yet. Press Enter: if the system uses this port, it answers** (todavía no se ha escrito nada; pulsa Enter: si el sistema usa este puerto, responde), en la consola de texto. El sistema no usa el puerto serie. Mira [cómo decírselo](#la-consola-de-texto).

## Pruébalo

**1.** Estás en Francia, con un teclado francés. Escribes `azerty` en una máquina que se acaba de instalar en inglés. ¿Qué escribe?

<details><summary>Respuesta</summary>

`qwerty`. Tu A está donde un teclado inglés tiene la Q, y tu Z donde tiene la W. Las otras cuatro están en el mismo lugar.

</details>

**2.** Abre la misma máquina en dos ventanas del navegador. ¿Cuál tiene el teclado? Pásalo a la otra.

<details><summary>Respuesta</summary>

La que abriste primero. La segunda dice quién lo tiene, y que tú solo miras. Pulsa **Ask for it** en ella, y **Give it** en la primera. O espera 15 segundos.

</details>

**3.** Un servidor se reinició solo anoche, y quieres leer lo que dijo al arrancar. ¿Dónde miras?

<details><summary>Respuesta</summary>

En la consola de texto, si su Linux escribe ahí. Tiene los últimos 256 KiB, sin que nadie estuviera mirando en ese momento. La imagen solo tiene la última pantalla. Si el texto ya ha salido de ella, el registro del sistema de dentro tiene más: `journalctl -b`.

</details>

## Todas las funciones

Lo que hay debajo de la pantalla:

| Función | Para qué sirve |
|---|---|
| **Keys** | Combinaciones que se quedan el navegador o tu sistema |
| **Type text** | Escribir un texto tecla a tecla |
| **Clipboard** | [Copiar y pegar](#portapapeles). Solo con el programa dentro |
| **Full screen**, **Leave full screen** (salir de la pantalla completa) | Más sitio, y casi todas las teclas |
| **Keyboard**, **Larger**, **Whole** (entera) | [En un teléfono](#desde-un-teléfono) |
| **Ask for it**, **Give it**, **Keep it** | [El teclado, entre varios](#varias-personas) |
| **Open the boot menu** | Después de **Start in its boot menu** |
| **Get its tools** (conseguir sus herramientas), **Repair it** (repararla) | Solo en [Windows](15-windows.md) |

En el menú **More about the screen**:

| Función | Para qué sirve |
|---|---|
| **Fit in its place**, **Point by point** | Cómo se ve la imagen |
| **The machine takes this size** | Decir a la máquina el tamaño de tu ventana |
| **Always exact, even if it is slower** (siempre exacta, aunque sea más lenta) | Las fotografías que se mueven también se envían sin pérdida. Para diseño, con una buena red |
| **Sound** | Oírla. Necesita una tarjeta de sonido |
| **Send a file…** | [A la máquina](#enviar-un-archivo) |
| **Text console** | [El puerto serie](#la-consola-de-texto) |
| **Open in its own window** (abrir en su propia ventana) | La pantalla sola, en otra ventana |
| **Small, over other windows** (pequeña, sobre otras ventanas) | Una imagen pequeña que sigue a la vista mientras haces otras cosas |
| **Save a picture of it** (guardar una imagen de ella) | Un archivo PNG, en tu ordenador |

En los ajustes de la máquina, grupo **Screen**. Se usan desde su próximo arranque:

| Ajuste | Valores |
|---|---|
| **Video card** (tarjeta de vídeo) | **VirtIO**, que sigue el tamaño de la ventana. **Standard**, que funciona con cualquier sistema. **Cirrus**, para sistemas de antes del 2000 |
| **Pointer** (puntero) | **Exact position** (posición exacta), o **Mouse** (ratón) para sistemas sin USB |
| **Clipboard and size** | **Through the tools of its system**, u **Off** (apagado) |
| **Sound card** | **None** (ninguna), o **Heard in the page when it is asked for** (se oye en la página cuando se pide) |

> **Conviene saber.** Un sistema que ya está instalado puede necesitar otro controlador después de cambiar la tarjeta de vídeo. Si la pantalla se queda negra, vuelve a poner la que tenía.

Todo esto es para quien es operador de la máquina. Los ajustes son para su administrador.

Para programas: `GET /vms/{id}/screen` da un PNG con lo que hay en la pantalla, `POST /vms/{id}/input` pulsa teclas y mueve el puntero, y `GET /vms/{id}/console` y `GET /vms/{id}/serial` son la pantalla en vivo y el texto. Con las dos primeras, un script puede llevar una máquina por
toda su instalación.

## Para saber más

- [La pantalla de las máquinas](../../SCREEN.md): cómo se hacen las imágenes, qué se envía, y todas las cifras. En inglés.
- [Windows](15-windows.md) tiene controladores y herramientas propios.
- [Encontrar un fallo](80-find-a-fault.md), cuando la máquina ni siquiera muestra su firmware.
