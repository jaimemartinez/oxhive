<!-- made from 866b00b6, text bc3b9a5fa443 -->
# Desastres

[English](../81-disasters.md)

Al final de este capítulo sabrás qué hacer, y qué no hacer, el día en que un nodo no vuelve, muere una unidad o se pierde una clave. Léelo una vez un día tranquilo,
porque la parte más importante es la que preparas. Si hay algo roto ahora, ve directamente a [Cuál es el tuyo](#cuál-es-el-tuyo).

## Los primeros diez minutos

Las prisas hacen más daño que esperar. Así que lo primero de todo:

1. **No borres nada**, y no vuelvas a instalar el nodo roto. Lo que hay en sus unidades puede ser la copia más nueva que existe.
2. **Averigua si está muerto o solo aislado.** Un nodo que no responde puede seguir teniendo sus máquinas en marcha. Míralo: sus luces, su pantalla, su corriente.
3. **Apunta la hora, y cada cosa que haces.** Dentro de una hora no te acordarás.
4. **Di a la gente que espera** qué no funciona, y cuándo les contarás más.
5. Busca la [hoja del plan de copias](35-a-plan-of-backups.md#lo-que-no-vuelve-con-una-copia) y el sobre con la clave de recuperación.

> **Cuidado.** No arranques nunca a mano, en otro nodo, una máquina que puede seguir en marcha en el que no ves. Dos que escriben en el mismo disco lo destruyen. Primero quita
> la corriente al nodo que no responde: su cable de corriente, y no solo su red.

## Cuál es el tuyo

![Cuatro preguntas llevan a la unidad, a la alta disponibilidad, a un clúster sin mayoría o a las copias de seguridad](img/81-which.svg)

| Lo que se perdió | Dónde se cuenta |
|---|---|
| Un archivo, o una máquina que alguien rompió o borró | [Restaurar](31-restore.md) |
| Una unidad que empieza a fallar | [La salud de las unidades](23-health-of-the-drives.md#cuando-una-empieza-a-fallar) |
| Lo que arranca el nodo: se enciende, y no llega a su pantalla | [El nodo no arranca](#el-nodo-no-arranca) |
| El ordenador, y la unidad de los datos está bien | [Los datos están bien](#los-datos-están-bien-y-el-ordenador-no) |
| Un nodo entero, que estaba en un clúster | [Uno de tres](#uno-de-tres-no-vuelve) |
| Un nodo de dos | Con un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto), como un nodo de tres. Sin él, todo lo protegido se para hasta que vuelva |
| Dos nodos de tres | [Dos de tres](#dos-de-tres-no-vuelven) |
| Un nodo entero, que estaba solo | [Un nodo que estaba solo](#un-nodo-que-estaba-solo) |
| Una contraseña, un teléfono o una clave | [Claves y contraseñas](#claves-y-contraseñas) |
| Nada: hay alguien dentro | [Después de un ataque](34-after-an-attack.md) |

## Dónde está cada cosa

Un nodo que muere se lleva lo que solo estaba en él:

![En east están sus ajustes, el disco de lone y sus contenedores. En el almacenamiento compartido, el disco de web. En otra unidad, las copias](img/81-what-is-where.svg)

| Qué es | Dónde vive | Cuando muere el nodo |
|---|---|---|
| El disco de una máquina, en una ubicación compartida | En la unidad de red | Otro nodo lo usa |
| El disco de una máquina, en la carpeta de datos | En el nodo | Su última [copia de seguridad](30-backups.md), o su [copia en otro sitio](33-another-site.md) |
| Los ajustes de una máquina protegida | En el nodo, y al lado de sus discos | Los tiene otro nodo |
| Los ajustes de cualquier otra máquina | En el nodo | En su copia de seguridad |
| Usuarios, redes, ubicaciones, reglas y avisos | En el nodo | En la copia de sus ajustes, [si la hiciste](#antes-los-ajustes-de-cada-nodo) |
| Un contenedor y sus volúmenes | En el nodo | Su última copia de seguridad |

## Uno de tres no vuelve

`north`, `south` y `east` son un [clúster](62-high-availability.md). Se ha quemado la placa de `east`. `web` estaba protegida y funcionaba ahí. `lone` estaba en su carpeta de datos, y no estaba protegida.

### 1. Lo que ya ha pasado solo

`web` funciona en otro nodo, desde antes de que llegara nadie. Míralo en **Availability** (disponibilidad). El clúster tiene su mayoría, 2 de 3, y sigue.

Pero ahora no aguanta **otro** fallo. Si se pierde un nodo más, las máquinas protegidas se paran. Eso es lo urgente, y no la placa quemada.

### 2. Recupera lo que solo estaba ahí

Si las [copias de seguridad](30-backups.md) de `east` están en un lugar que ven los otros, abre **Backups** (copias de seguridad) en `south`. La copia de `lone` está en la lista. Usa ahí **Restore…** (restaurar) y arráncala. Lo que hizo después de esa copia se ha perdido.

Si las unidades de `east` están bien, no tengas prisa por restaurar. Lee antes [Los datos están bien](#los-datos-están-bien-y-el-ordenador-no).

### 3. Pon otro nodo en su lugar

El nodo muerto sigue contando en la mayoría mientras está en el clúster. Por eso no basta con añadir un cuarto:

| Nodos en el clúster | Vivos | Mayoría | Cuántos más pueden fallar |
|---|---|---|---|
| 3, uno muerto | 2 | 2 | Ninguno |
| 4, uno muerto | 3 | 3 | Ninguno |
| 3, con el nuevo en el lugar del muerto | 3 | 2 | Uno |

**Cluster** (clúster) dice las dos cosas: *now tolerates no failure, and 1 failure when all its nodes answer* (ahora no aguanta ningún fallo, y 1 cuando responden todos sus nodos).

1. En `north`, en **Nodes** (nodos), **Cluster**, abre el menú de `east` y elige **Remove from the cluster…** (sacar del clúster). Lee lo que dice, escribe `east` y pulsa **Remove** (quitar). Es para siempre: [Saca un nodo](62-high-availability.md#saca-un-nodo-del-clúster) cuenta lo que se queda atrás.
2. Desempareja `east` en los otros, si no va a volver.
3. Instala Oxhive en el ordenador nuevo, emparéjalo con los otros, y pide una invitación para él: [Añade los otros dos](62-high-availability.md#2-añade-los-otros-dos).

Hazlo en ese orden. Entre el primer paso y el último hay dos nodos, y no aguantan ningún fallo, igual que antes.

Esta parte no se ha probado todavía con ordenadores reales. Se leyó en el programa.

## Dos de tres no vuelven

Un incendio, una inundación, una subida de tensión. Solo queda `north`. Lo que estaba protegido en él también se para, en menos de 20 segundos: solo, no puede saber si los otros tienen en marcha esas máquinas. Lo hace para no
dañar los datos, y no es un fallo.

Si los otros **pueden** volver, espéralos. Cuando hay dos, las máquinas arrancan solas. Esa es siempre la mejor manera.

Si no van a volver **nunca**, asegúrate: nadie les volverá a dar corriente. Entonces:

- Máquinas con una copia de seguridad: **Restore…** en `north`.
- Máquinas con el disco en la ubicación compartida, y más nuevo que la copia: [toma el disco](#toma-solo-el-disco).
- Las máquinas protegidas, todas a la vez: di a `north` que [siga solo](#deja-que-siga-solo-el-nodo-que-queda).

### Toma solo el disco

Esto crea una máquina nueva con el disco de `web`. El original solo se lee. Encuéntralo primero:

```sh
cd /
runuser -u oxhive -- find /var/lib/oxhive-shares/at/nas/oxhive-disks -name 'web-0-*.qcow2'
```

`nas` es el nombre de la ubicación. El del disco empieza por el nombre de la máquina y el número del disco, desde 0. El `cd /` está porque `oxhive` no puede entrar en tu carpeta, y `find` se queja si no puede volver a ella. Cada nodo guarda en una carpeta propia los discos que creó. Todo se hace como el usuario `oxhive`: un servidor NFS no deja que el `root` de otro ordenador lea esas carpetas, y dice *Permission denied* (permiso denegado).

Pon en lugar de `FILE` lo que respondió:

```sh
runuser -u oxhive -- qemu-img check FILE
runuser -u oxhive -- cp FILE /var/lib/oxhive/import/web.qcow2
```

Si la comprobación encuentra errores, usa la copia de seguridad. Después `web.qcow2` está en **Images** (imágenes), en la pestaña **Disk images** (imágenes de disco): dale un nombre, sus procesadores y su memoria, e impórtalo. Al final Oxhive borra ese `web.qcow2`. El disco de la unidad de red se queda.
[Importar](16-import.md) dice qué puede echar en falta un sistema cuando despierta en una máquina nueva.

### Deja que siga solo el nodo que queda

`north` puede seguir como único nodo de su clúster. Mientras no hay mayoría, su página **Cluster** tiene estos pasos en **If they will never come back…** (si no van a volver nunca). Entonces arranca las máquinas protegidas cuyos discos ve, con los ajustes que conoce. El servicio tiene que estar parado, y las máquinas que están en marcha no se tocan:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster go-on-alone
systemctl start oxhive
```

Dice qué nodos quedarán fuera para siempre, y hace cuántos minutos guardó `north` algo del clúster por última vez. Lo que los otros acordaron después de eso se pierde: una máquina que se protegió, se movió o se cambió desde entonces está como estaba antes. Míralas una a una.

Después pide dos cosas, y no cambia nada hasta que las dos son correctas: los nombres de los nodos que quedan fuera, y esta frase, letra por letra, que dice que los otros están apagados:

```text
the others are switched off
```

> **Cuidado.** Ve a verlos antes de escribirla. Nadie más puede saberlo. Si uno de ellos sigue en marcha, hay dos clústeres, y una máquina podría funcionar dos veces y perderse su disco. Oxhive espera hasta que nada ha escrito junto a un disco durante 30 segundos antes de arrancar su máquina, pero eso no cubre todos los casos.

Lo que queda es un clúster de un nodo, que no aguanta ningún fallo. Si uno de los ordenadores perdidos vuelve a funcionar, se une como un nodo nuevo. Cuando vuelvas a tener tres, la alta disponibilidad vuelve a servir.

Esta parte no se ha probado todavía con ordenadores reales. Se leyó en el programa.

## El nodo no arranca

Tiene corriente y sus unidades están ahí, pero se para antes de su pantalla. La imagen con la que [lo instalaste](01-install.md) repara lo habitual, sin borrar nada.

1. Arranca el servidor desde esa imagen, con una memoria USB o desde su consola remota, y con el mismo firmware, UEFI o BIOS, de siempre.
2. En su menú elige **Repair a node that does not start** (reparar un nodo que no arranca). El que dice *by the serial port* (por el puerto serie) es para un servidor sin pantalla.
3. Elige el idioma y el teclado. Si hay más de un Oxhive, pregunta cuál.
4. Lee lo que dice de cada unidad. Hasta aquí solo ha leído, y no escribe nada sin preguntar.

| Lo que dice, o lo que se ve | Qué elegir |
|---|---|
| *SMART: dice que está FALLANDO* | **Guardar los ajustes o las máquinas en otro disco**, antes que nada |
| *tiene ERRORES anotados*, *su cabecera NO SE PUEDE LEER*, o el nodo se para en `fsck` | **Comprobar los archivos, y corregirlos si lo dices** |
| *Puede que el nodo NO arranque desde él*, o el servidor dice que no hay desde dónde arrancar | **Hacer otra vez lo que arranca el nodo** |
| *FALTA EL OTRO DISCO DE SU ESPEJO* | Apágalo y mira su cable. Si esa unidad ha muerto, sigue: el nodo arranca con una, y después [pones otra en su lugar](28-the-drives-of-the-system.md) |
| Nadie sabe la contraseña de la página | **Otra contraseña de la página, sin segundo factor** |
| *No se ha encontrado ningún Oxhive en los discos* | Sus cables, y los ajustes de las unidades en el firmware. Si sigue así, las [copias de seguridad](#un-nodo-que-estaba-solo) |

Al final elige **Terminar** y **Reiniciar**, y quita la imagen.

> **Cuidado.** Corregir un sistema de archivos puede perder archivos cuando la unidad está fallando. Pregunta dos veces: el primer sí corrige solo lo que no pierde nada. Antes del segundo, guarda las máquinas si no tienen copia.

Para guardarlas, conecta una unidad con ext4, exFAT o NTFS y sitio suficiente. Hace en ella una carpeta nueva, no borra nada, y lee otra vez lo que ha escrito. Los discos cifrados se copian cifrados: para usarlos en otro servidor necesitas
[su clave de recuperación](../../ENCRYPTION.md).

**Cómo saber que ha ido bien.** Elige **Mirarlo otra vez**: dice *El nodo puede arrancar desde él* de cada unidad. Después el nodo arranca, y sus máquinas están en la lista.

Para todo lo demás hay dos consolas, una con el nodo en su sitio y otra que no abre nada. [La página técnica](../../ISO.md#a-node-that-does-not-start) dice qué escribe cada opción.

## Los datos están bien y el ordenador no

Murió la placa, y la unidad del nodo está bien. No hay nada que restaurar: ponla en otro ordenador. En ella está el nodo entero, con su sistema, sus ajustes y sus máquinas.

1. Apaga los dos ordenadores, cambia la unidad de sitio, y arranca el nuevo desde ella. Si no la encuentra, elige la unidad con la tecla del arranque.
2. Su tarjeta de red es otra, así que el nodo todavía no tiene dirección, y su pantalla lo dice. Entra ahí como `root`, y busca la dirección MAC de la tarjeta, los seis pares de letras y cifras que hay después de `link/ether`:

   ```sh
   ip link
   ```

3. Escríbela en la línea `PermanentMACAddress` de este archivo, y aplícalo:

   ```sh
   nano /etc/systemd/network/10-oxhive.network
   systemctl restart systemd-networkd
   ```

4. Entra en la página con los usuarios y las contraseñas de antes.

**Cómo saber que salió bien.** Las máquinas están en la lista, con sus discos. Para los nodos que estaban emparejados con él, es el mismo nodo, porque su clave también está en esa unidad. Si ha cambiado su dirección, cámbiala en ellos con **Name and address…** (nombre y dirección).

Para las máquinas fue un corte de luz: solo perdieron lo que todavía no habían escrito en sus discos.

Si la unidad no arranca en el ordenador nuevo, instala Oxhive ahí en otra unidad: [Instálalo](01-install.md). Después conecta la vieja, y pon sus datos en el lugar de los nuevos. Un nodo solo arranca por sí mismo sus propias
unidades, así que pídele la vieja. `ls -l /dev/disk/by-id/` muestra su nombre, con su número de serie, y lo que necesitas está en su tercera parte:

```sh
mdadm --examine --brief /dev/disk/by-id/ata-THE-OLD-ONE-part3 | sed s,md/oxhive,md/old, >> /etc/mdadm/mdadm.conf
mdadm --assemble --scan
```

`lsblk -f` dice el **UUID** del volumen `data` de la vieja,
el número que tiene siempre. La línea de `chown` hace que los archivos sean del usuario `oxhive` de este sistema, que puede tener otro número:

```sh
systemctl stop oxhive
umount /var/lib/oxhive
sed -i '/ .var.lib.oxhive /d' /etc/fstab
echo 'UUID=THE-ONE-OF-LSBLK /var/lib/oxhive ext4 defaults,nofail 0 2' >> /etc/fstab
systemctl daemon-reload
mount /var/lib/oxhive
chown -R oxhive:oxhive /var/lib/oxhive
systemctl start oxhive
```

Lo que no está en ese volumen es `/etc/oxhive`: los servicios que añadiste, y la frase de contraseña de las copias. [La copia de los ajustes](#antes-los-ajustes-de-cada-nodo) lo tiene.

> **Cuidado.** No conectes nunca el ordenador viejo con otra copia de esa unidad mientras el nuevo está encendido. Serían el mismo nodo dos veces.

## Un nodo que estaba solo

No hay otro nodo, y sus unidades se han perdido. Necesitas otro ordenador, las copias de seguridad y, si están cifradas, el papel.

1. Si guardaste los ajustes del nodo, tráelos primero, como abajo. Entonces restaurar es solo elegir máquinas.
2. [Restaurar](31-restore.md#se-perdió-el-nodo) cuenta el resto paso a paso, con las copias en una unidad. Si están en otro lugar, está en [Copias lejos](32-far-copies.md#cuando-se-pierde-el-nodo).

### Antes: los ajustes de cada nodo

Este archivo tiene los usuarios, las redes, las ubicaciones, las reglas, los servicios y la clave del nodo. Hazlo cada mes, y después de cada cambio que dolería repetir:

```sh
systemctl stop oxhive
(umask 077; tar czf /root/node-settings.tgz -C / --exclude=var/lib/oxhive/{vms,backups,iso,import,logs,cluster,protected,lost+found} etc/oxhive var/lib/oxhive)
systemctl start oxhive
```

Las máquinas siguen en marcha, salvo las protegidas por la alta disponibilidad: para ese nodo usa el [mantenimiento](63-maintenance.md).

> **Cuidado.** Ese archivo tiene la frase de contraseña de las copias y la clave del nodo. Quien lo tenga puede ocupar el lugar de tu nodo. Guárdalo cifrado y fuera del nodo, como guardas la clave de recuperación.

Deja fuera las máquinas, que tienen sus copias de seguridad. También deja fuera `cluster` y `protected` a propósito. Una copia vieja de ellos traería de vuelta un nodo que ha olvidado qué votó, y que podría arrancar una máquina dos veces. Un nodo que estaba en
un clúster se vuelve a unir como uno nuevo.

Para usarlo, en un ordenador con Oxhive recién instalado y con el viejo apagado:

```sh
systemctl stop oxhive
tar xzpf node-settings.tgz -C /
chown -R oxhive:oxhive /var/lib/oxhive
systemctl start oxhive
```

Si el nodo estaba en un clúster, quita los bloques `cluster` y `ha` de `/etc/oxhive/oxhive.toml` antes de arrancarlo. Si tenía ubicaciones en otras unidades, móntalas antes.

**Cómo saber que salió bien.** Entras con la contraseña de antes, los usuarios están, y no hay máquinas. Ahora restaura cada una desde **Backups**.

## Claves y contraseñas

### La contraseña de Oxhive

Con root en el nodo, se escribe otra. Las máquinas siguen, salvo las protegidas:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
systemctl start oxhive
```

Pide la contraseña nueva. La última opción también desactiva el segundo factor, para quien perdió el teléfono y [los códigos de recuperación](53-second-factor-and-passkeys.md). Si tampoco nadie tiene root en el nodo, [arráncalo desde la imagen](#el-nodo-no-arranca) y elige **Otra contraseña de la página**. Quien puede hacer eso tiene el servidor delante: cierra su puerta con llave, y pon una contraseña en su firmware.

### Una de las dos claves de las copias

Un repositorio cifrado se abre con su frase de contraseña o con su clave de recuperación. Mientras tengas una, puedes volver a hacer la otra. Hazlo el mismo día, porque ahora basta un accidente para perderlo todo.

Tienes la **frase de contraseña**, en el nodo, y se ha perdido el papel:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-backup --repo /mnt/backups --key-file /etc/oxhive/backups.key recovery-key
```

Muestra la clave nueva y te la vuelve a pedir, escrita desde el papel. El papel perdido ya no abre el repositorio.

Tienes el **papel**, y se ha perdido la frase de contraseña. Escribe en el primer archivo lo que pone el papel, y en el segundo una frase nueva:

```sh
install -o oxhive -g oxhive -m 400 /dev/stdin /run/paper.key
install -o oxhive -g oxhive -m 400 /dev/stdin /run/new.key
runuser -u oxhive -- /usr/lib/oxhive/oxhive-backup --repo /mnt/backups --key-file /run/paper.key passphrase /run/new.key
install -o oxhive -g oxhive -m 400 /run/new.key /etc/oxhive/backups.key
rm /run/paper.key /run/new.key
systemctl restart oxhive
```

Las dos primeras líneas esperan a que escribas. Termina cada una con Intro y Ctrl+D. Oxhive toma la frase nueva cuando se reinicia.

Si una clave no se perdió sino que la **robaron**, esto no basta: quien guardó una copia de la carpeta todavía puede abrirla con la vieja. [Cambiar las claves](30-backups.md#cambiar-las-claves) dice qué hacer.

### Las dos claves

Nadie puede abrir esas copias, y no hay a quién preguntar. Mientras las máquinas están bien, crea hoy otro repositorio con sus dos claves, y haz en él una copia de todo. Si también se perdieron las máquinas, no hay nada que hacer.

## Qué puede ir mal

| Lo que se ve | Qué es | Qué hacer |
|---|---|---|
| *there is no quorum: nothing shared can be changed now* (no hay quórum: ahora no se puede cambiar nada compartido) | No hay una mayoría de nodos | Haz que vuelva uno de los perdidos. Si no van a volver nunca, [Dos de tres](#dos-de-tres-no-vuelven) |
| `oxhive-cluster` no arranca después de traer su carpeta de una copia | Faltan sus votos | No lo repares. Ese nodo se vuelve a unir como uno nuevo |
| *Wrong user or password* (usuario o contraseña incorrectos), después de traer los ajustes | Son las contraseñas del día de esa copia | Usa aquella, o escribe otra con `passwd` |
| Las copias no están en la lista del nodo nuevo | No mira esa carpeta, o no tiene la clave | [Se perdió el nodo](31-restore.md#se-perdió-el-nodo) |

## Pruébalo

**1.** Toma uno de tus nodos. Escribe la lista de lo que se perdería si se quemara esta noche. Después mira cada cosa: ¿dónde está su otra copia?

<details><summary>Respuesta</summary>

Usa la tabla de [Dónde está cada cosa](#dónde-está-cada-cosa). Lo que suele faltar no es una máquina. Es la frase de contraseña, las redes, y el archivo `/etc/fstab` con las unidades. Haz ahora el archivo con los ajustes.

</details>

**2.** Tienes tres nodos, y `east` murió el viernes. El sábado alguien del equipo añade un cuarto al clúster y dice que todo está como antes. ¿Lo está?

<details><summary>Respuesta</summary>

No. Cuentan cuatro y hay tres vivos, y la mayoría de cuatro es tres. Si falla uno más, se paran todas las máquinas protegidas, igual que el viernes. Todavía hay que sacar al muerto.

</details>

<!-- pending: read this exercise again when the correction of high availability is joined, for what it says of `web` with a majority -->
**3.** `north` no responde, y sus máquinas tampoco. Alguien del equipo quiere importar el disco de `web`, desde la unidad de red, en `south`, para terminar antes. ¿Qué preguntas primero?

<details><summary>Respuesta</summary>

Si `north` está sin corriente. Si solo se ha cortado su red, `web` puede seguir ahí en marcha y escribiendo en su disco, y la copia sería de un disco que cambia. Si `web` está protegida y hay mayoría, no hay que hacer nada: en [unos dos minutos](62-high-availability.md#cuánto-tarda) funciona en otro nodo. Si no, quita antes la corriente a `north`, y después
decide entre la copia de seguridad y el disco.

</details>

## Todas las funciones

| Qué | Dónde | Para qué sirve |
|---|---|---|
| **Restore…** | **Backups** | Una máquina desde su copia, en cualquier nodo que vea el repositorio |
| **Import** (importar) | **Disk images** | Una máquina desde un disco que se salvó |
| **Name and address…**, **Unpair…** (desemparejar) | **Nodes** | El nodo que cambió de dirección, y el que no va a volver. El clúster lo sigue contando |
| `oxhive-vm passwd` | Una terminal del nodo, como root | Otra contraseña. `--drop-second-factor` también desactiva el segundo factor, y `--drop-sign-in-rules` lo que se exige a todos para entrar |
| `oxhive-backup recovery-key` | Cualquier ordenador que vea la carpeta | Otra clave de recuperación, con cualquiera de las dos |
| `oxhive-backup passphrase FILE` | Cualquier ordenador que vea la carpeta | Otra frase de contraseña, con cualquiera de las dos |

## Para saber más

- [Alta disponibilidad](../../HA.md), en la página técnica: qué se garantiza, y qué impide que una máquina funcione dos veces. En inglés.
- [Protección de los datos](../../PROTECTION.md): copias de seguridad, copias en otro lugar, y seguir en otro sitio. En inglés.
- [Lo que lee el servidor cuando arranca](../../UPDATES.md#what-the-server-reads-when-it-starts): qué pasa si un archivo está dañado. En inglés.
- El capítulo siguiente, [Diseño](82-design.md), trata de tener menos desastres.
