<!-- made from 721791a3, text 8ddc902440d7 -->
# Unidades de red

[English](../22-network-drives.md)

Al final de este capítulo los discos de tus máquinas podrán estar en otro ordenador, y sabrás qué ocurre cuando ese ordenador no responde. Necesitas haber leído
[Ubicaciones](21-locations.md), un servidor con sitio para ellos, y permiso para cambiar sus ajustes.

## Por qué, y a qué precio

Una unidad en la red hace dos cosas que una dentro del nodo no puede:

- **Varios nodos ven el mismo disco.** Una máquina pasa de uno a otro [en segundos, sin copiar sus discos](61-moving-machines.md), y con la [alta disponibilidad](62-high-availability.md) otro nodo puede arrancarla cuando muere el primero.
- **Puede ser grande, y crecer**, sin abrir ningún nodo.

Y pide algo a cambio. Cada cosa que una máquina [guarda con certeza](20-storage-ideas.md) va por la red y vuelve. Y todo depende de un ordenador más y de un cable más: si ese servidor se para, se paran todas las máquinas que tienen un disco ahí. Un solo servidor
para toda la empresa no es más seguro que una unidad en cada nodo. Es más cómodo.

No sustituye a las [copias de seguridad](30-backups.md). Tienen que estar en otro lugar, no en el mismo servidor.

## Dos tipos

![Una carpeta compartida tiene archivos y sirve a varios nodos a la vez. Una unidad de bloques es de un solo nodo cada vez, y al segundo se le rechaza](img/22-two-kinds.svg)

| | Qué es | Nodos | Cuándo |
|---|---|---|---|
| **NFS** | Una carpeta compartida, habitual en Linux y en los equipos de almacenamiento | Varios a la vez | La primera opción. La única para mover máquinas sin copiar y para la alta disponibilidad |
| **SMB** | La carpeta compartida de Windows, con usuario y contraseña | Normalmente uno | Ya la tienes, y no tienes otra cosa |
| **iSCSI** | Una unidad entera, prestada por la red | **Uno cada vez** | Tu equipo de almacenamiento solo ofrece esto, o quieres la unidad para un solo nodo |
| **NVMe over TCP** (NVMe sobre TCP) | La misma idea, más nueva y con menos espera | **Uno cada vez** | Los dos lados lo tienen, con una red rápida |

Por qué solo uno: en una carpeta compartida, el servidor decide quién escribe y dónde. Una unidad de bloques no tiene a nadie que decida. Dos nodos que escribieran en ella a la vez la destruirían en un momento, así que Oxhive escribe el nombre del nodo en la unidad, y el kernel rechaza al segundo.

Ninguna oculta lo que pasa por la red. NFS, iSCSI y NVMe tampoco te preguntan quién eres de una manera que un vecino no pueda imitar. Usa una [red que sea solo para el almacenamiento](42-networks-between-nodes.md), donde no se conecte ninguna máquina ni ninguna visita.

## La pregunta que hace la página

![Con async, el servidor dice que está guardado cuando solo está en su memoria. Con sync, cuando está en su unidad](img/22-sync.svg)

A un servidor NFS se le puede decir que responda antes de haber escrito. Parece mucho más rápido, y miente: si se le va la luz, las máquinas pierden lo que habían guardado, y puede que sus bases de datos no se abran. En una prueba, de 40 escrituras que el servidor había confirmado, con `sync` su unidad tenía las 40. Con `async`, ninguna.

El nodo no puede ver cuál de las dos es. Por eso la página pregunta **Does the server keep what it confirms if its power goes?** (¿guarda el servidor lo que confirma si se le va la luz?), y tienes que ir a mirarlo en el servidor.

Los demás tipos tienen el mismo problema con otro nombre. Muchos servidores dicen que algo está escrito cuando solo está en su memoria. Lo que se pierde entonces es poco, lo último que guardaron las máquinas, y nadie recibe un error. Por eso para ellos la página pregunta lo mismo con otras respuestas:

