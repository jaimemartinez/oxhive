<!-- made from 83d64003, text 3a4d6cf840d0 -->
# Importar

[English](../16-import.md)

Al final de este capítulo podrás traer a Oxhive una máquina que vive en VirtualBox, VMware, Proxmox VE o Hyper-V, y crear una máquina a partir de un disco que
has descargado. Antes, lee [Máquinas](10-machines.md).

Lo que se dice aquí viene del programa, y lo que se dice de las otras plataformas, de sus propias páginas, enlazadas junto a cada una y leídas en diciembre de 2026. Hay una prueba escrita con cada
tipo de archivo, y con una máquina exportada por un VirtualBox de verdad, que todavía no se ha ejecutado.

## Qué viaja y qué no

Una máquina son dos cosas: sus **discos**, donde están su sistema y sus datos, y sus **ajustes**, que dicen cuántos procesadores tiene y demás. Lo que importa son los
discos. Los ajustes se pueden volver a escribir en un minuto.

![Exportar en la otra plataforma, subir, crear la máquina y arrancarla. La primera se queda apagada hasta que estés seguro](img/16-journey.svg)

| Archivo | Qué hay dentro | Quién lo crea |
|---|---|---|
| `.ova` | Los discos y una descripción: nombre, procesadores, memoria | VirtualBox, VMware |
| `.vmdk` | Un disco | VMware, VirtualBox |
| `.vdi` | Un disco | VirtualBox |
| `.vhd`, `.vhdx` | Un disco | Hyper-V |
| `.qcow2` | Un disco | QEMU, Proxmox VE, las imágenes de nube de Linux |
| `.img`, `.raw` | Un disco, byte a byte | Muchos programas |

Ninguno trae las instantáneas, la red a la que estaba conectada, la dirección de red de su tarjeta (MAC), ni el TPM que abre un disco cifrado.

## Directamente desde la otra plataforma

Si la máquina está en VMware ESXi, vCenter o Proxmox VE, y el nodo llega a ese servidor, puede que no necesites ningún archivo. En **Images** (imágenes), **Disk images** (imágenes de disco), pulsa **From another platform…** (desde otra plataforma). Es solo para el
administrador de todo. De un VMware de verdad solo se han traído tres máquinas Linux pequeñas, una de ellas arrancada mientras su disco llegaba: prueba antes con una que no importe. Deja allí las que se llaman vCLS: vCenter las crea para sí mismo, y solo arrancan en VMware.

1. Escribe la dirección del servidor y un usuario. Es mejor uno que solo lea, y el diálogo dice qué permisos necesita. La contraseña se usa para entrar y no se guarda.
2. La página muestra la **huella de su certificado**. Compárala con la que se ve allí, y sigue solo si es la misma.
3. Aparece la lista de sus máquinas. Apaga allí, en orden, la que quieres.
4. Pulsa **Look…** (mirar) a su lado. La ventana dice qué viene, qué no, y qué será distinto.
5. Para cada **tarjeta de red**, elige adónde va aquí: **NAT**, una red de este nodo, o un puente. Si aquí hay una con el mismo nombre, ya está elegida. Marca **Keep its hardware address** (conservar su dirección física) si la red de dentro está configurada para
   esa dirección, o si un servidor DHCP le da siempre la misma. Hazlo solo si la primera máquina se queda apagada.
6. Pulsa **Bring** (traer).

