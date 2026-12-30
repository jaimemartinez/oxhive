<!-- made from e8b879ee, text 0449c7270e76 -->
# Ubicaciones

[English](../21-locations.md)

Al final de este capítulo tus máquinas tendrán sus discos donde deben estar: la base de datos en la unidad rápida, las películas en la grande. Los moverás sin
apagar nada, y sabrás qué hacer cuando se llena una unidad. Necesitas [Las ideas del almacenamiento](20-storage-ideas.md).

## Qué es

Una **ubicación** es un lugar del nodo donde puede haber discos. Tiene un nombre, y detrás hay una carpeta, una [unidad de red](22-network-drives.md), o un pool de [LVM o ZFS](#lvm-y-zfs).

![Un nodo con su carpeta de datos y dos ubicaciones. La carpeta de datos tiene los ajustes de las máquinas, y las ubicaciones solo discos](img/21-where.svg)

Siempre hay una, la **carpeta de datos** (data folder) de Oxhive. Ahí están los ajustes de todas las máquinas, y también los discos para los que no dices otra cosa. Mientras no haya otra, la página no te pregunta dónde
guardar cada disco.

Una máquina puede tener sus discos en ubicaciones distintas. Los ajustes y las variables de UEFI se quedan en la carpeta de datos, estén donde estén los discos. El TPM también, salvo si la máquina está protegida por alta disponibilidad: entonces está junto a su primer disco.

### Dónde guardar cada disco

![Tres preguntas llevan a una unidad de red, a un SSD del nodo, a un disco duro grande, o a la carpeta de datos](img/21-which.svg)

> **Conviene saber.** Dos máquinas que trabajan mucho no mejoran por tener dos ubicaciones en la misma unidad. Lo que cuenta es la unidad que hay detrás.

## Añade una

El ejemplo es una segunda unidad, ya formateada, que el sistema monta en `/mnt/fast`.

1. Haz que el sistema la monte siempre en el mismo lugar, con una línea en `/etc/fstab`. Con la opción `nofail`, el nodo arranca aunque la unidad no esté. `lsblk` dice el nombre de la unidad, aquí `/dev/sdb1`:

   ```sh
   mkdir -p /mnt/fast
   echo "UUID=$(blkid -s UUID -o value /dev/sdb1)  /mnt/fast  ext4  defaults,nofail  0  2" >> /etc/fstab
   systemctl daemon-reload
   mount -a
   findmnt /mnt/fast
   ```

2. Crea una carpeta para Oxhive y deja que el servicio escriba ahí:

   ```sh
   install -d -o oxhive -g oxhive -m 700 /mnt/fast/oxhive

   # In the editor that opens, the two lines of the next block,
   # between the two comments: what is below the second one is thrown away
   systemctl edit oxhive
   systemctl restart oxhive
   ```

   ```ini
   [Service]
   ReadWritePaths=-/mnt/fast
   ```

   El guion permite que Oxhive arranque cuando falta la unidad. Escribe el lugar donde está montada la unidad, no la carpeta de dentro: de todos modos solo el usuario `oxhive` puede escribir en esa carpeta, y
   una unidad que se desconecta y se vuelve a conectar se ve sin reiniciar Oxhive. Cuando se reinicia, las máquinas siguen en marcha, salvo las protegidas por la [alta disponibilidad](62-high-availability.md), que pueden arrancar en otro nodo. Estas órdenes no se ejecutaron para este capítulo: la
   ubicación se probó en un servidor arrancado a mano, que no necesita ninguna de ellas.
3. En **Storage** (almacenamiento), pulsa **Add location…** (añadir ubicación). En **Name** (nombre), `fast`. En **Kind** (tipo), **Folder** (carpeta). En **Folder**, `/mnt/fast/oxhive`.
4. **Add** (añadir). Está en la lista, **Ready** (lista), con lo que queda libre.

![La página Storage con la carpeta de datos y dos ubicaciones, una de ellas en una unidad de red](../img/21-page.png)

**Encrypted disks** (discos cifrados), debajo de la lista, es otro asunto: [Proteger el nodo](55-hardening.md#8-una-unidad-que-alguien-se-lleva) dice cuándo merece la pena.

Desde ahora, cada diálogo que crea un disco pregunta su **Location** (ubicación) y dice cuánto queda libre en cada una.

Oxhive deja un archivo pequeño en la carpeta, su **marca**. Si un día la unidad no está montada, la carpeta sigue ahí y está vacía. Sin la marca no se escribe nada en ella. Si no, los discos irían a la unidad del sistema, y
desaparecerían de la vista en cuanto volviera la otra.

## Mueve un disco

![La máquina sigue en marcha todo el tiempo mientras se llena el archivo nuevo. Cuando son iguales cambia al nuevo, y se borra el antiguo](img/21-move.svg)

1. En la página de la máquina, en **Disks** (discos), abre el menú del disco y elige **Move…** (mover).
2. Elige dónde. **Move**.
3. Una línea dice cuánto está hecho, y **Cancel** (cancelar) deja el disco donde estaba.

El disco 1 de la tienda, con 42 MiB escritos, se movió en un segundo mientras seguían entrando sus pedidos. No faltó ninguno. Solo se copia lo que está escrito, así que un disco de 1 TiB con 50 GiB escritos tarda lo de 50.

Con la máquina apagada también funciona, incluso con sus instantáneas, y la copia se vuelve a leer y se compara antes de borrar el original. Con la máquina en marcha, QEMU confirma que todo está escrito, y la copia no se vuelve a leer.

> **Cuidado.** Mientras se mueve un disco necesita sitio en los dos lugares. Si la máquina escribe más deprisa de lo que puede la unidad nueva, no termina: hazlo a una hora tranquila.

En todo momento hay un disco bueno. Si se va la luz a medias, Oxhive termina el traslado o lo deshace cuando vuelve, y borra lo que sobró.

## Haz sitio

Cuando a una unidad le queda libre menos de una décima parte, lo dicen la página y los [avisos](70-every-day.md). En el menú de la ubicación, **Free space…** (liberar espacio) reúne lo que se puede hacer:

![El diálogo para liberar espacio, con las máquinas que más ocupan y un botón para liberar o mover cada una](../img/21-free-space.png)

| | Qué hace | Qué cuesta |
|---|---|---|
| **Release** (liberar) | Devuelve lo que borró el sistema de la máquina | Nada. Necesita el [agente invitado](10-machines.md) |
| **Move…** | Lleva un disco a otra ubicación | Tiempo |
| **Volumes without a machine** (volúmenes sin máquina) | En LVM y ZFS, lo que no usa nadie | Mira antes: puede ser la única copia de un disco |
| **Old backups** (copias de seguridad antiguas) | Abre la página de las copias de seguridad | Menos días a los que volver |
| **Installation discs and images** (discos de instalación e imágenes) | Abre su página | Descargarlos otra vez |

Un disco de instalación solo hace falta mientras instalas. En **Images** (imágenes), **Installation discs** (discos de instalación), la columna **Used by** (lo usan) dice qué máquinas lo tienen en el lector, y cuáles lo tendrán **from its next start** (desde su próximo arranque). **Delete…** (borrar) quita el archivo de este nodo.

Si lo tiene una máquina, aunque esté apagada, o una que lo tendrá desde su próximo arranque, la respuesta es **The ISO is assigned to machine 100** (la ISO está asignada a la máquina 100), con el número de la tuya. En la página de esa máquina, en **Disc in the drive** (disco en el lector), pulsa **Change or eject…** (cambiar o expulsar), y bórralo entonces.

Las [instantáneas](24-snapshots.md) también ocupan sitio, en la página de cada máquina.

## Una unidad que se llena

Si no haces nada, se llena. Creamos a propósito una ubicación de 1.5 GiB, movimos allí el disco de los pedidos, y copiamos una película de 1 GB dentro de la máquina. 31 segundos después la máquina estaba **Paused** (en pausa), y su página decía que no queda espacio en la ubicación small para el disco 1, que no se perdió nada, y que hay que liberar espacio ahí o mover el disco a otra ubicación, y después reanudar la máquina:

```text
Paused: there is no space left in location small for disk 1. Nothing was lost. Free some space there, or move the disk to another location, and then resume the machine
```

1. Haz sitio, o pulsa **Move the disk…** (mover el disco) en su página si hay otra ubicación con sitio. Una máquina en pausa también se puede mover.
2. **Resume** (reanudar).

Si sigue sin haber sitio, se vuelve a poner en pausa. Lo probamos, y no pasa nada. Después de hacer sitio, la copia de la película terminó como si no hubiera ocurrido nada. Los pedidos estaban todos, y las fotografías estaban bien. El único rastro es este:

```text
order 106 at 15:21:39
order 107 at 15:21:50
```

El pedido que debía llegar a las 15:21:44 esperó mientras la máquina estaba en pausa.

Quienes usan una máquina en pausa ven que no responde. Todas las máquinas que escriben en esa unidad se ponen en pausa, una detrás de otra, cada una cuando necesita más sitio. Por eso los avisos llegan antes.

## Una unidad que no está

Quitamos la unidad de una ubicación, con la máquina apagada. En unos segundos la página **Storage** decía **Not available** (no disponible), y la máquina no arrancó. El mensaje dice que la ubicación second no está conectada, dónde se la espera, que su marca no está ahí, y que hay que montar su unidad y probar otra vez:

```text
Location second is not connected: it is expected in …/second, and its mark is not there. Mount its drive and try again
```

La carpeta vacía siguió vacía. Cuando volvió la unidad, la ubicación pasó sola a **Ready**. Las máquinas que están en otras ubicaciones no notan nada.

## LVM y ZFS

Estos dos son para quien ya administra con ellos las unidades del nodo. La ubicación no es una carpeta sino un **pool**, y cada disco es un volumen propio, que las herramientas del sistema pueden ver. Necesitan root para crear volúmenes, y Oxhive no
lo tiene, así que un pequeño programa aparte hace solo eso. Hay que decirle qué pools puede tocar:

1. Escríbelos en `/etc/oxhive/volumes.toml`:

   ```toml
   user = "oxhive"

   [[pools]]
   name = "fast"
   lvm = "vg0/thin"        # group/thin-pool

   [[pools]]
   name = "tank"
   zfs = "tank/oxhive"     # never the root of the pool
   ```

2. Mira el resultado, y activa el programa:

   ```sh
   /usr/lib/oxhive/oxhive-volumes check
   systemctl enable --now oxhive-volumes
   ```

3. En **Add location…**, los pools están en **Kind**, como **LVM vg0/thin**.

LVM tiene que ser un **pool fino** (thin pool). Dos avisos son solo de LVM:

- Sus pools finos tienen un pequeño espacio aparte, los metadatos. Si se acaba, el pool entero solo se puede leer. La página avisa al 75%. Amplíalo entonces, con todo en marcha: `lvextend --poolmetadatasize +1G vg0/thin`.
- Cuando un pool está lleno, LVM retiene por defecto las escrituras durante un minuto, y las máquinas parecen congeladas. Con `lvchange --errorwhenfull y vg0/thin` se ponen en pausa al momento, y la página dice por qué.

Esta parte no se probó para este capítulo. Viene de [las pruebas de la página técnica](../../STORAGE.md#what-has-been-tested-with-volumes), en inglés.

Un sistema de archivos de ZFS, o un volumen de LVM con un sistema de archivos que el nodo tiene montado, no necesita nada de esto. Es una carpeta como cualquier otra.

## Quita una

1. Mueve sus discos: el menú de la ubicación dice cuántos hay. También los que están [separados](12-change-while-running.md).
2. **Remove…** (quitar). Oxhive deja de usarla, y lo que hay en la carpeta se queda.
3. Para sacar la unidad, desmóntala. Si el sistema dice que está ocupada, una máquina todavía tiene algo abierto ahí.

## Qué puede ir mal

**Location … is not connected: it is expected in …, and its mark is not there. Mount its drive and try again.** (La ubicación … no está conectada: se la espera en …, y su marca no está ahí. Monta su unidad y prueba otra vez.) La unidad no está montada, o hay otra montada en su lugar. `findmnt /mnt/fast` dice qué hay ahí.

**There are … disks in …: move them to another location first.** (Hay … discos en …: muévelos antes a otra ubicación.) Una ubicación con discos no se puede quitar.

**Not enough free space there: 1066 MiB are needed.** (No hay bastante espacio libre ahí: hacen falta 1066 MiB.) Cuenta lo que tiene escrito el disco y 1 GiB que siempre se deja libre.

**This disk has snapshots, which can only be moved with the machine stopped: shut it down or delete them.** (Este disco tiene instantáneas, que solo se pueden mover con la máquina parada: apágala o bórralas.) QEMU no puede copiar las [instantáneas](24-snapshots.md) de un disco en uso.

**Only … GiB are free. When it fills up, the machines that write there are paused until there is space.** (Solo quedan libres … GiB. Cuando se llene, las máquinas que escriben ahí se ponen en pausa hasta que haya espacio.) Ahora es el buen momento: [Haz sitio](#haz-sitio).

**A drive stopped answering, so the disk stays as it was.** (Una unidad dejó de responder, así que el disco se queda como estaba.) Mira la unidad, o la red que lleva a ella. Después prueba otra vez.

**There is already a location called …** (ya hay una ubicación llamada …) y **That folder is already part of location …** (esa carpeta ya es parte de la ubicación …) dicen lo que significan. Una carpeta es una sola ubicación.

**In … there is 1 volume without a machine. Oxhive does not delete them by itself.** (En … hay 1 volumen sin máquina. Oxhive no los borra por su cuenta.) Solo en LVM y ZFS. Puede venir de una copia antigua de la carpeta de datos. **Volumes without a machine…** los muestra con sus fechas. Si no reconoces uno, déjalo.

## Pruébalo

**1.** No necesitas otra unidad para practicar. Crea una segunda ubicación en una carpeta de la misma unidad, y mueve allí y de vuelta un disco de una máquina en marcha. ¿Lo notó la máquina?

<details><summary>Respuesta</summary>

No debería. Deja en marcha un `ping` hacia ella, o un programa que escriba la hora cada segundo, y busca huecos. Después quita la ubicación: la página no te deja mientras haya un disco en ella.

</details>

**2.** La unidad de las máquinas está al 95%. Tienes una ubicación en la red con mucho sitio, una máquina con un archivo histórico de 400 GiB, y otra con una base de datos de 30. ¿Cuál mueves?

<details><summary>Respuesta</summary>

La del archivo histórico. Libera mucho más, y no nota la espera más larga de la red. La base de datos sí, con cada cambio que confirma. Antes de eso, prueba **Release** con las dos: puede que baste.

</details>

**3.** Después de reiniciar el nodo, una ubicación está **Not available** y tres máquinas no han arrancado. ¿Qué miras, en orden?

<details><summary>Respuesta</summary>

Lo que dice la página de la ubicación. Después si la unidad está montada, con `findmnt`, y si el sistema la ve siquiera, con `lsblk`. Si está y no está montada, mira su línea en `/etc/fstab`. Cuando está montada, la
ubicación vuelve sola, y tú arrancas las máquinas. Si la unidad ha muerto, [restáuralas](31-restore.md) en otra ubicación.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Add location…** | **Storage** | Una carpeta, una unidad de red o un pool | Administrador de todo |
| **Free space…** | Menú de una ubicación | Lo que se puede hacer para tener más sitio | Quien la ve. Cada acción pide su propio permiso |
| **Copy the path** (copiar la ruta) | Menú de una ubicación | Para usarla en un terminal | Quien la ve |
| **Volumes without a machine…** | Menú de una ubicación de LVM o ZFS | Mirarlos, y borrarlos uno a uno | Administrador de todo |
| **Confirmed writes…** (escrituras confirmadas), **User and password…** (usuario y contraseña), **Disconnect…** (desconectar) | Menú de una unidad de red | [Unidades de red](22-network-drives.md) | Administrador de todo |
| **Remove…** | Menú de una ubicación | Dejar de usarla. Solo sin discos, y nunca la carpeta de datos | Administrador de todo |
| **Move…** | Menú de un disco, en la página de su máquina | Llevarlo a otra ubicación. De uno en uno en el nodo | Administrador de la máquina |
| **Cancel** | La misma página, mientras se mueve | El disco se queda donde estaba | Administrador de la máquina |
| **Delete…** | **Images**, **Installation discs** | Borra el archivo de un disco de instalación. No mientras lo tenga una máquina, o lo vaya a tener desde su próximo arranque | Administrador de todo, o un rol que puede gestionar imágenes |
| **Location** | Al crear, importar, restaurar o copiar un disco | Dónde va a estar. Aparece con dos ubicaciones o más | |

Lo que dice cada columna de **Storage**:

| Columna | |
|---|---|
| **State** (estado) | **Ready**, **Needs attention** (necesita atención) o **Not available**. El motivo está encima de la lista |
| **Place** (lugar) | La carpeta, o el servidor y su carpeta |
| **Disks** | Cuántos discos de máquinas hay ahí |
| **Stored** (guardado) | Lo que ocupan ahora |
| **If disks fill up** (si los discos se llenan) | Lo que podrían ocupar, y cuánto de eso no cabría |
| **Free** (libre) | Lo que queda libre en la unidad, para todos los que la usan |

La pestaña **Drives** (unidades) trata de las propias unidades: [La salud de las unidades](23-health-of-the-drives.md).

## Para saber más

- [Ubicaciones de almacenamiento](../../STORAGE.md): qué hay en cada carpeta, cómo sobrevive un traslado a un corte de luz, y qué se probó. En inglés, como la siguiente.
- [La API](../../API.md): `/storage`, `/vms/{id}/disks/{index}/move` y `/isos/{name}`.
- Siguiente: [Unidades de red](22-network-drives.md).