| | Significa | Respuestas |
|---|---|---|
| **NFS** | Su línea en `/etc/exports` dice `sync` | **Yes, it says sync** (sí, dice sync), **No, it says async** (no, dice async), **I do not know** (no lo sé) |
| **SMB**, **iSCSI**, **NVMe over TCP** | Una batería protege su memoria, o no usa ninguna | **Yes, a battery protects its memory, or it uses none** (sí, una batería protege su memoria, o no usa ninguna), **No, it is an ordinary computer or a small NAS** (no, es un ordenador corriente o un NAS pequeño), **I do not know** |

No se pregunta por una unidad de bloques que dice ella misma que no tiene esa memoria.

## Prepara el servidor

Esto es para un servidor Linux que llamamos `nas.example.com`, con tus nodos en la red 192.0.2.0/24. Si el tuyo es un equipo de almacenamiento, su página tiene las mismas cosas con otros nombres.

**NFS.** Primero, en el nodo, el número del usuario que va a escribir ahí:

```sh
id -u oxhive
```

En el servidor, con ese número, aquí 996:

```sh
sudo apt install nfs-kernel-server
sudo install -d -o 996 -g 996 -m 700 /export/machines

# Add the line of the next block
sudoedit /etc/exports
sudo exportfs -ra
sudo exportfs -v
```

```text
/export/machines 192.0.2.0/24(rw,sync,no_subtree_check)
```

`exportfs -v` muestra lo que está en uso: busca ahí `sync`. Quien pueda usar una dirección de esa red puede escribir en la carpeta, así que no escribas una más amplia de lo que necesitas.

Si la van a compartir varios nodos, mira el número en todos ellos. Tiene que ser el mismo. Si no lo es, el servidor tiene que darles a todos el mismo, con `all_squash,anonuid=996,anongid=996` en esa línea.

**SMB.** Crea una carpeta compartida y un usuario **solo para esto**, que pueda escribir en ella y en ningún otro sitio. Tiene que hablar SMB 3.

**iSCSI y NVMe.** Crea una unidad, o un destino (target) con una, a la que solo puedan llegar tus nodos. Apunta su nombre, como `iqn.2024-01.com.example:machines` o `nqn.2024-01.com.example:machines`, y su número.

## Conéctala

Antes, cada nodo necesita un nombre de equipo propio, el que dice `hostnamectl`. Un servidor NFS los conoce por él. Dos nodos instalados desde la misma imagen se llaman a menudo igual, y para el servidor serían uno solo. La página **Nodes** (nodos) avisa de ello.

1. En **Storage** (almacenamiento), pulsa **Add location…** (añadir ubicación). **Name** (nombre): `nas`.
2. **Kind** (tipo): **Network drive (NFS)** (unidad de red).
3. **Server** (servidor): `nas.example.com`. **Folder in the server** (carpeta en el servidor): `/export/machines`.
4. **Does the server keep what it confirms if its power goes?**: **Yes, it says sync**, si lo viste. Si no lo viste, di **I do not know**: la página te lo recordará.
5. **Add** (añadir).

Monta la unidad, escribe su marca, y la ubicación queda **Ready** (lista). No se borra nada de lo que había en la carpeta. No necesitas `fstab` ni `systemctl edit`: esta la conecta Oxhive, y la vuelve a conectar después de cada reinicio. En otro nodo, repítelo allí, con el mismo servidor y la misma carpeta.

Con **SMB** están **Shared folder** (carpeta compartida), **User** (usuario), **Domain** (dominio) si lo hay, y **Password** (contraseña). La contraseña se queda en el nodo, en un archivo que solo puede leer root y que no está cifrado, porque el nodo tiene que conectarse solo después de un reinicio. Por eso el usuario debería ser solo para esto. **User and
password…** (usuario y contraseña), en el menú, la cambia. Para antes sus máquinas. Ahí está también la pregunta sobre lo que guarda el servidor, con las respuestas de la segunda fila.

### Una unidad de bloques

