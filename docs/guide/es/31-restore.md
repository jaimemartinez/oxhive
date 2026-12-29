<!-- made from c48d90a6, text 955ab8b84ed9 -->
# Restaurar

[English](../31-restore.md)

Al final de este capítulo sabrás qué camino de vuelta conviene a cada desastre, y los habrás usado todos. Necesitas una copia de seguridad:
[Copias de seguridad](30-backups.md) hace una. Si algo está roto ahora, ve directo a [Qué camino](#qué-camino).

> **Conviene saber.** No corras. Mientras piensas, nada empeora si no borras nada. No borres la máquina rota, ni
> sus copias, hasta que funcione la restaurada.

## Qué camino

![Cuatro preguntas llevan a uno de cinco caminos: explorar los archivos, la copia que queda, arrancar sin red, restaurar sobre ella, o como máquina nueva](img/31-which-way.svg)

Haz las cuatro preguntas en orden. Los caminos se diferencian en lo que le ocurre a la máquina que tienes, y en cuánto esperas:

| Camino | Qué le hace a la máquina que tienes | Cuándo puedes usarla |
|---|---|---|
| **Browse files** (explorar los archivos) | Nada | En segundos |
| **Restore…** (restaurar) | Nada. Crea otra | Cuando se ha escrito toda la copia |
| **Start from the backup…** (arrancar desde la copia) | Nada. Crea otra | En segundos, mientras se escribe la copia |
| **Start without network…** (arrancar sin red) | Nada. Crea otra, aislada | En segundos |
| **Restore over the machine…** (restaurar sobre la máquina) | Sus discos se cambian por los de la copia. Los que tenía se conservan hasta que decidas | Cuando se ha escrito todo, o en segundos si lo pides |

Todos están en **Backups** (copias de seguridad), en el menú del final de la fila de cada copia. Una persona con acceso solo a algunas máquinas ve algunos desactivados, con el motivo.

![El menú de una copia, con los caminos para restaurarla en la parte de arriba](../img/31-menu.png)

**¿Qué copia?** La más nueva de antes del daño, y no simplemente la más nueva. Si las facturas se borraron el martes, la copia del miércoles no las
tiene. **Browse files** te deja mirar dentro de varias en un minuto antes de elegir.

Lo que se hizo después de esa copia no está en ella. Piénsalo antes de restaurar sobre nada, porque a veces hacen falta las dos mitades: las facturas antiguas, y
los pedidos de hoy. En ese caso trae solo los archivos.

## La tienda, otra vez

Los ejemplos son de la máquina 100, `shop`, del capítulo anterior. Tiene un disco 0 con su sistema, y un disco 1 con sus datos: un archivo de pedidos que recibe una
línea cada cinco segundos, dos facturas, y fotografías con la lista de sus sumas de comprobación. Así, después de cada camino de vuelta se pueden ver tres cosas: el último pedido dice de qué instante
es la copia, las facturas están o no están, y las sumas dicen si cada fotografía está bien hasta el último bit. Todos los caminos de este capítulo se hicieron con ella, salvo el de los contenedores.

La copia es de las 14:49:09, y su último pedido es el número 71. Alguien ha borrado las facturas.

## Algunos archivos

1. En el menú de la copia, **Browse files**.
2. Arriba están los sistemas de archivos de sus discos. La tienda tiene cuatro: el de su sistema, dos pequeños para arrancar, y `shop`, en el disco 1. El más grande que se puede leer ya
   está abierto.
3. Entra en las carpetas. **Find in this folder** (buscar en esta carpeta) busca nombres solo en la carpeta donde estás.
4. **Download** (descargar) trae un archivo. **Download as zip** (descargar como zip) trae una carpeta, o todo lo que has marcado.

![Los archivos dentro de una copia, con una pestaña para cada sistema de archivos. Hay una factura marcada, y cada archivo tiene su botón para descargarlo](../img/31-files.png)

Para saber que salió bien, abre el archivo. Los pedidos terminaban en el número 71, y las fotografías eran iguales bit a bit.

Después tienes que devolver el archivo a la máquina como harías con cualquier otro: con `scp`, con su carpeta compartida, o como sueles hacerlo. Oxhive no escribe dentro de tu máquina.

Lo que no puede abrir, lo dice. Lee ext2, ext3, ext4, XFS, NTFS y FAT, también dentro de LVM. No lee Btrfs, ZFS, BitLocker, LUKS ni un RAID hecho por el
sistema. Para esos, restaura como máquina nueva y saca de ella los archivos. Los enlaces no se ponen en el zip, y una lista que hay dentro dice cuáles faltan.

> **Cuidado.** Los archivos son los que tenía la máquina. Si ella tenía un virus, ellos también.

## Como máquina nueva

Este es el camino cuando dudas, porque no cambia nada.

1. En el menú de la copia, **Restore…**.
2. Si la máquina ya no está, la nueva recupera su número y su dirección de red, y no se pregunta nada más. Si está, o quieres otra cosa, abre **Another number, address or place** (otro número, dirección o lugar):
   - **Machine ID** (número de la máquina) puede quedarse vacío. Si el número está en uso, se elige uno libre.
   - **Network address** (dirección de red) está explicado abajo. Deja **The one it had** (la que tenía) si esta va a ocupar el lugar de la otra.
   - Con más de una ubicación, **Store disks in** (guardar los discos en) dice dónde. Por defecto, cada disco va adonde estaba.
3. **Restore**. Los dos discos de la tienda, 6 GiB con 1.8 escritos, tardaron unos 25 segundos.

La máquina nueva está apagada, y se llama como la otra. Si ese nombre está en uso, recibe detrás su número: `shop-restored101`. No arranca con el nodo, aunque la
primera sí lo hiciera, para que no aparezcan las dos después de un corte de luz. La excepción es una máquina que recuperó su propio número.

Enciéndela cuando quieras. La tienda volvió con las dos facturas, con sus fotografías bien, y sus pedidos siguieron desde el número 72.

### Dos máquinas que son la misma

La copia cree que es la original. Tiene dentro el mismo nombre, la misma dirección y las mismas claves. Así que mira esto antes de arrancar las dos:

- **La dirección de red** de una tarjeta, su MAC, es lo que usa tu router para dar una dirección a la máquina. Con **The one it had**, todos encuentran a la restaurada como antes. Dos
  con la misma no pueden estar a la vez en el mismo puente. Con **A new one** (una nueva) sí pueden, y muchos sistemas se quedan sin red, porque su configuración nombra la tarjeta por su dirección. Lo
  probamos con Ubuntu 24.04: arrancó, y nadie podía llegar a ella.
- **Los puertos publicados.** Solo una máquina puede tener cada puerto del nodo. La segunda no arranca: `Host port 18222 is in use` (el puerto 18222 del nodo está en uso). Cambia el puerto de una de ellas en sus ajustes.
- **Lo que hace sola.** Una copia que envía correo, cobra tarjetas o habla con otras máquinas lo hace en cuanto arranca. Para mirar sin eso, usa
  [Arrancar sin red](#sin-red).
- **Su TPM.** También se restaura, para que un disco cifrado se abra como antes. Quédate solo con una de las dos.

## En segundos, desde la copia

Un disco de 2 TiB tarda horas en escribirse. La máquina no tiene que esperarlo.

![La máquina escribe en su disco nuevo, que se llena desde la copia. Lo que todavía no ha llegado se lee de la copia, que no se cambia](img/31-from-the-backup.svg)

1. En el menú de la copia, **Start from the backup…**. Los campos son los mismos.
2. **Start** (arrancar). La tienda estaba en marcha 9 segundos después, y su sistema respondió en menos de un minuto y medio.
3. Su página dice cuánto ha llegado. Para la tienda, todo estaba ahí en menos de dos minutos. Entonces no tienes que hacer nada: pasa a ser una máquina como cualquier otra.

Hasta que haya llegado todo:

- Es más lenta. Lo que no ha llegado se trae cuando la máquina lo pide.
- No se puede copiar ni mover, y no recibe copias de seguridad ni instantáneas.
- Esa copia no se puede borrar.
- Si se pierde la unidad de las copias, la máquina se pone en pausa y no se daña. Cuando la copia se puede leer otra vez, sigue sola. Quitamos la carpeta en los primeros
  segundos: la máquina se detuvo después de medio minuto, volvió 3 segundos después que la carpeta, y todas las fotografías estaban bien.

Mientras tanto puedes apagarla y arrancarla. Los discos siguen llegando.

## Sobre la máquina

La máquina está ahí, y lo que hay dentro está mal: una actualización que salió mal, una base de datos que alguien vació. Quieres la misma máquina, con su número, su
lugar en las listas y su red, como estaba ayer.

![Los discos de la copia se escriben junto a los de la máquina, que se apartan enteros. La arrancas, miras y decides](img/31-over.svg)

1. En el menú de la copia, **Restore over the machine…**. Si la máquina está en marcha, antes se apaga.
2. Elige **All its disks** (todos sus discos), u **Only these disks** (solo estos discos) y marca cuáles. En la tienda, el disco 1 tiene los datos. Restaurar solo ese deja el sistema como está.
3. **Start it now, in seconds** (arrancarla ahora, en segundos) hace lo mismo que en la sección anterior. Sin eso, primero se escribe todo y la máquina se queda apagada.
4. **Restore**, o **Shut down and restore** (apagar y restaurar) si está en marcha. Si en dos minutos su sistema no se ha apagado, no se restaura nada, y el mismo botón ofrece cortarle la corriente.

![El diálogo para restaurar sobre una máquina, con todos sus discos o solo algunos](../img/31-restore-over.png)

Hasta que los discos nuevos están completos, la máquina no se ha tocado. Puedes pulsar **Cancel** (cancelar) y está como estaba. Cancelamos una a la mitad, y los archivos de sus discos eran iguales bit a bit. Para la tienda tardó 19 segundos.

Ahora arráncala y mira. Su página te pide que decidas:

![La página de una máquina que se restauró y está apagada, con los botones para quedarte con ella o para volver atrás](../img/31-decide.png)

- **Keep the restored one…** (quedarte con la restaurada) borra para siempre lo que tenía antes.
- **Go back…** (volver atrás) la deja otra vez como estaba antes de restaurar. La máquina tiene que estar apagada. Lo que hizo desde la restauración se pierde.

En nuestra prueba hicimos las dos cosas. Después de restaurar todos los discos, el último pedido era el 71 y las facturas habían vuelto. Después de **Go back**, los pedidos eran otra vez los de la máquina que alguien había roto, sin sus facturas. Después
restauramos solo el disco 1: las facturas habían vuelto, y un archivo que acabábamos de escribir en el disco del sistema seguía ahí.

> **Cuidado.** Hasta que decidas, los dos ocupan espacio, la máquina no se puede restaurar otra vez, y no se mueve a otro nodo. Decide el mismo día.

Lo que conserva es su número, su nombre, su red, sus procesadores y su memoria, como están ahora. Volver atrás no deshace los cambios de esos ajustes que hiciste después. Sí
recupera el firmware, Secure Boot (arranque seguro) y el TPM de antes, porque los discos dependen de ellos.

Sus instantáneas se apartan con sus discos cuando los restauras todos. Si solo restauras algunos discos, no puede haber instantáneas, porque cada una es de todos los discos en el mismo instante.

## Sin red

Cuando no sabes qué hay dentro de la copia, mira antes de conectarla. Un intruso puede llevar ahí semanas. También sirve para revisar la copia de una
máquina que envía correo.

1. En el menú de la copia, **Start without network…**. Arranca en segundos, como antes, y no tiene ninguna tarjeta de red.
2. Mírala desde su pantalla en el navegador: [La pantalla y el teclado](14-screen-and-keyboard.md).
3. Cuando lo tengas claro, apágala y pulsa **Connect to its networks…** (conectar a sus redes) en su página. Recupera sus tarjetas la próxima vez que arranca. Ninguna otra cosa se las devuelve.

[Después de un ataque](34-after-an-attack.md) dice qué buscar, y cómo saber qué copia es de antes.

## Se borró la máquina

Sus copias siguen ahí. Borrar una máquina no las borra.

1. En **Backups**, busca la más nueva. Su fila tiene el número y el nombre que tenía la máquina.
2. **Restore…**, con **Machine ID** vacío. Borramos la máquina 100 y volvió con su número, su nombre y su dirección de red.
3. Comprueba que arranca con el nodo si debe, su [cortafuegos](43-firewall.md), su [alta disponibilidad](62-high-availability.md) y quién tiene [acceso](50-people-and-roles.md) a ella.
4. Haz ahora una copia de ella.

El cuarto paso importa. Para Oxhive esta es otra máquina, con una identidad propia, para que las copias de dos máquinas distintas no se mezclen nunca. Las copias antiguas se quedan hasta que las borres, y
con ellas no se ofrece **Restore over the machine…**.

## Se perdió el nodo

El ordenador no arranca, o lo robaron. Tienes otra unidad u otro lugar con un repositorio, y el papel con la clave de recuperación. Basta con cualquier ordenador con Oxhive.

1. Instala Oxhive en el otro ordenador y conecta la unidad con las copias: [Instalarlo](01-install.md).
2. Escribe la clave de recuperación en un archivo que solo pueda leer el servicio, y da al servidor ese archivo y la carpeta de las copias. Las órdenes son las de
   [Cifradas](30-backups.md#cifradas), con la clave de recuperación donde estaba la frase de contraseña. **No pulses Create…** (crear): el repositorio ya existe.
3. En **Backups** está la lista, con todas las máquinas que tiene. Restaura primero lo que necesitan los demás: la que da nombres y direcciones a la red, después las bases de datos, después el resto.
4. Para cada una, **Start from the backup…** si hay prisa, o **Restore…** si no la hay. Para decidirlo con calma, antes, está [un plan](35-a-plan-of-backups.md).

Lo hicimos con un servidor nuevo, vacío, que nunca había visto la máquina. Apareció la lista con todas sus copias. La máquina estaba en marcha 2 segundos después de pedirlo, con su número, su nombre y su dirección de red, y
respondió en dos minutos, con sus facturas y sus fotografías bien.

Lo que no viene con una copia es lo que es del nodo y no de la máquina: los usuarios, las redes, las ubicaciones de almacenamiento y las reglas. Si la máquina usaba una red que no está en el nodo
nuevo, crea una con el mismo nombre, o elige otra en sus ajustes. [Un plan de copias de seguridad](35-a-plan-of-backups.md) tiene una hoja para apuntar estas cosas de antemano.

Si tu copia está en otro servidor o en la nube, [Copias lejos](32-far-copies.md) dice cómo conectar a ella el nodo nuevo.

### Sin Oxhive

Puede llegar el día en que no haya ningún Oxhive. El programa `oxhive-backup` es un solo archivo que no necesita nada más. Guarda una copia de él junto con el papel.

```sh
# What there is
oxhive-backup --repo /mnt/backups --key-file paper.key list

# The settings that the machine had: processors, memory, cards, disks
oxhive-backup --repo /mnt/backups --key-file paper.key config 1798210157-18852e1ceb045da6

# One disk, as a file that any other program can use
oxhive-backup --repo /mnt/backups --key-file paper.key extract 1798210157-18852e1ceb045da6 disk-1 shop.raw
```

`shop.raw` es el disco, byte a byte, sin ningún formato nuestro. `qemu-system-x86_64` arranca una máquina con él, otras plataformas lo importan, y Linux puede leer sus archivos. Su tamaño es el del disco, aquí 2 GiB,
y solo ocupa 32 MiB, porque la parte vacía no se escribe. Esto lee un archivo de un disco que no tiene particiones, como el de la tienda, sin montar nada:

```sh
debugfs -R 'cat orders.txt' shop.raw | tail -1
```

```text
order 70 at 14:49:04
```

Falta el pedido 71, y está en la copia. La máquina estaba en marcha, y sus últimos segundos están en el **diario** (journal) del sistema de archivos: la lista de lo que estaba a punto de escribirse, que el sistema aplica cuando
arranca. `debugfs` no lo aplica, y **Browse files** sí. Con el disco en una máquina, o montado, también está.

## Un contenedor

En el menú de la copia de un contenedor solo está **Restore…**. Crea un contenedor nuevo con sus volúmenes. Si el de antes sigue ahí, no se toca: el nuevo se llama `db-restored` y un número, y sus volúmenes también. Los
valores de sus secretos no están en las copias: escríbelos otra vez antes de arrancarlo. [Contenedores](18-containers.md) trata de ellos.

## Qué puede ir mal

**The machine must be stopped to do this.** (La máquina tiene que estar parada para hacer esto.) Apágala antes. Si no responde, **Force stop** (forzar la parada): cuando restauras sobre ella, lo que tenía pendiente no sirve de nada.

**The machine has snapshots, which are of all its disks at once. Delete them first, or restore the whole machine: they are then set aside with it.** (La máquina tiene instantáneas, que son de todos sus discos a la vez. Bórralas antes, o restaura la máquina entera: entonces se apartan con ella.) Pediste solo algunos
discos. Si las instantáneas todavía te sirven, restaura como máquina nueva y copia los datos.

**Restore cancelled. The machine is as it was.** (Restauración cancelada. La máquina está como estaba.) Alguien pulsó **Cancel**.

**Host port … is in use.** (El puerto … del nodo está en uso.) La original, u otra, tiene publicado ese puerto. Mira [Dos máquinas que son la misma](#dos-máquinas-que-son-la-misma).

**There is nothing to decide: this machine was not restored, or it was already decided.** (No hay nada que decidir: esta máquina no se restauró, o ya se decidió.) Alguien pulsó el botón antes que tú. **Activity** (actividad) dice quién.

**Paused: it is still running from its backup, which cannot be read now (…). Nothing was lost, and it goes on by itself as soon as the backup can be read.** (En pausa: todavía funciona desde su copia, que ahora no se puede leer (…). No se perdió nada, y sigue sola en cuanto se pueda leer la copia.) Monta la unidad de las copias, o recupera la red que lleva a
ellas. No fuerces la parada de la máquina: está esperando.

**Una copia que no se puede borrar**, con una máquina que todavía funciona desde ella. Espera a que hayan llegado sus discos.

**Location nas does not have enough free space: the backup writes 3.0 GiB and 407 MiB are free, so 2.6 GiB more are needed. Nothing was written.** (La ubicación nas no tiene bastante espacio libre: la copia escribe 3.0 GiB y hay 407 MiB libres, así que hacen falta 2.6 GiB más. No se escribió nada.) Una restauración necesita sitio para todo lo que hay escrito en los discos, y restaurar sobre una máquina lo necesita además de lo que ya hay.
Elige otra ubicación, o [haz sitio](21-locations.md#haz-sitio).

**Location nas filled up while the backup was being written: 1.2 GiB more are needed. Nothing was left behind.** (La ubicación nas se llenó mientras se escribía la copia: hacen falta 1.2 GiB más. No quedó nada.) Había sitio cuando empezó, y otra cosa lo usó mientras tanto. El remedio es el mismo. Si era sobre una máquina, termina con **The machine is as it was** (la máquina está como estaba).

**Arranca, y se está reparando su sistema de archivos.** Se copió en marcha y sin el agente invitado, así que para su sistema es el arranque después de un corte de luz. Es normal. Si una base de datos no arranca,
busca el volcado que hizo la noche anterior.

**Arranca, y no tiene red.** Elegiste una dirección de red nueva, o su red no existe en este nodo. Mira sus tarjetas en **Network** (red), en su página.

## Pruébalo

Haz esto con una máquina que puedas perder. Una hora ahora vale más que el mejor plan.

**1.** Escribe la fecha en un archivo dentro de la máquina y haz una copia. Borra el archivo. Recupéralo sin restaurar la máquina.

<details><summary>Respuesta</summary>

**Browse files**, elige el sistema de archivos, ve a la carpeta y **Download**. Si no está, ¿estaba guardado cuando se hizo la copia? Un archivo escrito un segundo antes puede seguir
en la memoria de la máquina. `sync`, dentro de ella, escribe lo pendiente. El agente invitado lo hace por ti en cada copia.

</details>

**2.** Restaura la máquina sobre sí misma, arráncala, escribe otro archivo dentro, y vuelve atrás. ¿Cuál de los dos archivos está?

<details><summary>Respuesta</summary>

Ni el segundo ni nada de lo que hiciste después de restaurar: volver atrás trae los discos de antes de la restauración. El primer archivo solo está si estaba antes de que restauraras.

</details>

**3.** Es viernes, las 18:00. La base de datos de la tienda se vació por error a las 16:30, y la gente siguió escribiendo pedidos en ella, vacía como estaba. Las últimas copias son de hoy a las 12:00 y de ayer a las 12:00. Los pedidos también están en papel. ¿Qué
haces, y en qué orden?

<details><summary>Respuesta</summary>

La copia buena es la de hoy a las 12:00, porque el daño llegó después. Hay seis horas que no están en ella, y son de dos tipos:

- De 12:00 a 16:30, los pedidos se borraron con lo demás. Solo están en papel.
- De 16:30 a 18:00, se escribieron en la base de datos vaciada. Están en papel, y también en el disco que la máquina tiene ahora.

Así que primero apaga la máquina, para que nadie siga escribiendo. Después **Restore over the machine**, solo el disco de los datos, con **Start it now**. Mira el último pedido: debería ser de las 12:00.

No pulses todavía **Keep the restored one…**, porque borra lo que se apartó, y ahí están los pedidos posteriores a las 16:30. Puede que baste con el papel. Si no, míralos en la máquina: apágala, **Go back**, arráncala, saca de ella una copia de esos
pedidos, y restaura otra vez. Es más rápido sacar esa copia antes de restaurar, si se te ocurre.

Cuando estén dentro las seis horas, **Keep the restored one…**. Y el lunes, piensa si basta con una copia al día: [Un plan de copias de seguridad](35-a-plan-of-backups.md).

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Browse files** | Menú de una copia | Mirar y descargar. Solo desde el primer repositorio, no desde una segunda copia | Operador de la máquina |
| **Restore…** | Menú de una copia | Una máquina o un contenedor nuevos | Operador de todo |
| **Start from the backup…** | Menú de una copia | Una máquina nueva que está en marcha enseguida. No es para contenedores | Operador de todo. Un rol tuyo necesita además **Start, stop and pause** (arrancar, parar y pausar) |
| **Start without network…** | Menú de una copia | Lo mismo, sin sus tarjetas de red | Operador de todo |
| **Connect to its networks…** | Página de una máquina que se arrancó sin red | Le devuelve sus tarjetas. Tiene que estar apagada | Administrador de la máquina |
| **Restore over the machine…** | Menú de una copia, si su máquina está ahí | Entera o algunos discos. Si está en marcha, antes se apaga | Administrador de la máquina |
| **Cancel** | Página de la máquina, mientras se restaura | Está como estaba | Operador de la máquina |
| **Keep the restored one…**, **Go back…** | Página de la máquina, después | Decidir qué se queda | Administrador de la máquina |
| **Test restore** (prueba de restauración) | Menú de una copia | [Copias de seguridad](30-backups.md#es-buena) | Operador de todo |

Y los campos de sus diálogos:

| Campo | |
|---|---|
| **Machine ID** | De 100 a 999999. Vacío es automático |
| **Network address** | **The one it had** o **A new one**, para todas sus tarjetas |
| **Store disks in** | Una ubicación para todos, o **Where they were** (donde estaban). Está ahí con dos ubicaciones o más |
| **All its disks**, **Only these disks** | Qué se restaura sobre la máquina. Solo los discos que estaban en ella cuando se hizo la copia |
| **Start it now, in seconds** | Funciona desde la copia mientras llegan sus discos. Necesita además **Start, stop and pause** (arrancar, parar y pausar) |

## Para saber más

- [Protección de los datos](../../PROTECTION.md): cómo se hace cada camino por dentro, y por qué un corte de luz a la mitad no deja una mezcla. En inglés, como las dos siguientes.
- [El repositorio](../../../crates/oxhive-backup/README.md): todas las órdenes de `oxhive-backup`.
- [La API](../../API.md#backups), para restaurar desde un programa.
- Siguiente: [Copias lejos](32-far-copies.md).
