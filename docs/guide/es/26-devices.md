<!-- made from 42c53fcd, text 17b082f8fd36 -->
# Dispositivos del nodo

[English](../26-devices.md)

Al final de este capítulo podrás dar a una máquina un dispositivo USB o una tarjeta de su nodo, arrancarla desde uno, y decir qué pierde la máquina a cambio. Lee antes [Máquinas](10-machines.md).
Necesitas un nodo con Linux.

Se probó con dispositivos que no son de verdad: dos unidades USB, un teclado, una tarjeta de red y una unidad NVMe, todos hechos por QEMU en un nodo que era a su vez una máquina virtual. No se probó ningún dispositivo de verdad, ni ninguna tarjeta gráfica. Se pidió por la API;
un ensayo que pulsa la página está escrito y todavía no se ha ejecutado.

## La idea: solo uno puede tenerlo

Una máquina recibe normalmente dispositivos que Oxhive hace para ella: un disco que es un archivo, una tarjeta que es un programa. A veces necesita uno de verdad: la llave de una licencia, un adaptador serie, una unidad con archivos, una tarjeta gráfica.

Un dispositivo de verdad no se puede compartir. Mientras lo tiene una máquina, no lo tienen ni el nodo ni otra máquina.

![Una unidad USB dada a web. db no puede tenerla, y se niega una tarjeta que usa el nodo](img/26-who-has-it.svg)

A cambio, la máquina queda atada a ese nodo:

- No se puede mover a otro nodo, ni en marcha ni apagada.
- La [alta disponibilidad](62-high-availability.md) no puede protegerla.
- No se puede [suspender](25-suspend-and-memory.md), ni tener instantáneas con su memoria.
- Sus copias de seguridad y sus instantáneas tienen sus discos, y nada de lo que hay en el dispositivo.

Todo esto vuelve cuando quitas el dispositivo. Si solo necesitas los archivos de una unidad USB, a menudo es más sencillo copiarlos a un disco de la máquina, o usar una [carpeta del nodo](17-folders-of-the-node.md).

## Prepara el nodo

Un pequeño servicio entrega los dispositivos. Si el panel dice **Devices are not given on this node** (en este nodo no se dan dispositivos), arráncalo:

```sh
sudo systemctl enable --now oxhive-devices.socket
```

Los dispositivos USB no necesitan nada más. Las tarjetas necesitan también la IOMMU del procesador, una parte que mantiene la tarjeta dentro de la memoria de su máquina. Se activa en el firmware del nodo, donde se llama VT-d o AMD-Vi. Sin ella no se da ninguna tarjeta.

## Da un dispositivo USB

`web` necesita una unidad USB que está enchufada en el nodo.

1. En la página de `web`, en **Devices** (dispositivos), pulsa **Give…** (dar).
2. Elige la unidad en la lista. Si no sabes cuál es, desenchúfala y vuelve a enchufarla: la lista mira cada dos segundos, y la marca con **plugged in just now** (enchufado ahora mismo).
3. Elige cómo se la reconoce:
   - **This device, in any port** (este dispositivo, en cualquier puerto). Por su número de serie. Se encuentra la enchufes donde la enchufes.
   - **One of this model, only in the port where it is now** (uno de este modelo, solo en el puerto donde está ahora). Para un dispositivo sin número de serie, o cuando dos tienen el mismo.
4. **Start the machine also when it is not there** (arrancar la máquina también cuando no esté): márcalo si la máquina puede trabajar sin el dispositivo.
5. Lee lo que se pierde, y pulsa **Give** (dar).

Si la máquina está en marcha, el dispositivo aparece en ella al momento. Si está apagada, el panel dice **Ready for its start** (listo para su arranque).

**Cómo saber que salió bien.** El panel dice **Plugged in** (enchufado), y el sistema de dentro ve un dispositivo nuevo. En Linux, `lsblk` muestra una unidad.

### Si alguien lo desenchufa