1. **Kind**: **Drive of a server (iSCSI)** (unidad de un servidor) o **Drive of a server (NVMe over TCP)**. iSCSI necesita `apt update && apt install open-iscsi` en el nodo. NVMe no necesita nada más.
2. **Server**, **Target** (destino) y **Number of the drive** (número de la unidad), que suele ser 0 con iSCSI y 1 con NVMe. Con iSCSI, también **User** y **Password** si los pide.
3. Pulsa **Look** (mirar). Todavía no se escribe nada. La página dice qué hay en la unidad:

| Dice | Significa | Qué hacer |
|---|---|---|
| Que parece vacía | Donde miró solo hay ceros | Marca **Prepare it. If there was something in it, it is lost** (prepararla; si había algo en ella, se pierde), y **Add** |
| Que no está vacía, y qué tiene | Tiene archivos o particiones de alguien | Para. ¿Es la unidad que crees? Seguir es borrarla: marca **Erase everything in it. This cannot be undone** (borrar todo lo que hay en ella; no se puede deshacer), y **Erase and add** (borrar y añadir) |
| Que la preparó Oxhive | Tiene discos de máquinas | **Add**. Lo que hay en ella se queda |
| Que un nodo la tiene conectada, o no la dejó bien | Puede que ese nodo esté escribiendo ahora | Ve a ese nodo. Si funciona, desconecta la unidad allí. Solo si está apagado, marca la casilla |

> **Cuidado.** Lo último es tan serio como lo primero. La casilla dice que te aseguraste de que el otro nodo está apagado. El kernel también mira antes de seguir, y puede tardar de 20 segundos a 12 minutos. La página dice cuánto como máximo.

Si la unidad usa una memoria propia, la página también pregunta aquí qué guarda el servidor. Cuando no respondes que sí, ofrece lo que viene ahora.

### Escribir con seguridad

Si el servidor de una unidad de bloques puede perder lo que confirmó, hay dos salidas. Una está en el servidor: una batería para su memoria, o no usarla. La otra está aquí, en **Write safely…** (escribir con seguridad), en el menú de la ubicación y junto a su aviso. Entonces se pide al servidor que
guarde cada escritura antes de que se le diga a la máquina que está guardada.

1. Lee el diálogo. Dice lo que cuesta, y lo que se podría hacer en el servidor en su lugar.
2. Mira el espacio. Cada disco ocupa todo su tamaño desde el principio, y mientras se vuelve a escribir un disco hay dos.
3. **Write safely**. Los discos que están ahí se vuelven a escribir de uno en uno, y sus máquinas pueden seguir en marcha.

Un disco con instantáneas, o enlazado a una plantilla, no se puede escribir así. Se queda como está, y la página lo nombra y dice por qué. Cuando hayas borrado las instantáneas, o separado el disco de su plantilla, abre otra vez **Write safely…** y pulsa **Write those that are left** (escribir los que quedan). Para dejarlo, marca ahí **Stop writing safely here** (dejar de escribir con seguridad aquí): cada máquina cambia cuando vuelve a arrancar.

