<!-- made from 82b1d4fd, text 674e9fb8251a -->
# Llevarse una máquina

[English](../27-take-a-machine-away.md)

Al final de este capítulo podrás sacar una máquina de Oxhive, como un archivo que leen otras plataformas, y comprobar que llegó entera. Lee antes [Máquinas](10-machines.md). Para el camino de entrada, mira [Importar](16-import.md).

Un Debian en marcha con una base de datos, y el mismo apagado, salieron como OVA y se volvieron a arrancar aquí. La herramienta OVF Tool de VMware abrió un OVA, y VirtualBox importó uno con los discos idénticos. No se arrancó ninguna máquina en otra plataforma. Los botones se pulsaron con una máquina sin un sistema dentro;
el camino entero de un disco solo está en una prueba que está escrita y todavía no se ha ejecutado.

## La idea: tres archivos, tres usos

![Un OVA tiene la máquina y sus discos. qcow2 y raw tienen solo los discos, para otras herramientas](img/27-ways.svg)

| **What** (qué) | Qué hay dentro | Tamaño | Elígelo para |
|---|---|---|---|
| **The machine, as OVA** (la máquina, como OVA) | Los discos y una descripción: procesadores, memoria, tarjetas | Pequeño si va comprimido | VMware, VirtualBox, u otro Oxhive |
| **Its disks, as qcow2** (sus discos, como qcow2) | Solo los discos | Lo que se usa | Proxmox VE, libvirt, cualquier cosa con QEMU |
| **Its disks, as raw images** (sus discos, como imágenes raw) | Solo los discos, byte a byte | El disco entero, también lo vacío | Cualquier otra herramienta |

El archivo no se guarda en el nodo. Se hace mientras tu navegador lo descarga, así que el nodo no necesita sitio para él, y tu ordenador sí.

Una exportación no es una copia de seguridad. Una [copia de seguridad](30-backups.md) se hace sola, se comprueba, y se lleva solo lo que cambió. Usa una exportación para irte.

## Antes de exportar

1. **Apaga la máquina** si puedes. Se puede exportar mientras está en marcha, y entonces sus discos salen como están en un instante, como después de un corte de luz. Nuestra base de datos arrancó bien desde uno de esos. Para el último viaje, una máquina apagada no deja dudas.
2. Si está [suspendida](25-suspend-and-memory.md), reanúdala y apágala. Su memoria no viaja.
3. Ten una contraseña que funcione en su pantalla. Su tarjeta de red será otra.

## Exporta la tienda

1. En la página de `shop`, abre **More actions** (más acciones) y elige **Export…** (exportar).
2. En **What**, elige el tipo de archivo. Con varios discos como qcow2 o raw, **Which** (cuál) te deja llevarte solo uno.
3. Para un OVA, **Compression** (compresión): **Smaller, starts later** (más pequeño, empieza más tarde) lee los discos enteros una vez antes de la descarga. **None, starts at once** (ninguna, empieza enseguida) hace un archivo más grande.
4. Lee **What stays behind** (lo que se queda). Está escrito para esta máquina.
5. Pulsa **Export**.

![El diálogo de exportar web, que está en marcha. Dice que sus discos serán SATA y sus tarjetas de red de Intel](../img/27-export.png)

La página de la máquina muestra un panel **Export**. Cuando el archivo está listo, el navegador empieza a descargarlo. Si no lo hace, pulsa **Download** (descargar) en los 10 primeros minutos. Después la exportación se cancela, porque los discos no pueden quedarse congelados para siempre.

Mientras tanto, una máquina apagada no se puede arrancar. Una en marcha sigue, y lo que sobrescribe ocupa sitio en la carpeta de datos hasta el final.

El disco de 8 GiB de nuestra prueba dio un OVA de 737 MiB comprimido. Sin comprimir fueron 2.0 GiB.

## Compruébalo al otro lado

Al final, **Activity** (actividad) tiene una línea como esta:

```text
shop.ova, 737.5 MiB, SHA-256 33d8a22aa6e904b6b2a7589870e458013cd62976a86757c69b906505fa5425ee
```

Haz la suma del archivo donde llegó, y compárala:

```sh
sha256sum shop.ova
```

En Windows, en PowerShell:

```powershell
Get-FileHash shop.ova
```

Si son iguales, no cambió ni un byte por el camino. Si no, vuelve a descargarlo.

Varios discos sin su máquina vienen en un único archivo tar, con sus sumas. Sácalos y compruébalos todos:

```sh
tar xf shop-disks-qcow2.tar
sha256sum -c SHA256SUMS
```