La máquina sigue, y para su sistema es como cuando se saca de golpe una unidad de un ordenador: lo que no estaba escrito se pierde. El panel dice **Not there** (no está). Cuando se vuelve a enchufar, también en otro puerto, la máquina lo recupera sola. En la prueba tardó 2.2 segundos.

### Quítalo

En el menú del dispositivo, **Take away…** (quitar). Si es una unidad y la máquina está en marcha, expúlsala antes dentro de su sistema. El nodo la vuelve a tener en un momento.

## Da una tarjeta

Es lo mismo, con tres diferencias:

- La máquina tiene que estar apagada, para darla y para quitarla.
- A una tarjeta se la reconoce por su ranura. Si la cambias a otra ranura, dala otra vez.
- Toda la memoria de la máquina se aparta desde el arranque, porque la tarjeta puede escribir en cualquier parte de ella. Una máquina con mucha memoria tarda más en arrancar.

Las partes de una tarjeta que no se pueden separar van juntas, como la imagen y el sonido de una tarjeta gráfica. En la prueba, la tarjeta de red tenía dos partes, y las dos fueron a la máquina.

La máquina admite hasta tres dispositivos USB, o dos si su procesador es ARM, y cuatro tarjetas. Los nodos ARM no dan tarjetas.

> **Cuidado.** Antes de dar una tarjeta gráfica, lee [lo que dice de ellas la página técnica](../../DEVICES.md#cards). El nodo no la recupera hasta que se reinicia, y aquí nadie ha probado ninguna.

## Arranca desde un dispositivo

Una unidad USB con un instalador, o una unidad NVMe con un sistema, puede arrancar la máquina. No hay nada que elegir si el disco de la máquina está vacío: el firmware prueba su disco, el disco que hay en su lector, y después el dispositivo.

Si su disco ya tiene un sistema:

1. En **Hardware**, pulsa **Edit** (editar).
2. En **Boot first from** (arrancar primero desde), elige **A device of the node** (un dispositivo del nodo). Solo está ahí cuando la máquina tiene uno.
3. **Save** (guardar), y arráncala.

Cuando termines, vuelve a poner **Disk** (disco). El ensayo arrancó una máquina desde una unidad USB y desde una unidad NVMe, con BIOS y con UEFI. Con la elección, arrancó desde la unidad y no desde su disco. Sin ella, desde su disco.

## Los dispositivos de un nodo

En **Nodes** (nodos), **Devices** los tiene todos, con quién usa cada uno:

| **Used by** (lo usa) | Significado |
|---|---|
| El nombre de una máquina | Lo tiene esa máquina, o está puesto para que lo tenga |
| **The node uses it** (lo usa el nodo) | No se puede dar. Debajo, el motivo |
| **Free** (libre) | Se puede dar |

Lo que necesita el nodo se niega: una unidad que está montada o es parte de un pool, una tarjeta de red que está activada, la pantalla del nodo, un dispositivo que un programa tiene abierto. Un teclado se da, con un aviso: quien se siente ante el nodo no puede usarlo allí.

## Todas las funciones

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Devices**, en **Nodes** | Todos los del nodo | Administrador, **Give devices of the node to machines** (dar dispositivos del nodo a las máquinas) | `GET /devices` |
| **Give…** | Da uno | Ese permiso, y **Change settings and disks** (cambiar los ajustes y los discos) | `POST /vms/{id}/devices`, con `device` y `optional` |
| **Start also without it** (arrancar también sin él), **Do not start without it** (no arrancar sin él) | Si la máquina lo necesita para arrancar | Administrador, **Change settings and disks** | `PUT /vms/{id}/devices/{slot}`, con `optional` |
| **Take away…** | El nodo lo vuelve a tener | El mismo | `DELETE /vms/{id}/devices/{slot}` |
| **Start without it** (arrancar sin él) | Arranca una vez sin lo que falta | Operador, **Start, stop and pause** (arrancar, parar y pausar) | `POST /vms/{id}/power/start-without-devices` |
| **Boot first from** | Lo que prueba primero el firmware | Administrador, **Change settings and disks** | `boot` en `PUT /vms/{id}` |

| Estado | Significado |
|---|---|
| **Plugged in** | Lo tiene la máquina |
| **Ready for its start** | La máquina está apagada, y lo recibirá |
| **Not there** | Está desenchufado, o no está en su ranura |
| **Not given** (no se da) | El nodo no puede darlo ahora. Debajo, por qué |
| **Not known** (no se sabe) | El servicio no responde |

Los permisos están en [Personas y roles](50-people-and-roles.md). Dar un dispositivo necesita un rol sobre todo el nodo, porque con una unidad va todo lo que hay en ella.

## Qué puede ir mal

**The machine does not start without its devices. … (drive): It is not plugged in.** (La máquina no arranca sin sus dispositivos. … (unidad): no está enchufado.) La página ofrece **Start without it**. O enchúfalo y vuelve a arrancar. Con el arranque automático se intenta tres veces, porque algunos dispositivos tardan un poco en aparecer.

**The node has it in use, in the folder …. Unmount it first.** (El nodo lo está usando, en la carpeta …. Desmóntalo antes.) La unidad está montada en el nodo. Desmóntala allí.

**The program … of the node is using it (sdb).** (Lo está usando el programa … del nodo (sdb).) Cierra ese programa y prueba otra vez.

**It is of machine 100: take it away from there first.** (Es de la máquina 100: quítaselo antes a ella.) Lo tiene otra máquina, o está puesto para que lo tenga.

**The node uses it for the network (…). Turn that connection off first.** (El nodo lo usa para la red (…). Desactiva antes esa conexión.) Asegúrate de que no es la que usas para llegar al nodo.

**Another one has the same serial number.** (Otro tiene el mismo número de serie.) Dos dispositivos lo repiten, lo que es habitual en los baratos. Usa el puerto.

**A machine with a card of the node keeps all its memory in its place, and the service of Oxhive is not allowed to do it: it needs LimitMEMLOCK=infinity, which the package sets.** (Una máquina con una tarjeta del nodo mantiene toda su memoria en su sitio, y el servicio de Oxhive no tiene permiso para hacerlo: necesita LimitMEMLOCK=infinity, que pone el paquete.) El servicio se cambió a mano, o Oxhive no se instaló con su paquete.

**It does not say why.** (No dice por qué.) Mira lo que escribió el servicio:

```sh
journalctl -u oxhive-devices -n 50 --no-pager
```

## Pruébalo

**1.** `web` tiene una llave USB de una licencia, y quieres alta disponibilidad para ella. ¿Qué puedes hacer?

<details><summary>Respuesta</summary>

Las dos cosas, no. El otro nodo no tiene la llave. Pide a quien vende el programa una licencia sin llave, o por la red. Si no la hay, deja la máquina sin protección y ten un plan: una segunda llave en otro nodo, y la máquina [restaurada](31-restore.md) allí desde su copia de seguridad.

</details>

**2.** Restauras la copia de seguridad de una máquina que tenía una unidad USB. ¿Qué tiene la máquina nueva?

<details><summary>Respuesta</summary>

Sus discos. La copia no tiene nada de la unidad, y la máquina nueva no tiene ningún dispositivo: dale uno. Si restauras sobre la misma máquina, conserva los dispositivos que tiene ahora.

</details>

**3.** Da una unidad USB a una máquina en marcha, sácala, y enchúfala en otro puerto. ¿Qué ves en el panel cada vez?

<details><summary>Respuesta</summary>

**Plugged in**, **Not there**, y **Plugged in** otra vez después de unos dos segundos, si la diste como **This device, in any port**. Con **only in the port where it is now** se queda en **Not there** hasta que vuelve a su puerto.

</details>

## Para saber más

- [Dispositivos del nodo](../../DEVICES.md), la página técnica: cómo se entrega un dispositivo, y qué hacen los demás. En inglés.
- Siguiente: [Llevarse una máquina](27-take-a-machine-away.md).