Es más lento para una máquina que nunca pide que se guarden sus escrituras, y más rápido para una que lo pide cada vez, como hace una base de datos. La [página técnica](../../STORAGE.md#write-safely) tiene las cifras.

### Otra carpeta de NFS, montada a mano

La página conecta las unidades para los discos. Para otra cosa, como una [carpeta para las máquinas](17-folders-of-the-node.md), la montas tú en el nodo:

```sh
apt update
apt install -y nfs-common
mkdir -p /srv/photos
echo 'nas.example.com:/export/photos /srv/photos nfs4 nofail,_netdev 0 0' >> /etc/fstab
systemctl daemon-reload
mount /srv/photos
```

Mientras instala, `apt` dice que `rpcbind` está bloqueado (*masked*). Es como tiene que ser. `nfs4` también importa. Con NFS 3 es el servidor el que llama al nodo, y el nodo tendría que abrir a la red el puerto 111 y otros, así que viene con ellos cerrados. Si tu servidor solo tiene NFS 3, [NFS montado a mano](../../STORAGE.md#nfs-mounted-by-hand) dice cómo abrirlos, y solo para ese servidor.

## Cuando el servidor no responde

Tarde o temprano alguien desenchufará ese cable. Lo que ocurre, en orden:

1. La ubicación pasa a **Not available** (no disponible) en unos segundos. El resto de la página funciona, y también las máquinas que tienen sus discos en otros lugares.
2. Las máquinas con un disco ahí siguen hasta que lo necesitan. Entonces esperan, congeladas. Mientras esperan no se pierde nada.
3. Cuando vuelve el servidor, se escribe lo que estaba esperando, y siguen. Normalmente eso es todo.

A veces, con NFS, una máquina sigue **Paused** (en pausa) cuando el servidor ya ha vuelto. El servidor da a cada nodo un bloqueo sobre los discos que usa, y si durante un tiempo no sabe nada del nodo puede olvidarlos. No hay una duración del corte que sea inofensiva con seguridad: lo hemos visto después de 30 segundos, y no lo hemos visto después de 400.
Su página dice qué hacer: que la unidad del disco 0 devolvió un error, que compruebes esa unidad y su conexión, y que después fuerces la parada de la máquina y la arranques. Lo que su sistema estaba guardando en los últimos momentos puede perderse, como en un corte de luz, y lo que ya está en la unidad se queda. No se reanuda, porque la unidad puede haber olvidado algo que su sistema cree guardado, y nadie se lo diría:

```text
Paused: the drive of disk 0, in location nas, returned an error. Check that drive and its connection. Then stop the machine by force and start it. What its system was saving in the last moments may be lost, as in a power cut. What is already on the drive stays. It is not resumed, because the drive may have forgotten something that its system believes saved, and nobody would tell it
```

1. Mira si la ubicación vuelve a estar **Ready**.
2. Pulsa **Force stop and start…** (forzar la parada y arrancar). **Resume** (reanudar) no se puede pulsar.

Una máquina protegida por la [alta disponibilidad](62-high-availability.md) lo hace sola, en cuanto responde la unidad.

Una máquina que en ese momento no escribía nada sigue como **Running** (en marcha), pero puede haber perdido también sus bloqueos. Entonces la ubicación dice que su servidor olvidó los bloqueos de este nodo, y qué máquinas pueden tener ahora sus discos sin ninguno. Hasta que cada una se pare a la fuerza y arranque otra vez, u otro nodo vea que sus discos están bloqueados, no se mueve a otro nodo sin sus discos, y ningún otro nodo la arranca:

```text
Its server forgot the locks of this node, and the disks of these machines may have none now: web (100). Until each one is stopped by force and started again, or another node sees that its disks are locked, it does not move to another node without its disks and no other node starts it
```

Oxhive pregunta cada minuto a los otros nodos si ven los bloqueos, y la frase desaparece si los ven. Si se queda, elige un buen momento, pulsa **Force stop** (forzar la parada) en cada una de esas máquinas y arráncala. El resto de la ubicación funciona mientras tanto.

Cuando lo que hay en la unidad son las copias de seguridad y no discos, mira [Copias lejos](32-far-copies.md#qué-puede-ir-mal).

### Cuando muere un nodo

Si el otro intenta arrancar su máquina enseguida, el servidor dice que no: para él, el primer nodo todavía tiene el disco. Hace bien en negarse. Lo olvida después de unos 90 segundos, y entonces la máquina arranca. Si el nodo solo se quedó sin red, él mismo devuelve el disco un rato después de que vuelva la red. La [alta disponibilidad](62-high-availability.md) lo sabe, y espera.

## Desconéctala

1. Mueve sus discos a otra ubicación. El menú dice cuántos hay.
2. **Disconnect…** (desconectar). Antes se escribe todo lo pendiente. Si el servidor no responde, no se hace, y la unidad se queda: espera a que vuelva.
3. Si el servidor se ha ido para siempre, el diálogo tiene otra casilla, **Its server is gone for good** (su servidor se ha ido para siempre). Lo que no le había llegado puede perderse.

Con NVMe, piénsalo dos veces antes de dejar atrás un servidor que puede volver. Puede que el kernel no suelte la unidad, y entonces hay que reiniciar el nodo antes de poder usarla otra vez.

## Qué puede ir mal

**… cannot be reached: nobody answers on port 2049.** (No se puede llegar a …: nadie responde en el puerto 2049.) El servidor está apagado, hay un cortafuegos entre los dos, o el servicio no está instalado. Los puertos son 2049 para NFS, 445 para SMB, 3260 para iSCSI y 4420 para NVMe.

**… does not share /export/…** (… no comparte /export/…) La carpeta no está en `/etc/exports`, o no se ejecutó `sudo exportfs -ra`.

**… does not let this node use that folder: add the address of this node to those allowed there.** (… no deja que este nodo use esa carpeta: añade la dirección de este nodo a las permitidas allí.) La red de esa línea no contiene la dirección con la que llega el nodo. Un nodo con varias tarjetas puede llegar por otra.

**It was connected, but this node may not write there.** (Se conectó, pero este nodo no puede escribir ahí.) La carpeta es de otro usuario. El mensaje tiene el número que necesita.

**… does not speak NFS 4.** (… no habla NFS 4.) o **… does not speak SMB 3, and older versions are not safe.** (… no habla SMB 3, y las versiones más antiguas no son seguras.) El servidor es antiguo, o está desactivado en sus ajustes. Las versiones más antiguas se rechazan a propósito.

**… does not accept that user and password, or does not let them use that folder.** (… no acepta ese usuario y esa contraseña, o no les deja usar esa carpeta.) Pruébalos desde otro ordenador.

**… its server answers, and gives no locks yet.** (… su servidor responde, y todavía no da bloqueos.) Un servidor NFS que acaba de arrancar no da ninguno durante un máximo de 90 segundos, para que los nodos que los tenían puedan pedirlos otra vez. Espera: se conecta en cuanto los da. Después de 2 minutos se deja desconectada, porque sin bloqueos dos nodos podrían escribir en el mismo disco. Entonces mira el servidor.

**iscsiadm is not installed on this node** (iscsiadm no está instalado en este nodo), o **the kernel of this node does not have NVMe over TCP.** (El kernel de este nodo no tiene NVMe sobre TCP.) Mira [Una unidad de bloques](#una-unidad-de-bloques).

**What is in that drive changed since it was looked at: look again.** (Lo que hay en esa unidad cambió desde que se miró: mira otra vez.) Alguien más está escribiendo en ella. Averigua quién antes de seguir.

**Nobody has said whether its server confirms writes only when they are on its drive (sync).** (Nadie ha dicho si su servidor confirma las escrituras solo cuando están en su unidad.) Respondiste que no lo sabes. Mira el servidor, y después **Confirmed writes…** (escrituras confirmadas) en el menú. Si respondiste que dice `async`, el aviso empieza por **Its server confirms writes before they are on its drive (async)** (su servidor confirma las escrituras antes de que estén en su unidad), y el remedio es cambiarlo allí.

**Nobody has said whether its server loses in a power cut what it had confirmed.** (Nadie ha dicho si su servidor pierde en un corte de luz lo que había confirmado.) Lo mismo, para una unidad que no es NFS. Si respondiste que no, empieza por **Its server confirms writes that are only in its memory** (su servidor confirma escrituras que solo están en su memoria). Con iSCSI y NVMe, el aviso tiene el botón **Write safely…**: [Escribir con seguridad](#escribir-con-seguridad).

**Its server went away and came back, the last time at …. If it lost its power, what machines had saved just before can be missing. Look at what they were doing then.** (Su servidor se fue y volvió, la última vez a las …. Si se le fue la luz, puede faltar lo que las máquinas habían guardado justo antes. Mira qué estaban haciendo entonces.) El nodo no puede saber si falta algo. Mira dentro de las máquinas que estaban escribiendo a esa hora.

**It writes safely, but not in all its disks.** (Escribe con seguridad, pero no en todos sus discos.) El mensaje nombra los que quedan, y por qué: [Escribir con seguridad](#escribir-con-seguridad).

**… and this node have the same host name, and NFS servers cannot tell them apart.** (… y este nodo tienen el mismo nombre de equipo, y los servidores NFS no pueden distinguirlos.) No arranques nada ahí. Sigue lo que dice la página.

**Its server knows this node as …** (su servidor conoce este nodo como …), debajo del lugar de una unidad. La montaste a mano, con `fstab`. No pasa nada mientras ningún otro nodo se llame igual.

## Pruébalo

**1.** Con una máquina que puedas perder, y su disco en la unidad de red, ejecuta dentro de ella una línea que escriba la hora cada segundo. Saca el cable del servidor durante diez segundos. ¿Qué ves?

<details><summary>Respuesta</summary>

```sh
while :; do date | tee -a hours.txt; sync hours.txt; sleep 1; done
```

Se detiene, y sigue cuando vuelve el cable. En el archivo hay un hueco de unos segundos, y ninguna línea está rota. Si la máquina se puso en pausa, acabas de practicar **Force stop and start…**, y pueden faltar las últimas líneas de antes del corte.

</details>

**2.** Dos nodos tienen que compartir los discos de diez máquinas, y tu equipo de almacenamiento ofrece NFS e iSCSI. ¿Cuál, y por qué?

<details><summary>Respuesta</summary>

NFS. Con iSCSI, una unidad es de un solo nodo cada vez. Si muere el primer nodo, el otro puede quedarse con la unidad, pero a mano, y con todas sus máquinas a la vez.

</details>

**3.** Mira tu propio servidor con `sudo exportfs -v`. ¿Y si dice `async`?

<details><summary>Respuesta</summary>

Cámbialo a `sync` en `/etc/exports`, y ejecuta `sudo exportfs -ra`. Escribirá más despacio, porque ahora dice la verdad. Si eso es demasiado lento, lo que necesita es una unidad que guarde deprisa, no un servidor que no la espere.

</details>

## Todas las funciones

Todas están en **Storage**, y necesitan un administrador de todo.

| Función | Dónde | Para qué sirve, y sus límites |
|---|---|---|
| **Add location…** | La página | Conectar una. NFS de 4.0 a 4.2, SMB 3.0 y 3.1.1, iSCSI, NVMe over TCP |
| **Look** | **Add location…**, con una unidad de bloques | Qué hay en ella, sin cambiar nada |
| **Confirmed writes…** | Menú de una unidad de red | Tu respuesta. No cambia nada en el servidor |
| **Write safely…** | Menú de una unidad iSCSI o NVMe que usa una memoria propia, y su aviso | El servidor guarda cada escritura antes de confirmarla. Cada disco ocupa todo su tamaño |
| **User and password…** | Menú de una unidad SMB | Cambiarlos. Si los nuevos no funcionan, se quedan los de antes |
| **Disconnect…** | Menú | Dejar de usarla. No mientras tenga discos |

Los campos:

| Campo | |
|---|---|
| **Name** | Hasta 32 letras, cifras, puntos, guiones y guiones bajos |
| **Server** | Su nombre o su dirección, y nada más |
| **Folder in the server**, **Shared folder**, **Target** | La ruta completa con NFS, el nombre de la carpeta con SMB, el del destino con los demás |
| **Does the server keep what it confirms if its power goes?** | [Tu respuesta](#la-pregunta-que-hace-la-página), que depende del tipo. No se pregunta por una unidad de bloques sin memoria propia |
| **User**, **Domain**, **Password** | Con SMB. Con iSCSI, solo si los pide (CHAP) |
| **Number of the drive** | Con iSCSI y NVMe |
| **Prepare it. If there was something in it, it is lost**, **Erase everything in it. This cannot be undone** | Casillas: tu sí a lo que encontró **Look** |
| **I made sure that … is off or no longer uses it** (me aseguré de que … está apagado o ya no la usa) | Para quedarte con una unidad que otro nodo no dejó bien |

## Para saber más

- [Unidades de red](../../STORAGE.md#network-drives-from-the-page): cómo se montan, y qué se midió. En inglés, como la siguiente.
- [Dos ordenadores y el mismo disco](../../STORAGE.md#two-computers-and-the-same-disk): los bloqueos y los nombres de equipo, en detalle.
- Siguiente: [La salud de las unidades](23-health-of-the-drives.md).
