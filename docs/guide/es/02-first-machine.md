<!-- made from a05a1170, text 488e029a1a2b -->
# La primera máquina

[English](../02-first-machine.md)

Al final de este capítulo tendrás una máquina con Ubuntu Server que instalaste tú, y entrarás en ella desde su pantalla y por la red. Necesitas [Oxhive
instalado](01-install.md) y la página abierta. Cuenta con media hora, casi toda de espera.

## Qué va a pasar

![Subes un disco de instalación y creas una máquina con un disco vacío. Su instalador copia el sistema al disco. Después inicias sesión](img/02-steps.svg)

Una máquina nueva es como un ordenador recién sacado de la caja: tiene piezas y no tiene sistema. Para ponerle uno, le das un **disco de instalación**. Es un
archivo que termina en `.iso`, con el mismo contenido que escribirías en una memoria USB para un ordenador real. La máquina arranca desde él, un instalador te
pregunta unas cuantas cosas, y deja el sistema en el disco de la máquina. Desde entonces el disco de instalación no hace falta.

## Consigue el disco de instalación

Descarga Ubuntu Server de su página, [ubuntu.com/download/server](https://ubuntu.com/download/server), al ordenador donde tienes el navegador. El archivo de
este capítulo es `ubuntu-26.04-live-server-amd64.iso`, de 2.7 GiB. Otra versión también sirve, y sus preguntas pueden venir en otro orden.

`amd64` es lo que usan casi todos los PC y servidores, también los que tienen un procesador Intel.

## Crea la máquina

Pulsa **New machine…** (máquina nueva). Mientras no haya discos de instalación en el nodo, te ofrece tomar uno de tu ordenador.

![El diálogo New machine: el disco de instalación, un nombre, el sistema, y cuánto procesador, memoria y disco](../img/02-new.png)

1. Pulsa **Choose…** (elegir) y escoge el archivo, o suéltalo sobre el diálogo. Empieza a subir al nodo enseguida.
2. Oxhive ve "ubuntu" en el nombre del archivo, elige **Ubuntu Server** en **System** (sistema), y rellena el resto: un nombre y lo que va bien con ese sistema.
3. Cambia **Name** (nombre) a `web`. El nombre es para ti, y lo puedes cambiar después.
4. Deja **Processor** (procesador) en 2 núcleos y **Memory** (memoria) en 3 GiB.
5. Pon 20 GiB en **Disk** (disco).
6. Pulsa **Create and start** (crear y arrancar). No tienes que esperar a que termine la subida: el botón lo hace, y la máquina se crea cuando el disco de
   instalación ha llegado.

No todo lo que das se le quita al nodo. El disco crece a medida que la máquina escribe en él, así que uno vacío no ocupa casi nada. Los procesadores se reparten
entre todas las máquinas. La memoria es lo que hay que contar: lo que usa esta máquina no está para las demás.

Si una cifra no cabe, el diálogo lo dice debajo de ella antes de que aceptes. En el nodo de estas imágenes dijo esto de un disco de 32 GiB:

```text
Only 26.3 GiB are free where the disk goes. It takes up space as it is written to, and the machine is paused if none is left.
```

Dice que solo hay 26.3 GiB libres donde va el disco, que ocupa espacio a medida que se escribe en él, y que la máquina se pausa si no queda ninguno. Es un
aviso, y puedes seguir. Aquí es una buena razón para pedir 20.

## Su página

Cuando se crea, se abre su página. La pantalla del centro es la que mostraría un monitor.

![La página de la máquina mientras arranca: su pantalla, y a la derecha su hardware, con el disco de instalación en el lector](../img/02-boot.png)

A la derecha está lo que le diste. **Boots from** (arranca desde) dice que primero va su disco, y después el de instalación. El suyo todavía está vacío, así
que esta vez ha arrancado desde el de instalación. Cuando el disco tenga un sistema, será el disco el que arranque, sin cambiar nada.

Debajo de la pantalla ves cuánto usa. **Guest** (invitado, el sistema de dentro) dice "Not answering" (no responde), y por ahora es correcto. Cambiará al final
del capítulo.

## Instala el sistema

Haz clic en la pantalla. Desde ese momento, lo que escribes va a la máquina, y la línea de debajo de la pantalla lo dice.

> **Conviene saber.** Este instalador no tiene ratón. Las flechas y `Tab` mueven, la barra espaciadora marca una casilla, y `Enter` acepta.

La primera pantalla, después de uno o dos minutos, pide un idioma.

![La primera pregunta del instalador, con la lista de idiomas](../img/02-language.png)

Estas son las preguntas, y qué responder esta vez:

| Pregunta | Respuesta |
|---|---|
| Idioma | El tuyo. El resto de esta tabla tiene las palabras en inglés |
| Installer update available (hay una actualización del instalador) | **Continue without updating** (continuar sin actualizar). Solo aparece si hay uno más nuevo |
| Keyboard configuration (teclado) | La distribución del teclado que tienes delante. **Done** (hecho) |
| Type of installation (tipo de instalación) | **Ubuntu Server**, que ya está elegido. **Done** |
| Network configuration (red) | Ha encontrado una tarjeta y ha recibido una dirección, `10.0.2.15`. **Done** |
| Proxy configuration (proxy) | Déjalo vacío. **Done** |
| Ubuntu archive mirror (servidor de paquetes de Ubuntu) | Espera hasta que diga "This mirror location passed tests" (este servidor pasó las pruebas). **Done**. Si dice "Mirror check still running" (la comprobación sigue en curso), **Cancel** (cancelar) y espera un poco más |
| Guided storage configuration (almacenamiento guiado) | **Use an entire disk** (usar un disco entero), ya elegido. Baja hasta **Done** con `Tab` |
| Storage configuration (almacenamiento) | Un resumen. **Done**, y después **Continue** (continuar) |
| Profile configuration (perfil) | Tu nombre, `web` como nombre del servidor, un usuario y una contraseña |
| Upgrade to Ubuntu Pro (pasar a Ubuntu Pro) | **Skip for now** (saltar por ahora). **Continue** |
| SSH configuration (SSH) | Marca **Install OpenSSH server** (instalar el servidor OpenSSH) con la barra espaciadora. **Done** |
| Featured server snaps (programas destacados) | Ninguno. **Done** |

Dos de ellas merecen un comentario.

![La pregunta del almacenamiento. El único disco que ve es /dev/vda, de 20 GiB](../img/02-disk.png)

La pregunta del almacenamiento ofrece usar un disco entero, y después avisa de que perderás lo que haya en él. En un ordenador real es el momento de parar y
leer. Aquí el disco es `/dev/vda`, de 20 GiB: el que acabas de crear. El instalador no puede ver las unidades del nodo, ni las de otras máquinas.

La otra es SSH. Es la manera de entrar en un servidor desde otro ordenador con una terminal. Sin esa marca solo tendrías la pantalla.

Ahora copia e instala. Si sales de la página, la máquina sigue: no necesita tu navegador. El título de la pantalla dice por dónde va: "Installing system"
(instalando el sistema), después "Updating system" (actualizando el sistema) mientras descarga las actualizaciones de seguridad, y al final "Installation
complete!" (instalación terminada). Las actualizaciones pueden tardar más que todo lo demás.

Cuando haya terminado, baja hasta **Reboot Now** (reiniciar ahora) con `Tab` y pulsa `Enter`.

## Saca el disco de instalación

El instalador todavía no reinicia. Se para en una pantalla negra con una línea, que pide quitar el disco de instalación y pulsar `Enter`:

```text
Please remove the installation medium, then press ENTER:
```

A la derecha, en **Hardware**, pulsa **Change or eject…** (cambiar o expulsar), elige **No disc** (sin disco) y **Save** (guardar). Cuando **Disc in the drive**
(disco en el lector) diga "None" (ninguno), haz clic en la pantalla y pulsa `Enter`. La máquina se reinicia, ahora desde su disco. Si un sistema todavía está
usando su disco de instalación, Oxhive lo dice y ofrece sacarlo de todos modos.

## Inicia sesión

Empieza con una pantalla negra, que en un nodo ocupado puede durar unos minutos. Después pasan muchas líneas. Las últimas son las claves nuevas de SSH, con
pequeños dibujos, y salen después de la pregunta que buscas. Cuando la pantalla esté quieta, pulsa `Enter` y vuelve a preguntar:

```text
web login:
```

Escribe tu usuario, `Enter`, y la contraseña. No muestra nada mientras la escribes, ni siquiera puntos. En Linux es así.

Estás dentro. Pregúntale quién es:

```sh
hostname
ip -brief address
```

## Deja que la máquina y Oxhive hablen

Oxhive ve una máquina desde fuera: cuánto procesador usa, qué escribe. Lo que pasa dentro no lo sabe, y por eso **Guest** dice "Not answering". Un pequeño
programa dentro de la máquina, el **agente invitado** (guest agent), se lo cuenta.

```sh
sudo apt update
sudo apt install qemu-guest-agent
```

`sudo` pide tu contraseña, y `apt` pregunta si continúa: `Enter`. Antes de que haya terminado, **Guest** cambia solo. Tiene el sistema, su nombre y su
dirección. No es solo para mirarlo: con el agente, una copia de seguridad de una máquina encendida puede tener sus archivos [en reposo](30-backups.md), y no
como después de un corte de luz.

## Entra por la red

`10.0.2.15` es una dirección que solo existe entre esta máquina y su nodo. La máquina sale a Internet a través del nodo, como los aparatos de una casa salen a
través de su router. Esto se llama **NAT**, y es lo que tiene una máquina nueva. Desde fuera nadie puede empezar una conversación con ella, hasta que publicas
un puerto.

Un **puerto** es el número de una puerta. SSH escucha en la puerta 22. **Published ports** (puertos publicados) une una puerta del nodo con una de la máquina.

1. En **Hardware**, pulsa **Edit…** (editar).
2. En **Network** (red), escribe `2222:22` en **Published ports**: primero el puerto del nodo, después el de la máquina.
3. Debajo, el diálogo dice "From its next start" (desde su próximo arranque), y por qué: una máquina en marcha está confinada, y solo puede publicar los puertos
   con los que arrancó. Pulsa **Save**.
4. Encima de la pantalla dice ahora "From its next start: other published ports in network card 1." (desde su próximo arranque: otros puertos publicados en la
   tarjeta de red 1). Pulsa **Restart now…** (reiniciar ahora), y confírmalo.

Cuando haya vuelto a arrancar, **Network** dice "Port 2222 to 22 in the machine" (puerto 2222 al 22 de la máquina).

Ahora, en una terminal del nodo, que abres en su propia pantalla o [por SSH](01-install.md#una-terminal-en-el-nodo):

```sh
ssh -p 2222 ana@127.0.0.1
```

La primera vez pregunta si te fías de ese ordenador. Responde `yes` (sí), y da la contraseña.

> **Cuidado.** Un puerto de una máquina se publica solo para el propio nodo. Desde otro ordenador, `ssh -p 2222` a la dirección del nodo no responde, y es así a
> propósito. Si otros tienen que llegar a una máquina, ponla en una [red](40-network-ideas.md).

## Apágala

Arriba, pulsa **Shut down** (apagar). Es como tocar el botón de encendido de un ordenador: el sistema cierra sus archivos y se apaga. El lugar de la pantalla
dice entonces quién lo pidió y cuándo.

**Force stop…** (forzar la parada), en los tres puntos, es tirar del enchufe. Es para un sistema que ya no responde.

Puedes dejar ahí esta máquina. Apagada, solo ocupa el espacio de su disco, y los capítulos siguientes la usan.

## Todos los campos de New machine

| Campo | Qué es |
|---|---|
| **Node** (nodo) | Dónde se crea. Solo si la página muestra varios |
| **Install from** (instalar desde) | Un disco de instalación del nodo, una [plantilla](11-templates-and-cloud-init.md), un disco de instalación de tu ordenador, una máquina [de otra plataforma](16-import.md), o nada por ahora |
| **File** (archivo) | El disco de instalación que se sube. Se queda en **Images** (imágenes) para la próxima máquina |
| **Name** | Letras, cifras, punto, guion o guion bajo, hasta 63 |
| **Project** (proyecto) | De quién es la máquina. Solo si tu usuario [crea máquinas en proyectos](51-projects.md) |
| **Made for** (hecho para) | El procesador para el que es el disco de instalación, PC o ARM. Solo cuando no se sabe y hay que preguntarlo |
| **System** (sistema) | Qué vas a instalar. Escribe una parte de su nombre, como `deb`, y elígelo en la lista. Cambia el tamaño propuesto y lo que hay en **More settings** (más ajustes). Si el nombre del disco de instalación no lo dice, te pide que lo elijas |
| **Processor** | Núcleos, de 1 a 128 |
| **Memory** | GiB. Vale una parte: 0.5 es medio GiB |
| **Disk** | GiB, hasta 16384. Puede [crecer después](20-storage-ideas.md) |
| **Start it when it is created** (arrancarla al crearla) | Sin la marca solo se crea |

Lo que propone **System**, para algunos de ellos:

| Sistema | Núcleos | Memoria | Disco | Además |
|---|---|---|---|---|
| **Debian, without a desktop** (Debian sin escritorio) | 2 | 2 GiB | 32 GiB | El disco, la tarjeta de red y la pantalla más rápidos |
| **Ubuntu Desktop** | 2 | 4 GiB | 32 GiB | Sonido. Con menos memoria su instalador se queda a medias |
| **Windows 11** | 4 | 8 GiB | 80 GiB | Secure Boot, TPM y sonido. Su instalador rechaza menos |
| **Windows Server 2025** | 4 | 8 GiB | 80 GiB | Secure Boot |
| **Debian 12 and older, 32 bits** (Debian 12 y anteriores, de 32 bits) | 2 | 2 GiB | 32 GiB | BIOS antigua |
| **FreeDOS** | 1 | 0.125 GiB | 2 GiB | Un disco, una tarjeta de red y un ratón que conoce |
| **Another, or not known** (otro, o no se sabe) | 1 | 1 GiB | 16 GiB | BIOS antigua, un disco SATA y una tarjeta de red de Intel, que conoce casi cualquier sistema |

Hay más de sesenta, con sus [cifras y de dónde salen](../../SYSTEMS.md), en inglés. Puedes cambiar todos los valores. Si lo haces, debajo aparece **Back to what is recommended** (volver a lo recomendado).

Nunca propone más núcleos de los que tiene el nodo, ni más de la mitad de su memoria. Windows tiene [un capítulo propio](15-windows.md).

### More settings

La línea junto a **More settings** (más ajustes) dice cuáles son ahora. Para un Linux habitual no hay nada que tocar.

<details><summary>Todos los campos</summary>

![More settings, abierto: cómo se conecta el disco, cómo arranca y qué pantalla tiene](../img/02-more.png)

| Campo | Qué es | Cuándo cambiarlo |
|---|---|---|
| **Connected as** (conectado como) | **VirtIO, fastest** (el más rápido), hecho para máquinas virtuales, o **SATA, most compatible** (el más compatible), como una unidad real | SATA si el instalador no ve ningún disco |
| **Location** (ubicación) | En qué unidad del nodo está el disco. Solo si hay [varias](21-locations.md) | |
| **Boot first from** (arrancar primero desde) | **Disk** (disco) o **Installation disc** (disco de instalación) | El disco de instalación, para arrancar desde él cuando el disco ya tiene un sistema |
| **Firmware** | **UEFI**, el actual, o **Legacy BIOS** (BIOS antigua) | BIOS, para sistemas antiguos. Decídelo antes de instalar: el sistema se prepara para uno de los dos |
| **Secure Boot** (arranque seguro) | Solo arrancan sistemas firmados | Cuando el sistema lo pide, como Windows 11 |
| **TPM 2.0** | Un chip que guarda claves | Lo mismo |
| **Video card** (tarjeta de vídeo) | **VirtIO**, que sigue el tamaño de la ventana; **Standard** (normal); o **Cirrus** | Standard, si la pantalla se queda negra |
| **Pointer** (puntero) | **Exact position** (posición exacta), o **Mouse, for systems without USB** (ratón, para sistemas sin USB) | Mouse, si un sistema muy antiguo no le hace caso |
| **Clipboard and size** (portapapeles y tamaño) | Si puedes copiar y pegar con una máquina que tiene escritorio | Desactivado, si no debe pasar nada entre los dos |
| **Sound card** (tarjeta de sonido) | **None** (ninguna), o una que se oye en la página | Para una máquina con escritorio |
| **Card** (tarjeta) | Cuál ve el sistema: [los modelos](10-machines.md#tarjetas-de-red) | Si el sistema no encuentra ninguna tarjeta de red |
| **Connection** (conexión) | Cómo llega la tarjeta al resto: **NAT**, una **Network** (red) o un **Bridge** (puente) | Mira [redes](40-network-ideas.md) |
| **Published ports** | Con NAT, parejas como `2222:22, 8000:80` | |
| **Add card** (añadir tarjeta), **Remove** (quitar) | Hasta 8 tarjetas, o ninguna | |
| **Start** (arranque) | **By hand** (a mano), o **Together with the node** (junto con el nodo) | En servidores, junto con el nodo |
| **Order** (orden), **Then wait** (después esperar) | Cuál arranca antes, y cuántos segundos hasta la siguiente | Si una necesita a otra: primero la base de datos, después la web |
| **Tags** (etiquetas) | Palabras para agrupar y encontrar máquinas, separadas por comas | Cuando hay muchas |

</details>

## Cuando algo no va bien

| Qué ves | Qué hacer |
|---|---|
| "… is not an ISO file" (… no es un archivo ISO) | El archivo tiene que terminar en `.iso`. Un disco de otra plataforma, como `.vmdk` o `.qcow2`, se trae de [otra manera](16-import.md) |
| "Choose the file of the disc first" (elige antes el archivo del disco) | Pediste un disco de instalación de tu ordenador y no lo has elegido |
| "…: the upload was interrupted" (la subida se interrumpió) | Se cortó la conexión. Vuelve a elegir el archivo |
| "Only … of memory are free now." (ahora solo hay … de memoria libres) | Es un aviso. Si no hay bastante cuando arranque, apaga otra o da menos a esta |
| "The node has … of memory: with more than that it will not start." (el nodo tiene … de memoria: con más que eso no arrancará) | Pide menos |
| "Host port 2222 is in use" (el puerto 2222 del nodo está en uso) | Otra máquina u otro programa del nodo tiene ese puerto. Elige otro número |
| El instalador vuelve a salir después de instalar | Arrancó otra vez desde el disco de instalación. Sácalo, y mira que **Boot first from** diga **Disk** |
| El instalador no ve ningún disco | Apaga la máquina. En **Disks** (discos), abre el menú del disco, elige **Change to SATA…** (cambiar a SATA), y vuelve a arrancarla |
| **Guest** dice "Not answering" con el agente instalado | Mira dentro si está en marcha: `systemctl status qemu-guest-agent`. Si la página dice que la máquina se arrancó sin la conexión para él, reiníciala desde la página y no desde dentro |
| "It stopped by itself" (se paró sola) | Se apagó desde dentro, o falló. [Encontrar un fallo](80-find-a-fault.md) dice dónde mirar |

## Pruébalo

**1.** Crea otra máquina con el mismo disco de instalación. ¿Tienes que volver a esperar a que suba?

<details><summary>Respuesta</summary>

No. El disco de instalación ya está en el nodo, e **Install from** lo ofrece por su nombre.

</details>

**2.** La máquina tendrá una web en el puerto 80, y quieres verla desde el nodo en el puerto 8000. ¿Qué escribes, y dónde?

<details><summary>Respuesta</summary>

`2222:22, 8000:80` en **Published ports**. Después, en el nodo, `curl http://127.0.0.1:8000`, después de `apt update && apt install curl`. Hasta que dentro haya un programa que escuche en el puerto 80, no
responde nada útil.

</details>

**3.** Alguien de tu equipo prueba `ssh -p 2222 ana@192.0.2.10`, donde 192.0.2.10 es tu nodo, y no puede entrar. Tú sí, desde el nodo. ¿Qué está mal?

<details><summary>Respuesta</summary>

Nada. Un puerto publicado de una máquina es solo para el propio nodo. Si esa persona tiene que entrar, la máquina necesita una [red](40-network-ideas.md).

</details>

## Para saber más

- [La página](03-the-page.md), el capítulo siguiente.
- [Plantillas y copias](11-templates-and-cloud-init.md): cómo no volver a responder nunca al instalador.
- [La API](../../API.md), para quien quiera hacer esto con un programa. En inglés.
