<!-- made from 82b1d4fd, text 14b6820ac000 -->
# Las ideas del almacenamiento

[English](../20-storage-ideas.md)

Al final de este capítulo sabrás qué ocurre entre una máquina y la unidad: dónde está su disco, cuánto espacio ocupa, cuándo está a salvo lo que guarda, y por
qué algunas unidades la hacen lenta. Aquí no hay botones. Están en los cuatro capítulos siguientes. Necesitas [Las ideas](00-ideas.md), y nada más.

## Un disco es un archivo

Una **unidad** es algo que puedes tocar: un disco duro, un SSD, un NVMe. Un **disco** es lo que una máquina ve como una unidad. Para el nodo es un archivo en
una de sus unidades, con un nombre como `disk-0.qcow2`.

Esto explica casi todo lo que se puede hacer con él. Un archivo se puede copiar: eso es una copia de seguridad. Se puede poner en otra unidad mientras se usa:
eso es mover un disco. Puede recordar cómo estaba: eso es una instantánea.

El archivo tiene el formato **qcow2**, el de QEMU, que otros programas también leen. Dentro están los bloques del disco, y una tabla que dice dónde está cada
uno. En [LVM y ZFS](21-locations.md#lvm-y-zfs), en lugar de un archivo, cada disco es un volumen con el mismo formato dentro.

Una máquina tiene hasta 5 discos. Dos son mejor que uno cuando el sistema y los datos son cosas distintas: puedes restaurar, ampliar o mover los datos sin tocar
el sistema.

## Solo ocupa lo que está escrito

![Un disco de 4 GiB y otro de 2 GiB. Cada uno ocupa solo la parte escrita, y el resto está prometido](img/20-thin.svg)

Cuando creas un disco de 100 GiB, no se toma nada de la unidad. La máquina ve 100 GiB, y el archivo crece a medida que la máquina escribe. Se llama disco
**fino** (thin).

Así que puedes prometer más de lo que tienes. Diez máquinas con discos de 100 GiB caben en una unidad de 500, mientras cada una tenga 30 escritos. Es útil, y
tiene un peligro: todos pueden crecer. Por eso la página **Storage** (almacenamiento) tiene dos cifras junto al espacio libre: **Stored** (guardado), lo que los
discos ocupan ahora, y **If disks fill up** (si los discos se llenan), lo que podrían ocupar. Si la segunda no cabe, dice cuánto sobra.

### Lo que se borra vuelve

Una máquina borra una película. Su sistema de archivos anota que esos bloques están libres, y la unidad no se entera: el archivo del disco es tan grande como
antes. La máquina tiene que decirlo, y la palabra para eso es **discard**, o trim. Casi todos los sistemas Linux lo hacen una vez a la semana, y Windows también
lo hace.

Estas son las cifras del disco 1 de la tienda, del [capítulo de copias de seguridad](30-backups.md#la-primera-a-mano):

| | La máquina ve en uso | El archivo ocupa |
|---|---|---|
| Antes | 20 MiB | 31 MiB |
| Con una película de 300 MB | 306 MiB | 318 MiB |
| Después de borrarla | 20 MiB | 318 MiB |
| Después de `sudo fstrim -v /srv/shop` dentro | 20 MiB | 28 MiB |

**Release unused space** (liberar el espacio sin usar), en el menú de una máquina, lo pide desde la página. Necesita el [agente invitado](10-machines.md) en
la máquina.

> **Conviene saber.** `ls -l` sigue diciendo 318 MiB, porque muestra la longitud del archivo, y ahora el archivo tiene huecos. `du` dice lo que ocupa.

## Cuándo está guardado

![Un programa guarda un archivo, que espera en la memoria de la máquina. Un flush lo envía al disco y a la unidad, y el programa espera](img/20-a-write.svg)

Cuando un programa guarda un archivo, su sistema responde enseguida y lo tiene en la memoria. Lo lleva al disco unos segundos después, junto con otros, porque
así es mucho más rápido. Si se va la luz entre medias, esos segundos se pierden.

Para muchos archivos eso basta. Para un pago, no. Por eso hay una orden que dice "escríbelo ahora, y avísame cuando ya no se pueda perder". Se llama **flush**.
Las bases de datos la dan con cada cambio que confirman.

Oxhive siempre la transmite. Va de la máquina a la unidad, y la respuesta vuelve cuando la unidad dice que ya está ahí. Ningún ajuste de Oxhive cambia esto.
Otras plataformas ofrecen un modo que responde antes, que es rápido y pierde datos confirmados en un corte de luz.

Lo que Oxhive no puede hacer es asegurarse de que el otro lado dice la verdad. Un servidor de la red puede estar configurado para responder antes de haber
escrito. Su dueño lo sabe, y desde el nodo nadie puede verlo. Por eso la página te lo pregunta cuando conectas uno, y **Confirmed writes…** (escrituras
confirmadas), en el menú de esa ubicación, cambia tu respuesta. Es solo una nota, para avisarte: no cambia nada en el servidor ni en cómo escriben las máquinas.
[Unidades de red](22-network-drives.md) dice cómo configurar bien el servidor.

### Es lo que hace lenta a una máquina

Obedecer tiene un precio, y solo depende de la unidad. Dentro de la tienda escribimos 200 trozos de 4 KiB, 800 KiB en total, de dos maneras:

| | Tiempo |
|---|---|
| Sin flush | 0.0015 s |
| Con un flush después de cada trozo | 2.5 s |

El tamaño es el mismo. La segunda tuvo que esperar 200 veces, unas 12 milésimas de segundo cada una. Mide tus propias unidades de la misma manera, dentro de una
máquina:

```sh
dd if=/dev/zero of=test bs=4k count=200 oflag=dsync
rm test
```

El número que hay que mirar no son los megabytes por segundo, que es lo que está escrito en la caja. Es este tiempo, dividido entre 200: la **latencia** de un
flush. Una máquina con una base de datos lo nota más que ninguna otra cosa. Una película no lo nota en absoluto.

Estas son cifras habituales de cada tipo. Sirven para orientarte, no las hemos medido nosotros, y solo cuenta tu propia medida:

| Unidad | Un flush tarda | Va bien para |
|---|---|---|
| Disco duro | Unos 10 ms | Copias de seguridad, películas, archivos antiguos |
| SSD o NVMe para un ordenador de casa | De menos de 1 a varios ms | La mayoría de las máquinas |
| SSD o NVMe para servidores, con protección contra cortes de luz | Menos de 0.1 ms | Bases de datos, muchas máquinas a la vez |
| Unidad de red | Lo de su unidad, y lo de la red, dos veces | Lo que comparten varios nodos |

## Cuando la unidad no puede

Una unidad se llena, se rompe, o está en otro ordenador que no responde. Si a la máquina se le dijera "error", su sistema seguiría como pudiera, con archivos a
medio escribir.

Oxhive hace otra cosa: **pausa** la máquina, con la escritura esperando. Dentro no pasa el tiempo y nadie ve un error. Su página dice qué disco es y qué hacer.
Tú haces sitio, o reparas la conexión, y la reanudas: la escritura se repite, y sigue desde donde estaba.

[Ubicaciones](21-locations.md#una-unidad-que-se-llena) lo muestra con una unidad que llenamos a propósito.

## Copias que no son lo mismo

Tres cosas parecen proteger de lo mismo, y no lo hacen:

| | Un archivo borrado por error | Una unidad que se rompe | El nodo se quema |
|---|---|---|---|
| Dos unidades con lo mismo, un **espejo** o RAID | No: se borra de las dos | Sí | No |
| Una [instantánea](24-snapshots.md) | Sí | No: está en esa unidad | No |
| Una [copia de seguridad](30-backups.md) en otra unidad | Sí | Sí | Solo si esa unidad está en otro lugar |

Un espejo es para que el trabajo siga cuando se rompe una unidad. Una copia de seguridad es para que los datos vuelvan. Si tienes que elegir una cosa, elige la
copia de seguridad. Oxhive hace un espejo de [las unidades del sistema](28-the-drives-of-the-system.md), si le das dos. Los de otras ubicaciones se hacen con el sistema del nodo, o con ZFS, antes de añadirlas.

## Palabras que encontrarás

| Palabra | |
|---|---|
| **VirtIO**, **SATA** | Cómo ve la máquina su disco. VirtIO es más rápido, y Windows necesita un controlador para él. SATA funciona en todas partes |
| **Location** (ubicación) | Un lugar del nodo donde puede haber discos: [Ubicaciones](21-locations.md) |
| **Network drive** (unidad de red) | Un lugar en otro ordenador: [Unidades de red](22-network-drives.md) |
| **IOPS** | Cuántas lecturas y escrituras por segundo. Con las pequeñas que esperan, es 1 dividido entre la latencia |
| **Sistema de archivos** | Lo que da nombres y carpetas a los bloques: ext4, XFS y NTFS son algunos. El nodo tiene uno, y dentro de su disco cada máquina tiene el suyo |

## Qué puede ir mal

**Dentro de la máquina dice que hay 20 GiB libres y el nodo está lleno.** Las dos cosas son ciertas. El espacio de la máquina es una promesa. Libera lo que
borró, o haz sitio en el nodo.

**El nodo está lleno y nadie ha escrito nada.** Mira las instantáneas: cada una guarda lo que ha cambiado desde entonces. Después, las copias de seguridad que
estén en la misma unidad.

**La máquina va lenta, y el procesador no está haciendo nada.** Espera a la unidad. En una máquina Linux, `iostat -x 1` lo muestra: si `w_await` es alto, cada
escritura espera. Mira si otra máquina, o una copia de seguridad, usa la misma unidad a esa hora.

**This needs the guest agent, and there is no guest agent running in it.** (Esto necesita el agente invitado, y no hay ninguno en marcha en ella.) Es la
respuesta de **Release unused space**. Instala el agente, o ejecuta `sudo fstrim -av` dentro.

## Pruébalo

**1.** Una unidad tiene 500 GiB libres. Has creado seis máquinas con un disco de 200 GiB, y cada una tiene 40 escritos. ¿Cuánto queda libre ahora, y qué es lo
peor que puede pasar?

<details><summary>Respuesta</summary>

Quedan libres 260 GiB: 500 menos seis veces 40. Los discos podrían ocupar 1200 GiB, que son 700 de más. Si crecen hasta llenar la unidad, las máquinas que
escriben quedan en pausa hasta que haya sitio. No se rompe nada, y nadie puede trabajar. Así que mira **If disks fill up** antes de que pase.

</details>

**2.** Un programa confirma 100 pedidos por segundo, y da un flush por cada uno. ¿Basta un disco duro?

<details><summary>Respuesta</summary>

Justo, y solo si nadie más lo usa. Con 10 ms para cada flush da tiempo a 100 por segundo, uno detrás de otro. Cualquier otra máquina en esa unidad hace esperar
a los pedidos. Un SSD quita el problema.

</details>

**3.** Mide tu unidad con el `dd` de este capítulo, y otra vez mientras se hace una copia de seguridad. ¿Qué cambia?

<details><summary>Respuesta</summary>

Cada flush espera más, porque la unidad tiene otro cliente. Si las máquinas lo notan, haz que las copias de seguridad vayan a [otra
unidad](30-backups.md#en-otra-unidad), y prográmalas a una hora en la que nadie trabaje.

</details>

## Para saber más

- [Ubicaciones de almacenamiento](../../STORAGE.md#settings-of-the-disks): los ajustes de QEMU que usa Oxhive, y por qué. En inglés.
- Siguiente: [Ubicaciones](21-locations.md).