Después arráncala allí, con la primera todavía apagada, y mira lo mismo que después de una [importación](16-import.md#el-primer-arranque): que arranca, que tiene red, y que está todo. Conserva la máquina de aquí, apagada, hasta que la otra haya funcionado unos días.

## Lo que se queda

| Qué | Qué hacer |
|---|---|
| El TPM, y lo que guarda | Con BitLocker, ten a mano la clave de recuperación |
| La memoria del firmware UEFI | Si no arranca, elige a mano su archivo de arranque en el firmware nuevo. En VirtualBox, activa tú EFI |
| [Dispositivos](26-devices.md) y [carpetas](17-folders-of-the-node.md) del nodo | Conéctalos al otro lado. Quita del sistema lo que monta las carpetas al arrancar |
| [Instantáneas](24-snapshots.md) y discos separados | Vuelve a la instantánea, o conecta el disco, antes de exportar |
| Direcciones de red de las tarjetas (MAC), puertos publicados | Ponlos otra vez |
| Etiquetas, notas, el arranque automático, sus copias de seguridad | Apúntalos |

En un OVA los discos van en SATA y las tarjetas son de Intel, porque eso lo tienen todas las plataformas. La mayoría de los sistemas no notan nada. Un Linux que nombra su disco `/dev/vda` en un archivo se tiene que corregir antes de que salga. Cuando un OVA vuelve a un Oxhive, trae lo que los demás no leen, como VirtIO.

## Todas las funciones

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Export…** | Pregunta qué se quedaría | Administrador, **Download machines and their disks** (descargar máquinas y sus discos) | `GET /vms/{id}/export` |
| **Export** | Empieza | El mismo | `POST /vms/{id}/export`, con `format` (`ova`, `qcow2`, `raw`), `disk` y `uncompressed` |
| **Download** | Trae el archivo | El mismo | `GET /vms/{id}/export/file` |
| **Cancel**, **Cancel export** (cancelar la exportación) | La termina. No se pierde nada de la máquina | El mismo | `POST /vms/{id}/export/cancel` |

Es un permiso propio porque con ella se va todo lo que hay dentro de una máquina. Quién la pidió, y cada descarga, están en el [registro de auditoría](../../AUDIT.md) (en inglés).

Un nodo exporta cuatro máquinas a la vez, como mucho.

## Qué puede ir mal

**It is suspended, and its memory would stay here: resume it first.** (Está suspendida, y su memoria se quedaría aquí: reanúdala primero.) Reanúdala, y apágala.

**This machine is being exported: wait until its file has been fetched, or cancel it.** (Esta máquina se está exportando: espera a que se haya descargado su archivo, o cancélalo.) Pediste algo que necesita sus discos.

**The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the export: the data folder is full or too busy.** (El sistema de la máquina escribió como siempre y no perdió nada, pero lo que sobrescribió no se pudo guardar para la exportación: la carpeta de datos está llena o demasiado ocupada.) La máquina está bien, y el archivo no está entero. Haz sitio, o apaga antes la máquina.

**Disk … has more than 2 TiB in it, the most that a VMDK of this kind can hold.** (El disco … tiene dentro más de 2 TiB, lo máximo que cabe en un VMDK de este tipo.) Llévate los discos como qcow2.

**La descarga se cortó.** Pulsa **Download** otra vez en los 10 minutos siguientes.

**No arranca en la otra plataforma.** Las mismas causas que en [la otra dirección](16-import.md#qué-puede-ir-mal): el firmware, y después el controlador del disco.

## Pruébalo

**1.** Exportas una máquina que está en marcha y tiene UEFI y un TPM. ¿Qué tres cosas de **What stays behind** miras primero?

<details><summary>Respuesta</summary>

El TPM: ten la clave de recuperación. El firmware: quizá tengas que elegir a mano su archivo de arranque. Y que está en marcha: apágala, y esa línea desaparece.

</details>

**2.** Alguien del equipo recibió `shop.ova` y no se abre. ¿Cómo sabes en un minuto si la culpa es del archivo?

<details><summary>Respuesta</summary>

Pide su SHA-256 y compáralo con el de **Activity**. Si son distintos, se dañó o se cortó por el camino. Si son iguales, el archivo está como salió, y el fallo está en lo que lo abre.

</details>

**3.** Exporta una máquina pequeña como OVA, impórtala aquí otra vez con otro nombre, y arráncala sin su tarjeta de red. ¿Qué es distinto dentro?

<details><summary>Respuesta</summary>

La dirección de su tarjeta, y quizá el nombre de la tarjeta. Si pusiste su disco en SATA, el nombre del disco: `/dev/sda` en lugar de `/dev/vda`. Los archivos son los mismos. En nuestra prueba la base de datos tenía exactamente las mismas filas.

</details>

## Para saber más

- [Llevar una máquina a otra plataforma](../../EXPORT.md), la página técnica: cómo se hace el archivo sin guardarlo. En inglés.
- [Desde Proxmox y VMware](90-from-proxmox-and-vmware.md) dice cómo se llama allí cada cosa.
- Siguiente: [Ha fallado una unidad del sistema](28-the-drives-of-the-system.md).