Los discos de VMware vienen solos. Para Proxmox VE, exporta cada uno a un archivo y súbelo, o sube en esta misma página [una copia de seguridad de la máquina](../../BRING.md#the-shortest-way-from-proxmox-ve-one-file) (en inglés), que lo trae todo.

**Los discos conservan el controlador que tenían allí**, cuando aquí hay uno igual (VMware Paravirtual y SATA). Así el sistema arranca sin que nadie instale nada. Si la ventana dice que un disco irá en SATA, un Windows puede
pararse con `INACCESSIBLE_BOOT_DEVICE`: mira [más abajo](#qué-puede-ir-mal). Después, la página de la máquina ofrece VirtIO, que es más rápido. Para un Windows, [sigue los pasos](15-windows.md#pasa-el-sistema-a-virtio).

### Varias a la vez

Marca las máquinas en la lista y pulsa **Bring the 3 selected…** (traer las 3 elegidas), que dice cuántas son. Lo que es común a todas se elige una vez, y debajo se ve cada una. Vienen de dos en dos, y cada una tiene su progreso y su **Cancel** (cancelar). Si una falla, las
demás siguen. Si no hay sitio para todas, no empieza ninguna, y la página dice cuánto falta.

### Arrancarla antes de que lleguen sus discos

Solo desde VMware. Marca **Start it now, while its disks arrive** (arrancarla ya, mientras llegan sus discos). La máquina arranca aquí enseguida, y lo que lee viene primero. Para quien espera a que una tienda vuelva a abrir, es la diferencia entre minutos y horas.

Antes de marcarlo, ten en cuenta esto:

- **Hasta que haya llegado todo, esta máquina necesita al otro servidor.** Si ese se pierde para siempre, o alguien enciende la primera máquina, se pierde lo que esta escribió desde que arrancó.
- Si se corta la conexión, la máquina espera y sigue sola.
- Si se reinicia el nodo, o termina la sesión de allí, su página tiene un botón, **Sign in…** (entrar). Escribe otra vez la contraseña y sigue.
- Hasta entonces no se puede hacer una copia de seguridad de ella, ni copiarla, ni moverla. Haz la primera copia de seguridad en cuanto se pueda.
- Si la casilla está en gris, la página dice por qué. La máquina puede venir entera.

[Traer máquinas de otras plataformas](../../BRING.md) dice todo lo que hace, y qué se ha probado. En inglés.

## Antes de exportar

Haz esto mientras la máquina todavía funciona en el otro lugar:

1. **Haz una copia de seguridad** allí, y deja la primera máquina como está. Aquí nada la borra.
2. **Apunta** su firmware (BIOS o UEFI), su dirección, si es fija, y qué servicios arrancan en ella.
3. **Ten una contraseña que funcione en su pantalla.** Puede que la red no funcione en el primer arranque.
4. **Quita sus instantáneas** en la otra plataforma. Aquí se rechaza un disco que depende de otro archivo.
5. Si su disco está cifrado con BitLocker, ten a mano la **clave de recuperación**. La máquina nueva tiene otro TPM.
6. **Apágala.** No la suspendas. Un disco copiado mientras estaba en uso es como uno después de un corte de luz.

## Consigue el archivo

**Desde VirtualBox.** En **File** (archivo), **Export Appliance** (exportar servicio virtualizado), elige la máquina y un archivo que termine en `.ova` ([su manual](https://www.virtualbox.org/manual/ch01.html)). O desde un terminal:

```sh
VBoxManage export "shop" -o shop.ova
```

**Desde VMware.** El vSphere Client exporta una plantilla OVF, que son varios archivos. Para un solo `.ova`, VMware tiene OVF Tool, para la línea de órdenes
([su página](https://developer.broadcom.com/tools/open-virtualization-format-ovf-tool/latest)). Si solo hay un disco, también puedes subir únicamente el `.vmdk` de la plantilla, y escribir tú los
procesadores y la memoria.

**Desde Proxmox VE.** El disco de una máquina es un volumen, y `pvesm path` dice dónde está ([su manual](https://pve.proxmox.com/pve-docs/chapter-pvesm.html)). En ese nodo, con
la máquina apagada y el nombre de su volumen:

```sh
qemu-img convert -p -O qcow2 "$(pvesm path local-lvm:vm-100-disk-0)" shop.qcow2
```

Solo lee el volumen. Si la máquina tiene dos discos, hazlo con los dos.

**Desde Hyper-V.** Toma el `.vhdx` de la máquina, cuando esté apagada y sin puntos de control.

## Tráelo

En **Images** (imágenes), abre la pestaña **Disk images** (imágenes de disco). La página tiene el título Import (importar), y dos maneras de traer un archivo:

- **Upload image** (subir imagen), o suelta el archivo sobre la página. Deja la página abierta hasta que termine.
- **From an address…** (desde una dirección), para un archivo de la web, como una imagen de nube. Lo descarga el nodo, así que puedes cerrar el navegador. Si se corta la conexión, sigue por donde iba, si el
  servidor lo permite.

Con una dirección, pulsa antes **Look** (mirar). La página dice cómo de grande es el archivo, si cabe, y cómo se va a comprobar. Es preferible **Its published sum** (su suma publicada). Una suma es una cifra que se calcula
con el archivo entero, y cambia si cambia un solo byte. Si eliges **Do not check it** (no comprobarlo), la imagen aparece desde entonces como **Not checked** (sin comprobar).

## Crea la máquina

1. Junto a la imagen, pulsa **Create machine…** (crear máquina).
2. Escribe su nombre, sus procesadores y su memoria. Con un `.ova`, déjalos vacíos y se toman **From the image** (de la imagen).
3. En **Firmware**, elige el firmware con el que se instaló el sistema. Un `.ova` de VMware lo dice. Con otro archivo, elígelo tú.
4. En **Disk bus** (bus del disco), deja **SATA, most compatible** (SATA, el más compatible) para un sistema que vivía en otro lugar. Es más lento que VirtIO, y no necesita ningún controlador nuevo en casi ningún sistema.
5. Deja **Configuration** (configuración) en **None** (ninguna) para una máquina que ya está configurada. Es para [imágenes de nube](11-templates-and-cloud-init.md) nuevas.
6. Pulsa **Import** (importar).

El disco se convierte a `.qcow2`, sea lo que sea. La página muestra por dónde va, y **Cancel** (cancelar) lo detiene. Al final se borra el archivo que subiste, porque la máquina tiene su propia copia.

## El primer arranque

Si la primera máquina sigue encendida, quita la tarjeta de red de la nueva en **Edit…** (editar) antes de arrancarla. Dos máquinas iguales con una dirección fija se la quitan una a la otra, y las dos hacen el trabajo.

Después mira su pantalla, en este orden:

1. **¿Arranca?** Si no, mira [más abajo](#qué-puede-ir-mal).
2. **¿Tiene red?** La tarjeta es otra, muchas veces con otro nombre dentro. En Linux, `ip addr` lo muestra. Un archivo que nombra la tarjeta anterior, como `ens192`, hay
   que corregirlo. Lo mismo con uno que nombra la dirección anterior de la tarjeta, como lo deja cloud-init en `/etc/netplan`: la tarjeta se queda apagada, y la máquina no tiene red.
   Entra por su pantalla, mira el nombre y la dirección con `ip link`, y escribe los nuevos en ese archivo. El [modelo de la tarjeta](10-machines.md#tarjetas-de-red) es
   el que tenía, o el más parecido, así que el sistema tiene su controlador. Cuando VirtIO es mejor, la página de la máquina ofrece cambiarla.
3. **¿Está todo?** Mira los servicios y los datos.
4. **Quita las herramientas de la otra plataforma**, como VMware Tools o las Guest Additions de VirtualBox, e instala el [agente invitado](10-machines.md#el-agente-invitado).
5. **Haz su primera [copia de seguridad](30-backups.md).**

Cuando haya funcionado unos días, borra la de la otra plataforma. No antes.

## Qué puede ir mal

**Se queda en negro, o dice que no hay nada que arrancar.** Lo más probable es que el firmware sea el otro. Apágala y cambia **Firmware** en **Edit…**. El disco no cambia con él.

**Empieza a arrancar, y se para con un mensaje sobre su disco o su raíz.** Su sistema no tiene el controlador del disco. Si elegiste VirtIO, crea la máquina otra vez con
**SATA**. Un Linux puede llevar solo los controladores de su primer hardware: arranca su entrada de rescate y vuelve a crear su imagen de arranque (`update-initramfs -u` en Debian y Ubuntu, `dracut -f`
en Red Hat y su familia).

**Un Windows se para con `INACCESSIBLE_BOOT_DEVICE`.** No tiene el controlador de su primer disco. Si allí estaba en PVSCSI, tráela desde el servidor con **From another platform…**, que le da el mismo. Si vino
en SATA porque usa UEFI o estaba en LSI Logic SAS, vuelve a encender allí la primera, añádele un controlador SATA con un disco pequeño, arráncala una vez para que Windows prepare ese controlador, apágala, y tráela otra vez.

**The image depends on another file: convert it to a single one first.** (La imagen depende de otro archivo: conviértela antes en uno solo.) Tiene instantáneas, o es la mitad de una pareja. Únelas en la otra plataforma y exporta otra vez.

**This file only describes a disk kept in others: export it as an OVA or a single file.** (Este archivo solo describe un disco guardado en otros: expórtalo como OVA o como un solo archivo.) Un `.vmdk` pequeño va con uno grande que termina en `-flat.vmdk`. Exporta la máquina en lugar de copiar sus archivos.

**The file is compressed with gzip: decompress it first.** (El archivo está comprimido con gzip: descomprímelo antes.) Lo mismo con xz, zstd, bzip2 y zip. En tu ordenador: `gunzip`, `unxz`, `unzstd`, `bunzip2` o `unzip`.

**The image is encrypted.** (La imagen está cifrada.) El cifrado es del archivo, y no del sistema de dentro. Quítalo en el programa que la creó.

**The OVA is incomplete** (la OVA está incompleta), o **the OVA is damaged.** (La OVA está dañada.) Se cortó por el camino, o mientras se exportaba. Compara su tamaño con el de la primera y súbela otra vez.

**The OVA does not have the mark of its end.** (La OVA no tiene la marca de su final.) Esto no es un fallo: VirtualBox las escribe así, y la máquina se crea. Si dice que no se pudo comprobar el contenido de los discos, compara el tamaño del archivo con
el original. Para que se comprueben, expórtala otra vez con su manifiesto.

**The OVF must describe exactly one machine.** (El OVF debe describir exactamente una máquina.) Se exportaron varias juntas. Expórtalas una a una.

**The OVA has more than 5 disks.** (La OVA tiene más de 5 discos.) Trae los discos uno a uno, o une antes algunos.

**The format is not recognised; if it is a raw image, its name must end in .img or .raw.** (No se reconoce el formato; si es una imagen raw, su nombre debe terminar en .img o .raw.) Cualquier archivo podría ser un disco raw, así que solo se cree si lo dice su nombre.

**Not enough free space.** (No hay bastante espacio libre.) El archivo subido y el disco de la máquina están juntos en el nodo hasta que termina. Elige otro lugar en [Location](21-locations.md) (ubicación), o haz sitio.

Si una importación falla, no queda ninguna máquina, y la imagen sigue en la lista hasta que la borres.

## Varios discos

Un `.ova` trae todos sus discos, hasta 5. Con archivos sueltos, cada uno crea una máquina. Para poner el segundo disco en su lugar, impórtalo como una máquina aparte y no
la arranques. En el menú de su disco pulsa **Detach…** (separar), y después **Attach to another…** (conectar a otra). Al final borra la máquina vacía. [Cambiarla en marcha](12-change-while-running.md) dice más
de estas dos funciones.

## Pruébalo

**1.** Una máquina de VMware usaba UEFI. Importas solo su `.vmdk`, y el diálogo propone **Legacy BIOS** (BIOS antigua). ¿Qué pasa si lo dejas así?

<details><summary>Respuesta</summary>

No arranca, y no hay nada roto. Un disco solo no dice qué firmware necesita. Apágala, elige **UEFI** en **Edit…**, y arráncala.

</details>

**2.** Trae una imagen de nube de Debian con **From an address…** y su suma publicada. ¿Qué dice la columna **Checked** (comprobada)? ¿Y si subes el mismo archivo desde tu ordenador?

<details><summary>Respuesta</summary>

**Published sum** (suma publicada) en el primer caso. Nada en el segundo: el nodo no puede saber de dónde viene tu archivo.

</details>

**3.** La máquina que trajiste funciona. La del otro lugar está apagada. Alguien la enciende por error. ¿Qué puede pasar?

<details><summary>Respuesta</summary>

Las dos tienen el mismo nombre, y la misma dirección si es fija. Los clientes llegan a una o a la otra por azar, y los pedidos se escriben en las dos. Quita la tarjeta de red de la primera,
y su arranque automático, en cuanto funcione la nueva.

</details>

## Todas las funciones

| Función | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|
| **Upload image** | Un archivo de tu ordenador: `.qcow2`, `.img`, `.raw`, `.vmdk`, `.vdi`, `.vhd`, `.vhdx`, `.ova` | Administrador de todo, o quien puede gestionar imágenes |
| **From an address…** | La descarga el nodo. Dos al mismo tiempo, y siempre queda libre 1 GiB de la unidad | Lo mismo |
| **Go on** (seguir), **Try again** (volver a intentar), **Remove** (quitar) | Para una descarga que se paró | Lo mismo |
| **From another platform…** | Máquinas de Proxmox VE, ESXi o vCenter, una o varias, de dos en dos | Administrador de todo |
| **Create machine…** | Nombre, **Processor** (procesador), **Memory** (memoria), **Made for** (hecha para), **Firmware**, **Disk bus**, **Location**, **Initial configuration** (configuración inicial) | Administrador de todo |
| **Cancel** | Parar una importación. La imagen se queda | Administrador de todo |
| **Delete…** (borrar) | Borrar la imagen | Administrador de todo, o quien puede gestionar imágenes |

Para programas:

| Llamada | |
|---|---|
| `GET /imports` | Las imágenes, y por dónde va cada importación |
| `PUT /imports/{name}` | Subir una |
| `POST /imports/{name}` | Crear una máquina a partir de ella |
| `POST /imports/{name}/cancel` | Pararla |
| `POST /origins`, `POST /origins/{origin}/machines/{machine}` | Conectar con otra plataforma, y traer una máquina |
| `DELETE /imports/{name}` | Borrar la imagen |
| `POST /downloads/look`, `POST /downloads` | Mirar una dirección, y descargar de ella |

**Made for** es para imágenes de [ARM](../../ARM.md).

## Para saber más

- [Desde Proxmox y VMware](90-from-proxmox-and-vmware.md): cómo se llama aquí cada cosa.
- [Imágenes desde su dirección](../../IMAGES.md): qué direcciones puede pedir el nodo, y por qué no todas. En inglés.
- [Windows](15-windows.md): los controladores que necesita.
