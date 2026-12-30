<!-- made from 0a6f35c2, text 72492f325b4d -->
# Máquinas

[English](../10-machines.md)

Al final de este capítulo entenderás cada parte de una máquina, sabrás elegir cada una con un motivo, y encender y apagar una máquina sin perder nada. Necesitas
un nodo y, si puede ser, la máquina que creaste en [La primera máquina](02-first-machine.md).

La vida de una máquina, sus ajustes, el agente y **Release unused space** (liberar el espacio sin usar) se probaron con un Ubuntu 24.04. También una unidad
llena, una unidad que da errores, y cambiar el firmware, Secure Boot y el TPM. El arranque automático se probó cortando la corriente de un servidor virtual.

## De qué está hecha una máquina

Una máquina es una lista de ajustes y unos discos. Con esa lista el nodo construye un ordenador cada vez que la arrancas. El sistema de dentro cree que sus
piezas son reales.

![Una máquina tiene procesador, firmware, discos, redes, una pantalla, un lector de CD, una consola de texto y una línea para su agente](img/10-parts.svg)

Dos de estas piezas no están en un ordenador real:

- La **consola de texto** (text console) muestra los mensajes del sistema como texto. [La pantalla y el teclado](14-screen-and-keyboard.md) la explica.
- La línea del **agente invitado** (guest agent) permite que el nodo y el sistema de dentro se hablen. Se explica [más abajo](#el-agente-invitado).

Una máquina tiene un **nombre**, que puedes cambiar, y un **número**, que se queda con ella. La primera máquina de un nodo es la 100, y cada una nueva toma el
más bajo que esté libre.

> **Cuidado.** Cuando se borra una máquina, su número vuelve a estar libre. Si escribes programas, no uses solo el número para saber qué máquina es.

## La vida de una máquina

![Start y Shut down van entre apagada y en marcha, Pause y Resume entre en marcha y en pausa, Suspend y Resume entre en marcha y suspendida, Force stop corta](img/10-life.svg)

| Botón | Qué hace | Qué se pierde |
|---|---|---|
| **Start** (arrancar) | El nodo construye la máquina y su firmware busca un sistema | Nada |
| **Shut down** (apagar) | Pide al sistema que cierre sus programas y termine. Espera 60 segundos | Nada |
| **Restart** (reiniciar) | Lo mismo, hasta 120 segundos, y después la arranca desde aquí con los ajustes que estaban esperando | Nada |
| **Pause** (pausar) | Sus procesadores se detienen. Su memoria se queda en el nodo, en uso | Nada, pero los clientes de la máquina dejan de recibir respuestas |
| **Resume** (reanudar) | Sigue donde estaba. Con el agente invitado, se pone en hora su reloj | Nada |
| **Suspend…** (suspender) | Su memoria se escribe en la unidad del nodo, y se apaga. **Resume** la continúa desde ahí, también después de reiniciar el nodo | Nada, pero lo más probable es que sus conexiones se hayan cerrado |
| **Reset…** (reinicio forzado) | Es el botón de un ordenador real. El sistema no sabe que viene | Lo que no estaba escrito en el disco |
| **Force stop…** (forzar la parada) | Es tirar del enchufe | Lo que no estaba escrito en el disco |

Los primeros son para todos los días. Los dos últimos son para un sistema que ya no responde.

**Pause** no libera nada de memoria. Para devolver memoria al nodo, apaga la máquina, o [suspéndela](25-suspend-and-memory.md) si quieres encontrarla como
estaba.

### Por qué una máquina no se apaga

**Shut down** es una pregunta, no una orden. Si el agente invitado responde, Oxhive se lo pide a él. Si no, pulsa el botón de encendido de la máquina. Un
sistema puede no hacer caso de ese botón: un instalador no lo hace, y tampoco un escritorio que muestra una pregunta a nadie.

Después de 60 segundos la tarea termina con **The guest did not shut down within 60 s; you can force it to stop** (el sistema invitado no se apagó en 60 s;
puedes forzar la parada). La máquina sigue en marcha. Mira primero su pantalla: quizá está instalando actualizaciones. Si de verdad está atascada, usa **Force
stop…**.

### Reiniciar desde aquí o desde dentro

No son lo mismo. Cuando el sistema se reinicia solo, el ordenador que construyó el nodo sigue siendo el mismo. Con **Restart** en la página, el nodo lo
construye otra vez. Los cambios que esperan al próximo arranque necesitan lo segundo.

## Crea una, con un motivo para cada elección

En este ejemplo, Ana necesita una máquina para la página web de una tienda pequeña.

Pulsa **New machine…** (máquina nueva). El diálogo tiene unos pocos campos, y el resto está en **More settings** (más ajustes). La línea junto a **More
settings** dice siempre qué está elegido ahí.

1. **Install from** (instalar desde). Elige un disco de instalación que esté en el nodo, una plantilla, o **A disc on this computer…** (un disco de este
   ordenador) para subir uno ahora. Si eliges una plantilla, los demás campos no hacen falta: mira [Plantillas](11-templates-and-cloud-init.md).
2. **Name** (nombre). Letras, cifras, punto, guion y guion bajo, hasta 63. Ana escribe `web`.
3. **System** (sistema). Es la elección que más decide. Propone el tamaño, el disco, el firmware y la pantalla que van bien con ese sistema. Míralo aunque la
   página lo haya adivinado por el nombre del disco de instalación.
4. **Processor** (procesador) y **Memory** (memoria). Empieza con poco: 2 núcleos y 2 GiB bastan para una web pequeña. [Después](12-change-while-running.md)
   puedes darle más sin apagarla.
5. **Disk** (disco). Su tamaño es un límite, no lo que ocupa. Un disco de 32 GiB con un sistema de 3 GiB ocupa unos 3 GiB de la unidad.
6. **Start it when it is created** (arrancarla al crearla), y **Create and start** (crear y arrancar).

Sabes que salió bien cuando se abre la página de la máquina, su estado es **Running** (en marcha) y su pantalla muestra el instalador.

> **Cuidado.** El espacio de un disco no está reservado. Si las máquinas llenan la unidad, las que necesitan escribir quedan en pausa. No se pierde nada de lo
> que tienen, pero siguen en pausa hasta que hagas algo de sitio y pulses **Resume**.

### Linux para ARM

En un nodo con procesador de Intel o AMD, **Install from** tiene además **Linux for ARM, made by Oxhive…** (Linux para ARM, hecho por Oxhive). Es Debian 13 o Ubuntu 24.04 con sus programas para ARM. El
kernel, los discos y la red son del tipo del nodo, y solo se traducen los programas. Tú eliges su usuario y una contraseña o una clave SSH, y el primer arranque hace el sistema él solo: tarda unos
minutos, necesita salida a Internet y su consola dice cómo va.

Deja activada **With C and C++ compilers of the kind of this node** (con compiladores de C y C++ del tipo de este nodo) si vas a compilar para ARM. Es lo que más se nota. Con un disco de instalación para ARM se
traduce todo, también los discos: esa manera es para sistemas que no son Linux, y para quien necesita el kernel para ARM. [Lo rápida que es cada una, y qué no funciona](../../ARM.md), en inglés.

> **Cuidado.** No pongas algo de lo que no te fías en una máquina que se traduce. Lo son la de un disco de instalación para otro procesador que el del nodo, y cualquier
> máquina de un nodo sin KVM. Quienes hacen QEMU [no garantizan](https://www.qemu.org/docs/master/system/security.html) que un sistema se quede dentro cuando funciona así. El confinamiento de
> Oxhive sigue sujetando el programa de la máquina, pero es una pared menos. **Linux for ARM, made by Oxhive** no es una de ellas si el nodo tiene KVM: solo se traducen sus programas, dentro de la máquina.

### Qué recibe cada sistema

**System** es una lista de más de sesenta, en grupos. Escribe una parte de un nombre, como `2022` o `free`, y elige con las flechas y `Enter`, o con el ratón. Si el nombre del disco de instalación dice
cuál es, ya está elegido. Estos son algunos:

| Sistema | Núcleos | Memoria | Disco | Firmware | Tarjeta de vídeo | Tarjeta de red |
|---|---|---|---|---|---|---|
| **Debian, without a desktop** (Debian sin escritorio) | 2 | 2 GiB | 32 GiB, VirtIO | UEFI | VirtIO | VirtIO |
| **FreeBSD** | 2 | 2 GiB | 32 GiB, VirtIO | UEFI | VirtIO. Standard (normal) con Legacy BIOS (BIOS antigua) | VirtIO |
| **Windows 11** | 4 | 8 GiB | 80 GiB, SATA | UEFI, con Secure Boot y TPM | Standard | Intel e1000e |
| **Windows Server 2025** | 4 | 8 GiB | 80 GiB, SATA | UEFI, con Secure Boot | Standard | Intel e1000e |
| **Windows 7** | 2 | 4 GiB | 64 GiB, SATA | Legacy BIOS | Standard | Intel e1000 |
| **Debian 12 and older, 32 bits** (Debian 12 y anteriores, de 32 bits) | 2 | 2 GiB | 32 GiB, VirtIO | Legacy BIOS | VirtIO | VirtIO |
| **Another, or not known** (otro, o no se sabe) | 1 | 1 GiB | 16 GiB, SATA | Legacy BIOS | Standard | Intel e1000 |

[La tabla entera](../../SYSTEMS.md), en inglés, dice también de dónde sale cada valor y qué sistemas hemos probado. Cuando no hemos probado uno, el diálogo lo dice.

Son propuestas. En un nodo pequeño, el diálogo propone menos. Lo que cambias se queda, y **Back to what is recommended** (volver a lo recomendado) lo deshace.

**Para una máquina que ya existe**, **Edit…** (editar) tiene la misma lista en **System**, y **Use what is recommended for it** (usar lo recomendado) rellena el formulario. Deja el disco y el firmware como están, porque
con otros el sistema puede no arrancar. No cambia nada hasta que pulsas **Save** (guardar). Si una máquina está lejos de lo que su sistema necesita, una línea en su página lo dice: **See what would change…** (ver qué cambiaría) lo enseña antes de hacer nada, y
**It is fine so** (está bien así) quita la línea.

### Sistemas de 32 bits

Funcionan en un Oxhive de 64 bits, y tan rápido como los demás. Cuatro cosas son distintas:

- Arrancan con **Legacy BIOS**, porque la UEFI de una máquina es de 64 bits. Si el disco de instalación o su nombre dicen que es de 32, el diálogo la elige y dice por qué.
- La mayoría no puede usar mucha memoria. Por encima de 2,5 GiB una parte se puede perder, y el diálogo lo dice.
- Su memoria cambia al arrancar, y no mientras funcionan. Sus sistemas no tienen controlador para eso.
- Elige en la lista el que dice **32 bits**, como **Windows 10, 32 bits**.

Si tu disco de instalación tiene también una versión de 64 bits, esa es mejor: es la que sigue recibiendo correcciones.

## Las partes, una a una

### Procesador

Das **núcleos** (cores). Cada uno es un hilo de trabajo para el procesador del nodo. Un nodo de 8 núcleos puede tener máquinas que sumen 30, porque casi nunca
están ocupadas al mismo tiempo. Cuando lo están, los comparten. [Prioridades, garantías y límites](13-priorities-and-limits.md) dice quién va primero.

No des a una máquina más núcleos de los que tiene el nodo: tendrían que esperarse unos a otros. El diálogo dice cuántos hay, junto a **Processor**, y no te lo
impide.

#### Clase de procesador

Los servidores de años distintos tienen procesadores que no saben hacer lo mismo. Un programa lo mira una vez, cuando arranca, así que una máquina encendida solo se puede mover a un nodo cuyo procesador sepa todo lo que la máquina ha visto.

Por eso una máquina nueva tiene **The best that all the nodes have** (lo mejor que tienen todos los nodos). No hace falta que sepas cuál es: Oxhive pregunta a cada nodo, y debajo de la elección dice con palabras corrientes de qué prescinde la máquina, y qué nodo frena a los demás. Se vuelve a calcular cada vez que se enciende la máquina. Con un solo nodo, es la de su propio procesador.

| Elige | Cuándo |
|---|---|
| **The best that all the nodes have** | Casi siempre |
| **All that this node has** (todo lo que tiene este nodo) | La máquina calcula mucho, usa algo que la primera opción deja fuera, y no tiene que moverse encendida. También la tienen las máquinas de antes de que esto se pudiera elegir |
| Una de la lista | Windows debe encontrar siempre la misma, aunque cambien los nodos. No arranca en un nodo que no pueda darla |

Un cambio cuenta desde la siguiente vez que la máquina se apaga y se enciende. No basta con reiniciar su sistema.

> **Cuidado.** Windows nota que el procesador es otro. Puede pedir que se active de nuevo, y si su disco está cifrado con BitLocker puede pedir la clave de recuperación. Tenla a mano antes de cambiar esto.

### Memoria

La memoria se reparte de otra manera. Lo que usa una máquina no está para las demás. Suma la memoria de las máquinas que están en marcha a la vez, deja algo
para el nodo, y compra para esa cifra.

### Firmware

El **firmware** es el primer programa que se ejecuta. Busca un sistema en el disco, o en el disco de instalación, y lo arranca.

- **UEFI** es el de los ordenadores de hoy. Elígelo si no tienes un motivo para lo contrario.
- **Legacy BIOS** (BIOS antigua) es para sistemas de antes de 2010, más o menos, y para discos que vienen de un ordenador antiguo.

Un disco que se instaló con uno no suele arrancar con el otro. Si una máquina importada no encuentra ningún sistema, cambia el firmware antes que nada.

Con UEFI hay dos protecciones. **Secure Boot** (arranque seguro) solo arranca sistemas con una firma conocida. **TPM 2.0** es una pequeña caja fuerte para
claves, y Windows 11 lo pide. Después del primer arranque no se cambian en los ajustes sino en **Firmware security…** (seguridad del firmware), en el menú de la
máquina, porque cambiarlos tiene consecuencias: Secure Boot olvida el orden de arranque, y un disco cifrado puede pedir su clave de recuperación.

Una máquina nueva confía en los certificados de Microsoft de 2011 y en los de 2023, que los sustituyen. Una hecha en otro sitio, o restaurada de una copia antigua, puede
confiar solo en los de 2011, que caducaron en 2026. Sigue arrancando, pero un disco o una actualización firmados desde entonces quizá no. Su página lo dice, y **Certificates of 2023** (certificados de 2023), en
**Firmware security…**, los añade. Oxhive nunca lo hace por su cuenta: con BitLocker, suspéndelo antes desde dentro, o ten a mano la clave de recuperación.

### Discos

Una máquina puede tener hasta 5. **Connected as** (conectado como) dice qué parece el disco desde dentro:

- **VirtIO** está hecho para máquinas virtuales y es el más rápido. Linux y BSD lo conocen. Los discos de este tipo se pueden [añadir y
  sacar](12-change-while-running.md) con la máquina en marcha.
- **SATA** es lo que tenían los ordenadores reales. Todos los sistemas lo conocen, también el instalador de Windows.

**Location** (ubicación) dice [dónde](21-locations.md) se guarda el archivo. Aparece cuando hay más de un lugar.

Un disco para el sistema y otro para los datos es una buena costumbre. El segundo puede crecer, moverse o irse a otra máquina por su cuenta.

### Tarjetas de red

Una máquina puede tener hasta 8. Cada una está conectada a una cosa:

| **Connection** (conexión) | Qué da | Cuándo |
|---|---|---|
| **NAT** | La máquina llega a Internet. Nadie llega a la máquina, salvo por un puerto que publiques | Para instalar y para probar |
| **Network** (red) | Una red de Oxhive, con sus direcciones y sus reglas | Máquinas que trabajan juntas. [Redes de un nodo](41-networks-of-a-node.md) |
| **Bridge** (puente) | La red de tu oficina o de tu casa, como un ordenador más | Antes hay que crearlo en el sistema del nodo |

**Network** y **Bridge** solo están en la lista si el nodo los tiene.

Con NAT, un puerto publicado abre una entrada. En la página de la máquina, **Open a port…** (abrir un puerto) pide el puerto de la máquina y propone uno del nodo. Lo mismo está en sus ajustes, en **Published ports** (puertos publicados), donde `2222:22` significa que el puerto 2222 del nodo lleva al puerto 22 de la máquina. Ese puerto
solo escucha dentro del propio nodo, en `127.0.0.1`. Desde el nodo:

```sh
ssh -p 2222 ana@127.0.0.1
```

**Card** (tarjeta) dice cuál ve el sistema. Los nombres son los de Proxmox VE y VMware:

| **Card** | Para |
|---|---|
| **VirtIO, the fastest** (la más rápida) | Linux y BSD. Windows, después de instalar su [controlador](15-windows.md) |
| **Intel e1000e (82574L)** | Windows 8, Windows Server 2012 y posteriores, hasta que tengan los controladores de VirtIO |
| **Intel e1000 (82540EM, PRO/1000)** | Windows Vista y 7, Windows Server 2003 a 2008 R2, y un Linux antiguo |
| **Realtek RTL8139** | Windows de 2000 a XP, DOS y otros sistemas antiguos. 100 Mbit por segundo |
| **VMware vmxnet3** | Una máquina que viene de VMware y tiene su controlador |

El sistema que elegiste ya lo ha decidido. Cámbiala solo si el sistema no encuentra ninguna tarjeta. Todas menos VirtIO son más lentas, y solo se añaden, se cambian o se quitan con la máquina apagada.
Para el sistema, otro modelo es otra tarjeta, así que puede que haya que volver a escribir dentro una dirección fija. [En qué se diferencian](../../NETWORKS.md#the-card-that-a-machine-sees), en inglés, también en seguridad.

Cada tarjeta tiene una dirección propia, como `56:6f:1c:0a:42:65`. Se ve en **Hardware** y no cambia cuando se reinicia la máquina.

Si una máquina hecha con una versión anterior comparte su dirección con otra de otro nodo, la página dice **have the same hardware address** (tienen la misma dirección física). Si los puentes de las dos llegan a la misma red, dale otra dirección a una de ellas:

**Hardware address (MAC)** (dirección física) le da otra a una tarjeta: la de un servidor antiguo, cuando una licencia o una reserva de tu servidor DHCP depende de ella. Solo ve el campo quien administra todo el nodo.

1. Con la máquina apagada, abre **Edit…** (editar) y escríbela en la tarjeta, como `00:50:56:12:34:56`. Si la máquina está encendida, el cambio espera a su próximo arranque.
2. Guarda y arranca la máquina.
3. Mira dentro si tiene red. El sistema puede tomarla por otra tarjeta y perder lo que tenía puesto para la anterior, como una dirección fija. Entonces escríbela otra vez allí. A una máquina hecha con [cloud-init](11-templates-and-cloud-init.md) se le dice sola.

Para deshacerlo, elige **Use the one that Oxhive gives** (usar la que da Oxhive). Una copia de la máquina siempre recibe otra dirección, y una copia de seguridad conserva la que había.

Se rechaza si esa dirección la tiene otra máquina o contenedor del nodo, el propio nodo, o una máquina de otro nodo en la misma [red entre nodos](42-networks-between-nodes.md). Lo que está fuera de Oxhive no se sabe: dos equipos con la misma dirección en una red se cortan el uno al otro. Los grupos de una red entre nodos se guían por
esta dirección, así que una tarjeta que la cambia sale de sus grupos, y hay que volver a ponerla en ellos.

### El disco de instalación

Una máquina tiene un lector de discos, con un archivo ISO o vacío. En **Hardware**, **Insert…** (insertar) o **Change or eject…** (cambiar o expulsar) pone
otro, también en marcha.

**Boot first from** (arrancar primero desde) dice dónde mira primero el firmware. **Disk** (disco) está bien casi siempre, también para una instalación: un
disco vacío no tiene sistema, y el firmware pasa al disco de instalación. Cuando la instalación termina, el disco tiene uno y el de instalación ya no se usa.
Elige **Installation disc** (disco de instalación) para reparar un sistema que ya está instalado, y vuelve a ponerlo como estaba después.

### Pantalla, puntero, portapapeles y sonido

[La pantalla y el teclado](14-screen-and-keyboard.md) los tiene todos.

### El sistema de dentro

A una máquina cuyo **System** es un Windows se le dice que funciona en una máquina virtual. Sirve para que el procesador de la máquina hable con
Windows de la manera que menos cuesta. [Windows](15-windows.md) tiene las cifras.

Junto a su nombre, en el menú y en la lista, cada máquina lleva la marca de su sistema: el que se eligió en **System** o, si solo dice *Another Linux* o nada, el que cuenta su agente invitado. Si no se sabe, es una pantalla.

## El agente invitado

El **agente invitado** es un pequeño programa dentro de la máquina, `qemu-guest-agent`. Nada lo necesita. Con él, Oxhive puede hacer mejor estas cosas:

| | Sin él | Con él |
|---|---|---|
| **Shut down** | El botón de encendido, al que un sistema puede no hacer caso | Una orden que el sistema entiende |
| Direcciones de la máquina | No se saben | En **Guest** (invitado) y en la lista de máquinas |
| Copias de seguridad e instantáneas | Como después de un corte de luz | Con los archivos en reposo |
| Lo llenos que están sus discos por dentro | No se sabe | En **Guest**, con un aviso antes de que uno se llene |
| Procesadores nuevos | Algunos sistemas los dejan apagados | Se activan |
| Sacar un disco | Nadie sabe si está en uso | Se rechaza mientras está en uso |
| Después de una pausa | El reloj puede ir atrasado | El reloj se pone en hora |
| **Release unused space** | No se puede hacer | Los archivos borrados devuelven su espacio a la unidad |

En Debian y Ubuntu, dentro de la máquina:

```sh
sudo apt install qemu-guest-agent
```

En Windows viene con el [disco de VirtIO](15-windows.md). Unos segundos después, el panel **Guest** de la máquina muestra el nombre de su sistema y sus
direcciones, y **Guest agent: Answering** (agente invitado: responde). En nuestro Ubuntu no hizo falta reiniciar nada.

> **Cuidado.** Con **Install the QEMU guest agent** (instalar el agente invitado de QEMU) en la configuración inicial de una imagen de nube, el sistema lo
> instala en su primer arranque. Si ese arranque se corta, o no tiene red, se vuelve a intentar en los siguientes, hasta diez. Si **Guest** sigue diciendo que
> no responde al cabo de unos minutos y un reinicio, usa la orden de arriba. Las máquinas hechas con una versión anterior solo lo intentaron una vez.

El agente responde a lo que el nodo pregunta. Quien administra el nodo ya puede leer los discos de la máquina, así que no le da nada nuevo. Lo que dice es texto
que viene de la máquina, y Oxhive solo lo muestra.

**Release unused space** está en el menú de la máquina. Cuando se borra un archivo dentro, la unidad del nodo no lo sabe. Con esto, el sistema dice qué partes
ya no se usan y el archivo del disco encoge. En la máquina de este capítulo, recién instalada en un disco de 8 GiB, la tarea terminó diciendo que el sistema
invitado liberó 5723 MiB:

```text
The guest released 5723 MiB
```

Eso es lo que el sistema declaró sin usar. Lo que el archivo devuelve de verdad puede ser mucho menos, porque la mayor parte de ese espacio nunca se había
escrito.

## Arrancar con el nodo

Cuando se enciende el nodo, sus máquinas se quedan apagadas si no dices otra cosa. En **Settings…** (ajustes), **Automatic start** (arranque automático), elige
**Together with the node** (junto con el nodo).

- **Order** (orden) dice cuál va primero: antes el más bajo. Las que tienen el mismo orden arrancan a la vez. Si una de ellas tiene espera, las que tienen un número de máquina más alto arrancan después de ella.
  Si las demás necesitan una máquina, como un router o un controlador de dominio, da a las demás un orden más alto, y a esa una espera.
- **Then wait** (después esperar) dice cuántos segundos hay que esperar después de esa, antes de la siguiente.

![Arranca la base de datos, 30 segundos después la web, y 20 segundos después el correo](img/10-automatic-start.svg)

La espera es solo tiempo. Oxhive no mira si la base de datos responde. Dale los segundos que suele necesitar, y alguno más.

Si una no consigue arrancar, las siguientes no la esperan. Se vuelve a intentar a los 10, 30 y 60 segundos, porque una unidad de red puede llegar tarde después
de un corte de luz. Mientras tanto su estado es **Waiting to start** (esperando para arrancar), y **Cancel automatic start** (cancelar el arranque automático),
en su menú, la deja apagada.

Esto pasa una vez cada vez que se enciende el nodo. Reiniciar o actualizar Oxhive nunca arranca una máquina que habías apagado.

Una máquina protegida de un clúster arranca según las reglas de la [alta disponibilidad](62-high-availability.md), y no según estas.

## Encontrarlas y ordenarlas

- Las **etiquetas** (**Tags**) son palabras, hasta 16 en cada máquina: `web`, `production`, `ana`. El filtro de la lista las encuentra. También pueden decidir
  [quién ve qué](50-people-and-roles.md).
- La **nota** (**Note**) tiene hasta 2000 caracteres para quien venga después de ti: a quién preguntar, para qué es, qué no tocar.
- Encima de la lista, **With problems** (con problemas), **On** (encendidas), **Off** (apagadas) y **Templates** (plantillas) muestran solo esas. **Filter**
  (filtrar) busca en nombres, números, etiquetas, estados, redes, direcciones y sistemas. Con varias palabras, tienen que estar todas.
- Marca varias en la lista y aparece una línea con **Start**, **Shut down**, **Force stop…** y **Tags…** para todas ellas.

## Por qué está apagada

La página de una máquina apagada no tiene imagen que mostrar. En su lugar dice por qué está apagada, hasta donde se sabe, cuándo se la vio encendida por última
vez, y cuándo se hizo su última copia de seguridad.

| Dice | Significa |
|---|---|
| **Shut down** (apagada) | Alguien lo pidió aquí. Su nombre y la hora están debajo |
| **Stopped by force** (parada a la fuerza) | Lo mismo, con **Force stop…** |
| **It stopped by itself** (se paró sola) | Nadie lo pidió aquí. Se apagó desde dentro, o falló |
| **It could not start** (no pudo arrancar) | El motivo está debajo, y en [Qué puede ir mal](#qué-puede-ir-mal) |
| **It has never been started** (nunca se ha arrancado) | Es nueva |
| **It starts by itself soon** (arrancará sola pronto) | Está en la cola del arranque automático |

## Borrarla

**Delete…** (borrar) está en el menú cuando la máquina está apagada. Borra sus discos y sus instantáneas, y no se puede deshacer. El diálogo dice cuántas copias
de seguridad buenas tiene, que se quedan. Para confirmar, escribes el nombre de la máquina.

Una plantilla con máquinas enlazadas no se borra, ni una máquina con [discos separados](12-change-while-running.md#los-discos-separados). La página lo dice antes
de que se pierda nada.

## Qué puede ir mal

**The machine is already running** (la máquina ya está en marcha), **The machine is already stopped** (la máquina ya está parada). Alguien lo hizo antes que tú,
o la página estaba anticuada. No pasó nada más.

**Host port 2222 is in use.** (El puerto 2222 del nodo está en uso.) Otra máquina, o un programa del nodo, tiene el puerto que publica esta. Elige otro número
en **Published ports**.

**ISO … does not exist.** (La ISO … no existe.) El disco de instalación de su lector se ha borrado de **Images** (imágenes). Elige otro, o **None** (ninguno).

**Another running machine has the same network address, …** (Otra máquina en marcha tiene la misma dirección de red, …) Dos máquinas salieron de la misma copia.
Apaga una, o vuelve a restaurarla con una dirección nueva.

**The settings that were waiting for this start cannot be used: …** (Los ajustes que esperaban a este arranque no se pueden usar: …) Algo cambió desde que los
escribiste, por ejemplo un disco de instalación que ya no está. La máquina no arrancó. Abre sus ajustes, corrígelo y arráncala.

**QEMU exited on startup: …** (QEMU terminó al arrancar: …) El programa de la máquina se negó a funcionar, y siguen sus propias palabras. Suele ser un archivo
que no se puede abrir o memoria que no hay. [Encontrar un fallo](80-find-a-fault.md) continúa desde aquí.

**Secure Boot needs at least 128 MiB of memory: with less, its firmware stops the machine before it starts.** (Secure Boot necesita al menos 128 MiB de memoria:
con menos, su firmware para la máquina antes de que arranque.) Dale más, o desactiva Secure Boot.

**BdsDxe: No bootable option or device was found** (no se encontró nada desde lo que arrancar), en la pantalla de la máquina. Es el firmware quien habla: ni el
disco ni el disco de instalación tienen un sistema que pueda arrancar. Mira tres cosas: si hay un disco en el lector, si es para este tipo de procesador, y si
el disco de la máquina necesita el otro firmware.

**Paused: there is no space left in the data folder for disk 0. Nothing was lost. Free some space there, or move the disk to another location, and then resume
the machine.** (En pausa: no queda espacio en la carpeta de datos para el disco 0. No se perdió nada. Libera algo de espacio allí, o mueve el disco a otra
ubicación, y después reanuda la máquina.) Haz lo que dice. [Ubicaciones](21-locations.md) muestra cómo hacer sitio.

**Paused: the drive of disk 0, in the data folder, returned an error.** (En pausa: la unidad del disco 0, en la carpeta de datos, devolvió un error.) El estado
en la lista es **Paused by an error** (en pausa por un error). Mira la
[unidad](23-health-of-the-drives.md) y su cable. Cuando funcione, pulsa **Force stop and start…** (forzar la parada y arrancar). **Resume** no se puede pulsar, porque la unidad puede haber olvidado algo que el sistema de la máquina cree guardado. Lo que estaba guardando en los últimos momentos puede perderse, como en un corte de luz.

**Paused: disk 0 gave an error, and it is not known which one, because Oxhive was not listening at that moment.** (En pausa: el disco 0 dio un error, y no se sabe cuál, porque Oxhive no estaba escuchando en ese momento.) Oxhive
estaba arrancando de nuevo justo entonces. Mira el espacio de esa ubicación y su unidad. Si solo estaba llena, haz sitio y pulsa **Resume** (reanudar): Oxhive mira antes la unidad, y no reanuda la máquina si parece que falló. Si fue la
unidad, o no lo sabes, pulsa **Force stop and start…**, como arriba.

**This machine has detached disks, which would be deleted with it: attach them to another machine, or delete them first.** (Esta máquina tiene discos separados,
que se borrarían con ella: conéctalos a otra máquina, o bórralos antes.) Están al pie de **Disks** (discos), en su página.

## Pruébalo

**1.** Una máquina lleva diez minutos sin responder, y **Shut down** acaba de fallar. ¿Qué miras antes de **Force stop…**, y por qué?

<details><summary>Respuesta</summary>

Su pantalla. Si dice que está instalando actualizaciones, o hace una pregunta, el sistema está vivo, y forzarlo perdería trabajo. Si la pantalla está negra o no
cambia, y no se mueve nada en las gráficas de procesador y disco, fuérzala. Un sistema moderno arranca bien después de eso, pero se pueden perder los últimos
segundos de trabajo.

</details>

**2.** Tres máquinas arrancan con el nodo: `db` tiene orden 10 y espera 30 segundos, `web` tiene orden 20 y espera 0, `files` tiene orden 10 y espera 0. Su
número es el 105 y el de `db` es el 101. ¿En qué orden arrancan, y espera `web` a la base de datos?

<details><summary>Respuesta</summary>

`db`, `files`, `web`. Las dos primeras tienen el mismo orden, pero `db` tiene espera y 101 es menor que 105. Después de `db` hay 30 segundos de espera, así que `files` arranca más
tarde, y `web` justo después de ella. `web` sí llega después de la espera, pero Oxhive no mira si la base de datos responde.

</details>

**3.** Instala el agente invitado en una máquina y mira la lista de máquinas. ¿Qué ha cambiado? Apágala desde la página y mira cuánto tarda.

<details><summary>Respuesta</summary>

Si la ventana es ancha, la lista tiene una dirección para ella, y puedes escribir esa dirección en **Filter** para encontrarla. El panel **Guest** de su página
tiene el nombre del sistema. El apagado ya no depende de lo que haga el sistema con el botón de encendido.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve | Quién puede usarla |
|---|---|---|---|
| **New machine…** | **Overview** (resumen), y cada nodo | Crear una | Administrador de todo, o quien puede crear en un [proyecto](51-projects.md) |
| **Start**, **Shut down**, **Restart**, **Pause**, **Suspend…**, **Resume**, **Reset…**, **Force stop…** | Menú de una máquina | [Su vida](#la-vida-de-una-máquina) | Operador de la máquina |
| **Start in its boot menu** (arrancar en su menú de arranque) | Menú, cuando está apagada | Elegir por una vez desde dónde arranca. [Cómo](14-screen-and-keyboard.md#el-menú-de-arranque) | Operador de la máquina |
| **Cancel automatic start** | Menú, mientras espera | Se queda apagada | Operador de la máquina |
| **Settings…** | Menú, o **Edit…** (editar) en **Hardware** | Todo lo de la tabla siguiente | Administrador de la máquina |
| **Firmware security…** | Menú, después de su primer arranque | Secure Boot y TPM. Tiene que estar apagada | Administrador de la máquina |
| **Insert…**, **Change or eject…** | **Hardware** | [El disco de instalación](12-change-while-running.md#el-disco-de-instalación) | Administrador de la máquina |
| **Release unused space** | Menú, en marcha | Devolver a la unidad lo que se borró dentro | Operador de la máquina |
| **Delete…** | Menú, cuando está apagada | Para siempre | Administrador de la máquina |
| **Who can do what?** (quién puede hacer qué) | Menú, si hay roles | [Personas y roles](50-people-and-roles.md) | Quien ve la máquina |
| **Back up now** (hacer una copia ahora) | Menú y **Backups** (copias de seguridad) | [Copias de seguridad](30-backups.md) | Operador de la máquina |
| **Copy…** (copiar), **Turn into template…** (convertir en plantilla), **Initial configuration…** (configuración inicial) | Menú | [Plantillas](11-templates-and-cloud-init.md) | Administrador |
| **Migrate…** (migrar) | Menú, con nodos emparejados | [Mover máquinas](61-moving-machines.md) | Administrador de todo |
| **Disks**, **Add…** (añadir) y el menú de cada disco | Página de la máquina | [Cambiarla en marcha](12-change-while-running.md) | Administrador de la máquina |

Todos los ajustes de una máquina. **Ahora** significa que cambia con la máquina en marcha:

| Ajuste | Valores | Cuándo cambia |
|---|---|---|
| **Name** | Hasta 63 letras, cifras, `.`, `-` y `_` | Ahora |
| **Tags** | Hasta 16, de 32 caracteres | Ahora |
| **Note** | Hasta 2000 caracteres | Ahora |
| **Automatic start**, **Order**, **Then wait** | Orden de 0 a 9999, espera de hasta 3600 segundos | Ahora |
| **Processor** | De 1 a 128 núcleos | Más, ahora. Menos, desde su próximo arranque |
| **Memory** | De 64 MiB a 1 TiB | Más, ahora, si su sistema acepta. Menos de la que tenía al arrancar, desde su próximo arranque |
| **Priority, guarantees and limits** (prioridad, garantías y límites) | [Capítulo 13](13-priorities-and-limits.md) | Ahora |
| **System** | Uno de [la lista](../../SYSTEMS.md) | Próximo arranque |
| **Virtual machines inside it** (máquinas virtuales dentro de ella) | **No**, **Yes** (sí) | Próximo arranque |
| **Disc in the drive** (disco en el lector) | Una ISO del nodo, o **None** | Ahora |
| **Boot first from** | **Disk**, **Installation disc** | Próximo arranque |
| **Firmware** | **UEFI**, **Legacy BIOS** | Próximo arranque |
| **Secure Boot**, **TPM 2.0** | Activado o desactivado, con UEFI | Antes de su primer arranque, aquí; después, en **Firmware security…** |
| **Video card** (tarjeta de vídeo), **Pointer** (puntero), **Clipboard and size** (portapapeles y tamaño), **Sound card** (tarjeta de sonido) | [Capítulo 14](14-screen-and-keyboard.md#todas-las-funciones) | Próximo arranque |
| **Network cards** (tarjetas de red) | Hasta 8: **Connection**, **Card**, **Published ports**, **Bridge name** (nombre del puente), **Network** y sus direcciones | [Ahora, casi siempre](12-change-while-running.md#tarjetas-de-red) |
| **Disks** | Hasta 5, de 1 a 16384 GiB, **VirtIO** o **SATA** | [Algunos ahora](12-change-while-running.md#un-disco-para-las-fotografías) |
| **Made for** (hecha para) | **Intel and AMD** (Intel y AMD), **ARM (aarch64)**, **ARM of 32 bits** (ARM de 32 bits) | Nunca. Se elige al crear la máquina |

Para programas: `GET /vms` y `GET /vms/{id}` dan las máquinas, `POST /vms` crea una, `PUT /vms/{id}` la cambia, `DELETE /vms/{id}` la borra, y
`POST /vms/{id}/power/{action}` la enciende y la apaga. `POST /vms/{id}/trim` libera el espacio sin usar, `PUT /vms/{id}/security` cambia Secure Boot y TPM, y
`GET /vms/{id}/metrics` da las cifras de las gráficas. [Automatizar](72-automation.md) empieza por ellas.

## Para saber más

- [Cambiarla en marcha](12-change-while-running.md) es el paso siguiente con la misma máquina.
- [ARM](../../ARM.md): las tres maneras de usarlo, qué puede hacer cada una y lo rápida que es. En inglés, como las otras dos.
- [Límites conocidos](../../LIMITS.md).
- [Confinamiento](../../CONFINEMENT.md): qué puede tocar una máquina en el nodo si alguien se escapa de QEMU.
