<!-- made from 16e7b499, text e2a02452aa4d -->
# Cambiarla en marcha

[English](../12-change-while-running.md)

Al final de este capítulo podrás dar a una máquina más procesadores, memoria, discos y tarjetas de red sin apagarla. También sabrás, antes de pulsar **Save**
(guardar), qué cambia ahora y qué espera. Antes de empezar, lee [Máquinas](10-machines.md).

El caso de este capítulo se hizo con un Ubuntu 24.04, y las respuestas que se muestran son las suyas. Lo que se dice de Windows, de un sistema que se niega a
soltar algo, de una tarjeta que cambia de red y de lo que el confinamiento no permite sale del programa y de sus documentos.

## Tres clases de cambio

![Un disco de instalación o un puerto cambian ahora. La memoria, o sacar algo, necesita al sistema. Menos procesadores y el firmware esperan](img/12-now-or-later.svg)

Una máquina en marcha es un ordenador encendido. Algunas cosas se le pueden conectar, otras necesitan la ayuda del sistema de dentro, y otras solo se leen
cuando arranca.

No tienes que recordar cuál es cuál. La página pregunta al nodo mientras escribes, y muestra dos listas: **Now** (ahora) y **From its next start** (desde su
próximo arranque), con el motivo junto a cada cosa que espera.

> **Cuidado.** "Su próximo arranque" es uno pedido desde la página: **Restart** (reiniciar), o **Shut down** (apagar) y **Start** (arrancar). Si el sistema se
> reinicia solo, o lo reinicias desde dentro, los cambios siguen esperando.

## Un caso real: la tienda crece

La máquina `web` tiene 1 núcleo y 768 MiB, y vienen las rebajas. Ana quiere 2 núcleos y 1 GiB, un puerto publicado más, y un disco para las fotografías. La
tienda no puede cerrar.

### Más procesadores y memoria

1. En la página de la máquina, en **Hardware**, pulsa **Edit…** (editar).
2. Escribe 2 en **Processor** (procesador) y 1 en **Memory** (memoria). En **Published ports** (puertos publicados) escribe `2222:22, 8088:80`.
3. Mira el pie del diálogo antes de guardar.

![Al pie de los ajustes, dos listas: lo que cambia ahora, y lo que espera al próximo arranque con su motivo](../img/12-settings.png)

En la imagen también se cambió **Boot first from** (arrancar primero desde), para mostrar algo que espera. Ana lo deja como estaba.

4. Pulsa **Save**. La tarea dice qué se hizo y qué espera:

```text
Now: 2 cores instead of 1 (without the guest agent, they may have to be turned on inside); 1 GiB of memory instead of 768 MiB (without the guest agent, it may have to be turned on inside); other published ports in network card 1
```

Dice que ahora hay 2 núcleos en lugar de 1, y 1 GiB de memoria en lugar de 768 MiB, y que sin el agente invitado quizá haya que activarlos dentro; y otros puertos
publicados en la tarjeta de red 1.

Tardó 2 segundos. Ahora mira dentro de la máquina:

```sh
nproc
free -m
```

La memoria estaba ahí enseguida. El procesador nuevo no, porque ese Ubuntu todavía no tenía agente invitado: `nproc` seguía diciendo 1. Estaba conectado y
apagado. Esto lo activa:

```sh
echo 1 | sudo tee /sys/devices/system/cpu/cpu1/online
```

Con el [agente invitado](10-machines.md#el-agente-invitado) instalado, lo hace el nodo. Más tarde pasamos de 2 núcleos a 4, y `nproc` dijo 4 sin tocar nada.

### Un disco para las fotografías

1. En **Disks** (discos), pulsa **Add…** (añadir). Escribe 2 GiB y deja **VirtIO, fastest** (el más rápido).
2. Dentro de la máquina, búscalo por el número que le da la página, y no por su letra:

```sh
ls -l /dev/disk/by-id/
```

```text
…
virtio-disk1 -> ../../vdc
```

Es el disco 1 en la página y `virtio-disk1` dentro. La letra fue `vdc`, y no `vdb`, porque esta máquina tiene otro disco pequeño con su configuración inicial.
Las letras dependen del orden. El nombre con el número, no. No tienes que escribirlo: en el menú del disco, **Copy /dev/disk/by-id/virtio-disk1** (copiar) lo
copia.

3. Dale un sistema de archivos y úsalo. La primera orden borra ese disco, así que mira dos veces el nombre:

```sh
sudo mkfs.ext4 /dev/disk/by-id/virtio-disk1
sudo mkdir -p /srv/data
sudo mount /dev/disk/by-id/virtio-disk1 /srv/data
```

Para tenerlo ahí después de cada arranque, añade esta línea a `/etc/fstab`:

```text
/dev/disk/by-id/virtio-disk1  /srv/data  ext4  defaults,nofail  0  2
```

### Era demasiado pequeño

En el menú del disco elige **Grow…** (ampliar) y escribe el tamaño nuevo. El disco crece enseguida, y el sistema de archivos de dentro todavía no lo sabe. En
Linux, con ext4 en todo el disco:

```sh
sudo resize2fs /dev/disk/by-id/virtio-disk1
df -h /srv/data
```

De 3 a 4 GiB, con el disco en uso, los dos pasos tardaron menos de 2 segundos.

No hace falta saberlo de memoria. Cuando el disco ya es más grande, la página enseña las líneas para el sistema de la máquina, con **Copy** (copiar) al lado. Para
el disco del sistema en Linux, buscan la partición y la amplían antes que su sistema de archivos, que es lo que falta cuando solo se hace el último paso. Para
Windows son dos líneas de PowerShell.

Un disco crece y nunca encoge. Para tener uno más pequeño, añade otro, copia los archivos y borra el grande.

## La memoria, con más detalle

![En una máquina que arrancó con 2 GiB, esos no se recuperan. Lo que se da después puede volver, hasta 10 GiB en total](img/12-room.svg)

Una máquina arranca con margen para crecer. Se le puede dar hasta cuatro veces la memoria con la que arrancó, u 8 GiB más si esa cifra es mayor, y nunca más de
la que tiene el nodo. Ese margen es solo una promesa: no quita nada a las demás máquinas hasta que se lo das.

La memoria que se dio después se puede recuperar. La memoria con la que arrancó no, hasta que vuelva a arrancar.

Depende de su sistema. Linux puede hacerlo desde la versión 5.8. Si el sistema no toma nada en 10 segundos, el nodo retira la oferta, la tarea lo dice, y el
cambio espera al próximo arranque. Si solo toma una parte, la página muestra cuánta tiene.

Algunos sistemas toman la memoria y la dejan apagada, como Debian 12. Con el agente invitado, el nodo la activa. Sin él, desde fuera nadie puede saberlo: mira
dentro con `free -m`. Si la memoria no está, esto la activa:

```sh
for f in /sys/devices/system/memory/memory*/state; do grep -q offline $f && echo online | sudo tee $f; done
```

Volver de 1 GiB a 768 MiB tardó 11 segundos en nuestra máquina. Un sistema puede quedarse con una parte que no puede vaciar: de 512 MiB, hasta
112 en los que probamos. Rocky Linux 8 y AlmaLinux 8 no devuelven nada, y el cambio espera al próximo arranque. Hasta 16 MiB no se cuentan como pendientes.

En un nodo configurado para no prometer nunca más memoria de la que tiene (`vm.overcommit_memory=2`), las máquinas arrancan sin ese margen. Ahí, más memoria
espera al próximo arranque.

Los procesadores funcionan igual, con dos diferencias: el margen es cuatro veces los que tenía al arrancar, u 8 si es más, y nunca se quitan en marcha.

## Sacar algo

![El nodo pide al sistema que suelte el disco 1, el sistema responde, y solo entonces el disco está fuera](img/12-let-go.svg)

Nadie arranca una unidad de un ordenador que está escribiendo en ella. Aquí es igual. El nodo pide al sistema que suelte el disco o la tarjeta, y solo está
fuera cuando el sistema lo ha hecho.

### Separar un disco

1. Desmóntalo dentro de la máquina: `sudo umount /srv/data`. En Windows, ponlo **Offline** (sin conexión) en **Disk Management**.
2. En el menú del disco, elige **Detach…** (separar).

Si olvidas el primer paso y la máquina tiene el agente invitado, se rechaza:

```text
Its system is using it in /srv/data. What it has not written yet would be lost: unmount it there first
```

Dice que su sistema lo está usando en `/srv/data`, que se perdería lo que todavía no ha escrito, y que lo desmontes antes allí. El diálogo ofrece entonces
**Detach it anyway, and lose what is not written** (separarlo de todos modos, y perder lo que no está escrito). Sin el agente nadie puede saber si el disco está
en uso, y Linux suelta un disco montado sin decir una palabra. Es una buena razón para instalar el agente.

Unos pocos agentes, como el de Gentoo, no dicen en qué disco está cada cosa. Entonces también se rechaza, porque no se sabe:

```text
Its guest agent does not say on which disk it has /srv/data, so it is not known whether this one is in use. What it has not written yet would be lost: make sure inside that it is not there
```

Dice que su agente no cuenta en qué disco tiene `/srv/data`, que por eso no se sabe si este está en uso, y que te asegures dentro de que no está ahí. Míralo con
`lsblk`. Si el disco no está montado, puedes marcar la casilla del diálogo sin miedo. El agente tampoco dice si un disco lo usan la memoria de intercambio (swap),
un grupo de volúmenes, ZFS o una base de datos que escribe directamente en él. Detén eso antes.

Una máquina en marcha suelta los discos VirtIO y las tarjetas que se añadieron después de crearla. Lo que tenía al crearla se queda mientras está en marcha, y
los discos SATA también: para esos, apágala. Es a propósito: lo que se puede sacar es una puerta más entre la máquina y el nodo, y una máquina nueva no tiene
ninguna abierta. El menú lo dice antes de que lo intentes.

### Los discos separados

Un disco separado no se borra. Se queda en la página de su máquina, en **Detached disks** (discos separados), con su tamaño y desde cuándo. En su menú:

- **Attach to web** (conectar a web) lo devuelve, con todo lo que tenía.
- **Attach to another…** (conectar a otra) lo da a otra máquina del mismo nodo. No se copia: el archivo cambia de dueño. En nuestro nodo tardó 4 segundos.
- **Delete…** (borrar) lo borra para siempre.

Sigue ocupando espacio, y nada lo borra solo. No está en ninguna copia de seguridad ni en ninguna copia de la máquina. Mientras una máquina tenga discos
separados no se puede borrar, ni mover a otro nodo, ni proteger con alta disponibilidad.

Es la manera más sencilla de llevar muchos datos de una máquina a otra.

## Tarjetas de red

En **Edit…**, **Add card** (añadir tarjeta) conecta una nueva, y **Remove** (quitar) saca una. Dentro, la nueva aparece un segundo después:

```sh
ip -br link
```

```text
eth0             UP             52:54:00:00:00:65 <BROADCAST,MULTICAST,UP,LOWER_UP>
enp3s0           DOWN           52:54:00:10:00:65 <BROADCAST,MULTICAST>
```

Está ahí, y está sin activar (`DOWN`) hasta que se le dice al sistema de dentro que la use. Eso se hace en la máquina, como con una tarjeta real.

| Cambio | En marcha | Qué corta |
|---|---|---|
| Puertos publicados de una tarjeta NAT | Ahora | Nada |
| Direcciones y reglas de una tarjeta en la misma red | Ahora | Nada |
| Una tarjeta nueva | Ahora | Nada |
| La misma tarjeta a otra red | Ahora, si su sistema acepta. Una que tenía al crearla, en su próximo arranque | Lo que la estaba usando |
| Sacar una tarjeta | Lo mismo | Lo que la estaba usando |
| Una tarjeta que [no es VirtIO](10-machines.md#tarjetas-de-red): añadirla, sacarla, otra red. Cambiar el modelo de cualquier tarjeta | Con la máquina apagada | |

Hay una excepción. Una máquina [confinada](../../CONFINEMENT.md), que es lo normal, solo recibe permiso para NAT y para los puertos del nodo cuando arranca. Si
entonces no tenía una tarjeta NAT, una que se le dé después espera al próximo arranque. Lo mismo pasa con los puertos publicados nuevos si el Linux del nodo es
6.7 o posterior. El diálogo lo dice antes de que guardes.

## El disco de instalación

En **Hardware**, **Insert…** (insertar) o **Change or eject…** (cambiar o expulsar). El nuevo se abre antes de sacar el antiguo, así que un error no te deja sin
ninguno de los dos.

Si el sistema está leyendo el disco de instalación, se le pide que lo suelte. En nuestro Ubuntu lo hizo, aunque el disco estaba montado, y lo desmontó. Si el
sistema se niega, la página lo dice y ofrece **Take it out anyway** (sacarlo de todos modos). El programa que lo estaba leyendo falla, y los discos de la
máquina no se tocan.

## Cambios que esperan

Cuando algo espera, la página de la máquina dice qué es, con dos botones: **Restart now…** (reiniciar ahora) y **Forget the change** (olvidar el cambio). También
puedes dejarlo ahí, y se usará la próxima vez que arranques la máquina.

Por ejemplo, al bajar de 4 núcleos y 768 MiB a 1 núcleo y 512 MiB:

```text
From its next start: 1 core instead of 4; 512 MiB of memory instead of 768 MiB
```

Después de **Restart** la máquina tenía 1 núcleo y 512 MiB, y no esperaba nada.

## Qué puede ir mal

**Not changed: … What is left waits for its next start.** (No se cambió: … Lo que queda espera a su próximo arranque.) Se cambiaron varias cosas y una no se
pudo. Las demás están hechas. El texto dice cuál falló y por qué. Corrígelo, o pulsa **Forget the change**.

**Host port … is in use: choose another one.** (El puerto … del nodo está en uso: elige otro.) Otra máquina, o un programa del nodo, tiene ese puerto. Se dice antes de guardar nada, así que nada ha cambiado y nada espera.

**Its system has not let go of it yet, so it is still connected.** (Su sistema todavía no lo ha soltado, así que sigue conectado.) Después de 10 segundos sin
respuesta el nodo deja de esperar. Pasa con un sistema que todavía está arrancando, o que no sabe hacerlo. El disco o la tarjeta sigue ahí y funciona. Si el
sistema lo suelta más tarde, o se reinicia, se saca entonces. Mientras tanto la página lo muestra, con **Try again** (volver a intentar), y la máquina no se
puede mover a otro nodo.

**Its system uses 1 of its 2 cores. Turn on the others inside it, or restart it.** (Su sistema usa 1 de sus 2 núcleos. Activa los otros dentro, o reiníciala.)
Los procesadores nuevos están conectados y apagados. Mira [más arriba](#más-procesadores-y-memoria), e instala el agente invitado.

**Its system uses 2 GiB of the 2.5 GiB of memory that it was given.** (Su sistema usa 2 GiB de los 2,5 GiB de memoria que se le dieron.) El resto está ahí y
apagado, o no lo tomó. Mira [más arriba](#la-memoria-con-más-detalle). Al reiniciarla desde la página queda hecho.

**Its system does not take more memory while it runs. Linux can since 5.8, if it has the virtio_mem driver.** (Su sistema no toma más memoria en marcha. Linux
puede desde la 5.8, si tiene el controlador virtio_mem.) Reiníciala desde la página y tendrá la memoria.

**A system of 32 bits only takes memory when it starts.** Un sistema de 32 bits solo recibe memoria al arrancar: ninguno tiene el controlador. El cambio espera: reiníciala desde la página.

**Its system is using that memory and does not give it back.** (Su sistema está usando esa memoria y no la devuelve.) Pediste menos, y la necesita. Cierra algo
dentro y vuelve a intentarlo, o reiníciala desde la página.

**There is not enough free memory on this node.** (No hay bastante memoria libre en este nodo.) Apaga otra máquina, o da menos.

**Until it starts again it can have 8.75 GiB at most.** (Hasta que vuelva a arrancar puede tener 8.75 GiB como máximo.) Es el margen con el que arrancó.
Reiníciala con la cifra nueva.

**A SATA disk can only be connected with the machine off: shut it down, or connect it as VirtIO.** (Un disco SATA solo se puede conectar con la máquina apagada:
apágala, o conéctalo como VirtIO.) Elige VirtIO, si su sistema tiene el controlador.

**The first disk, which usually has the system, can only be taken out with the machine off: shut it down first.** (El primer disco, que suele tener el sistema,
solo se puede sacar con la máquina apagada: apágala antes.) Es lo que dice.

**It is there since the machine was made, and what was there only comes out with the machine off.** (Está ahí desde que se creó la máquina, y lo que había
entonces solo sale con la máquina apagada.) Apágala, sácalo y arráncala. Si necesitas sacar a menudo un disco o una tarjeta, añádelo después de crear la máquina.

**It is paused, and its system has to take part.** (Está en pausa, y su sistema tiene que participar.) Pulsa antes **Resume** (reanudar).

**It was started by an earlier version of Oxhive. Shut it down and start it once, and then this can change while it runs.** (La arrancó una versión anterior de
Oxhive. Apágala y arráncala una vez, y entonces esto podrá cambiar en marcha.) Con una vez basta.

**Other nodes may start this machine, which is protected by high availability, with the disks it has: remove its protection first.** (Otros nodos pueden
arrancar esta máquina, protegida por la alta disponibilidad, con los discos que tiene: quita antes su protección.) Los otros nodos tienen una copia de sus
ajustes, y los discos no pueden ser distintos. [Alta disponibilidad](62-high-availability.md) dice cómo hacerlo con seguridad.

**At most 5 disks.** (Como máximo 5 discos.) Los separados no cuentan. Amplía uno, o pon los datos en una [carpeta del nodo](17-folders-of-the-node.md).

## Pruébalo

**1.** Una máquina arrancó con 2 GiB. Le das 6 en marcha. ¿Puedes volver a 3? ¿Y a 1?

<details><summary>Respuesta</summary>

A 3, sí, ahora, si su sistema devuelve 3 de los 4 GiB que llegaron después. A 1, no en marcha: arrancó con 2, y esos no se recuperan. La página dice que el
cambio espera a su próximo arranque.

</details>

**2.** Añade un disco de 1 GiB a un Linux, pon un archivo en él, sepáralo, y conéctalo a otra máquina. ¿Está el archivo?

<details><summary>Respuesta</summary>

Sí. Desmóntalo antes de separarlo. En la otra máquina tiene el número que esté libre allí, así que vuelve a mirar en `/dev/disk/by-id/`. No tienes que volver a
crear el sistema de archivos, solo montarlo. Si ejecutas `mkfs`, borras el archivo.

</details>

**3.** Cambia el firmware de una máquina en marcha, guarda, y reiníciala desde dentro de su sistema. Mira su página. ¿Qué ha pasado?

<details><summary>Respuesta</summary>

Nada. La página sigue diciendo que el cambio espera. Pulsa **Forget the change**: con el otro firmware ese disco probablemente no arrancaría.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Edit…** | **Hardware** | Todos los ajustes. Las listas **Now** y **From its next start** están al pie | Administrador de la máquina |
| **Restart now…**, **Forget the change** | Arriba en la página de la máquina, cuando algo espera | Usarlo ahora, o dejar las cosas como están | Operador; administrador de la máquina |
| **Insert…**, **Change or eject…** | **Hardware** | El disco de instalación, con **Take it out anyway** cuando el sistema ya se ha negado | Administrador de la máquina |
| **Add…** | **Disks** | De 1 a 16384 GiB. VirtIO en marcha, SATA apagada. Hasta 5 | Administrador de la máquina |
| **Grow…** | Menú de un disco | Solo a un tamaño mayor | Administrador de la máquina |
| **Move…** (mover) | Menú de un disco | A otra [ubicación](21-locations.md) | Administrador de la máquina |
| **Detach…** | Menú de un disco | En marcha, solo los VirtIO que se añadieron después | Administrador de la máquina |
| **Attach to …**, **Attach to another…**, **Delete…** | Menú de un disco separado | La otra máquina tiene que ser del mismo nodo | Administrador de las dos máquinas |
| **Add card**, **Remove** | **Network** (red), en **Edit…** | Hasta 8 tarjetas | Administrador de la máquina |
| **Try again** | Arriba en la página, después de una negativa | Volver a pedir al sistema que suelte un disco | Administrador de la máquina |

Para programas:

| Llamada | |
|---|---|
| `POST /vms/{id}/changes/check` | Qué cambiaría ahora y qué esperaría, con los motivos. No cambia nada |
| `PUT /vms/{id}?at=now` | Cambia lo que se puede cambiar, y deja el resto esperando |
| `PUT /vms/{id}?at=next-start` | Lo deja todo esperando. Con los ajustes de ahora, olvida lo que esperaba |
| `PUT /vms/{id}/disc` | Cambia el disco de instalación, o `null` para sacarlo |
| `POST /vms/{id}/disks`, `POST /vms/{id}/disks/{index}/resize` | Añade un disco, o lo amplía |
| `POST /vms/{id}/disks/{index}/move`, `POST /vms/{id}/move/cancel` | Mueve un disco a otra ubicación, o deja de hacerlo |
| `POST /vms/{id}/disks/{index}/detach` | Lo saca. Con `sure`, aunque esté en uso o no se sepa |
| `POST /vms/{id}/detached/{index}/attach`, `DELETE /vms/{id}/detached/{index}` | Lo conecta, aquí o en otra máquina, o lo borra |

El `index` de un disco es su número en la página, que no cambia cuando se quita otro disco.

## Para saber más

- [Cambiar una máquina en marcha](../../RUNNING.md): cómo se hace por dentro, y qué se probó cuando el servidor muere a la mitad. En inglés.
- [Prioridades, garantías y límites](13-priorities-and-limits.md) también cambian al momento, y son el capítulo siguiente.
- [Máquinas para ARM](../../ARM.md): en marcha solo cambian su disco de instalación. En inglés.
