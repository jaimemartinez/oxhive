<!-- made from a1f64587, text 4f5567f52323 -->
# Carpetas del nodo

[English](../17-folders-of-the-node.md)

Al final de este capítulo podrás dejar que una máquina vea una carpeta de su nodo, solo para leer o también para escribir, y sabrás qué pierdes a cambio. Antes,
lee [Máquinas](10-machines.md).

El programa que sirve las carpetas se probó con un Linux pequeño, y [su documento](../../FOLDERS.md), en inglés, dice cómo. Los pasos de este capítulo se hicieron con Ubuntu 24.04 en el
nodo y en la máquina, pidiendo por la API lo que pide la página. Windows no se ha probado.

## Cuándo merece la pena

Una máquina tiene sus propios discos y no ve nada del nodo. Así debe ser. A veces los archivos ya están en el nodo y son muchos: fotografías, películas, los
resultados de otro programa. Copiarlos a la máquina necesitaría el doble de sitio.

![El nodo tiene dos carpetas. La máquina solo lee photos, y lee y escribe en incoming](img/17-folders.svg)

Con una **carpeta del nodo**, la máquina ve esos mismos archivos. No son una copia, y no hace falta ninguna red.

Antes de elegirla, mira lo que quita:

| | Una carpeta del nodo | Un disco propio |
|---|---|---|
| Los mismos archivos en el nodo y en la máquina | Sí | No |
| Va con la máquina a otro nodo | No | Sí |
| Está en las copias de seguridad y las instantáneas de la máquina | **No** | Sí |
| Moverla en marcha, alta disponibilidad | No se puede | Sí |
| Más memoria sin reiniciar | No se puede | Sí |

> **Cuidado.** Lo que hay en las carpetas no está en ninguna copia de seguridad de la máquina. Si importa, alguien tiene que hacer copias de ello.

Si tienes dudas, usa un disco.

## Deciden dos personas

Hacen falta dos pasos, y pueden ser de dos personas distintas:

1. **Quien administra el nodo** escribe en un archivo qué carpetas se pueden compartir. No está en la página, a propósito: una página donde se puede escribir cualquier ruta es una manera de leer el
   nodo entero.
2. **Quien tiene el permiso** elige en la página qué máquina ve cada una.

## Un caso real: una galería

Ana tiene 200 GiB de fotografías en `/srv/photos` del nodo. La máquina `gallery` las muestra en la web. También tiene que dejar en `/srv/incoming` las que envían los clientes.

### En el nodo

1. Instala el programa que sirve carpetas a las máquinas:

```sh
sudo apt install virtiofsd
```

2. Copia el ejemplo, y ábrelo:

```sh
sudo cp /usr/share/doc/oxhive/folders.example.toml /etc/oxhive/folders.toml
sudo nano /etc/oxhive/folders.toml
```

3. Escribe al final un bloque para cada carpeta:

```toml
[[folders]]
name = "photos"
path = "/srv/photos"

[[folders]]
name = "incoming"
path = "/srv/incoming"
write = true
```

4. Todo lo que hace una máquina en una carpeta, lo hace como el usuario `oxhive-folders` del nodo. Deja que ese usuario lea la primera carpeta y escriba en la segunda:

```sh
sudo chown oxhive-folders /srv/incoming
sudo -u oxhive-folders ls /srv/photos
sudo -u oxhive-folders head -c1 /srv/photos/beach.jpg | wc -c
sudo -u oxhive-folders find /srv/photos ! -readable
```

Ver el nombre de un archivo no es lo mismo que leerlo. Por eso la segunda línea muestra los nombres, la tercera abre una fotografía tuya y dice `1`, y la última enumera lo que
no se puede leer, que no debería ser nada. Si alguna dice *Permission denied* (permiso denegado), o aparece algo en la lista, corrige los permisos como con cualquier otro usuario.

5. Comprueba el archivo, y activa el servicio:

```sh
sudo /usr/lib/oxhive/oxhive-folders check
sudo systemctl enable --now oxhive-folders
```

### En la página

1. Abre la página de `gallery`. En el panel **Folders of the node** (carpetas del nodo), pulsa **Change** (cambiar).
2. Marca `photos` e `incoming`. En `incoming`, marca también **It can also write** (también puede escribir).
3. Lee **What is lost with them** (lo que se pierde con ellas) y pulsa **Save** (guardar).
4. Si la máquina está en marcha, reiníciala desde la página. Las carpetas se conectan cuando arranca.

### Dentro de la máquina

Cada carpeta se monta por su nombre:

```sh
sudo mkdir -p /srv/photos /srv/incoming
sudo mount -t virtiofs photos /srv/photos
sudo mount -t virtiofs incoming /srv/incoming
```

Para tenerlas después de cada arranque, escribe dos líneas en `/etc/fstab`:

```text
photos    /srv/photos    virtiofs  ro,nofail  0  0
incoming  /srv/incoming  virtiofs  nofail     0  0
```

Con `nofail`, la máquina arranca aunque falte una de ellas.

Lo que añade el nodo se ve dentro al cabo de un segundo, más o menos.

### Si el nodo es un Ubuntu 24.04

Su `virtiofsd` es la versión 1.10, y con ella solo el `root` de la máquina puede crear archivos en una carpeta. El servidor web de `gallery` no es `root`, ni debe serlo, así que no puede dejar
en `incoming` lo que envían los clientes. Haz una de estas dos cosas:

- **Recibe en un disco de la máquina**, y deja que una tarea de `root` dentro de ella copie a `/srv/incoming` lo que ha llegado entero. Es la que hay que elegir si el nodo necesita los archivos.
- **Prescinde de `incoming`**, y guárdalos en un disco de la máquina. Es la que hay que elegir si solo los usa `gallery`, y entonces también están en sus copias de seguridad.

Con `photos` no cambia nada, porque la máquina solo la lee.

## Quién puede leer qué

- **Todo el que tiene la máquina ve lo que hay en sus carpetas.** No compartas una carpeta que tenga más de lo que la máquina necesita.
- **Que sea solo para leer** lo decide el nodo y no la máquina. Ni siquiera su administrador puede escribir ahí.
- **Un enlace de la carpeta que lleva fuera de ella** no da nada del nodo. La máquina busca esa ruta en sus propios archivos.
- **Otra unidad montada dentro de la carpeta** se ve vacía. Compártela con un nombre propio.
- Lo que escribe la máquina pertenece a `oxhive-folders` en el nodo, nunca a `root`.

> **Cuidado.** Los archivos que vienen de una máquina vienen de quien esté dentro de ella. No ejecutes en el nodo un programa que llegó en una carpeta.

Las carpetas del sistema y de Oxhive, como `/etc`, `/root` o `/var/lib/oxhive`, se rechazan aunque alguien las escriba en el archivo.

## Copias, copias de seguridad y otros nodos

Una copia de `gallery`, o una copia de seguridad suya restaurada como otra máquina, pide los mismos nombres. En otro nodo, `photos` podría ser otra carpeta con otras cosas. Por eso esa
máquina no arranca hasta que alguien con el permiso abre **Folders of the node** y guarda cuáles puede ver. Para dejarla sin ninguna, guarda sin marcar nada.

Una máquina con carpetas se puede mover a otro nodo cuando está apagada. Allí hay que volver a aceptar sus carpetas.

## Qué puede ir mal

**The administrator of this node has not allowed any folder.** (El administrador de este nodo no ha permitido ninguna carpeta.) El archivo todavía no tiene ninguna. Escríbela, y ejecuta `sudo systemctl restart oxhive-folders`. Las máquinas en marcha no lo notan.

**This node does not share a folder called …** (Este nodo no comparte ninguna carpeta llamada …) Su nombre ya no está en el archivo, o la máquina vino de otro nodo. Quítala en la página, o escríbela en el archivo.

**The folder … is only to be read in this node.** (La carpeta … es solo para leer en este nodo.) Añade `write = true` en su bloque, si quieres que la máquina escriba.

**It cannot start with the folder ….** (No puede arrancar con la carpeta ….) La carpeta no está, o una parte de su ruta es un enlace. Si está en una unidad, mira si está montada. La máquina no
arranca a propósito: sin su carpeta podría escribir en su propio disco lo que era para el nodo, y nadie se daría cuenta.

**What serves the folder … has ended, and the machine does not have it any more. The rest goes on.** (Lo que sirve la carpeta … ha terminado, y la máquina ya no la tiene. Lo demás sigue.) Apaga la máquina y arráncala desde la página. No basta con reiniciarla desde dentro.

**The folder … does not answer, and what the machine asks of it waits.** (La carpeta … no responde, y lo que la máquina le pide espera.) Mira la unidad de la carpeta: una unidad de red cuyo servidor está apagado, o una unidad que falla. Cuando responde, la carpeta sigue sola.

**Permission denied (permiso denegado), dentro de la máquina.** El usuario `oxhive-folders` no puede hacerlo en el nodo: pruébalo ahí, como arriba. Si es al crear un archivo, y el nodo es un Ubuntu 24.04, mira
[qué hacer en ese caso](#si-el-nodo-es-un-ubuntu-2404).

**unknown filesystem type 'virtiofs'.** (Tipo de sistema de archivos desconocido.) El Linux de dentro es anterior al 5.4, o se hizo sin él.

**No se puede proteger con la alta disponibilidad, ni mover en marcha.** Tiene carpetas. Quítaselas antes.

## Pruébalo

**1.** Comparte `/srv/photos` solo para leer. Dentro, como `root`, intenta borrar un archivo. Después prueba `mount -o remount,rw`. ¿Funciona?

<details><summary>Respuesta</summary>

No, ninguna de las dos cosas. El nodo la da solo para leer, y lo que la máquina diga de su propio montaje no cambia nada.

</details>

**2.** En `/srv/photos` hay un enlace que lleva a `/etc/hostname`. ¿Qué ve la máquina cuando lo abre?

<details><summary>Respuesta</summary>

Su propio nombre. El enlace se sigue dentro de la máquina, en sus propios archivos.

</details>

**3.** Necesitas las fotografías en una máquina protegida por la alta disponibilidad. ¿Qué haces?

<details><summary>Respuesta</summary>

No se puede usar una carpeta del nodo. Ponlas en un servidor de archivos al que la máquina llegue por la red, o en un disco de la máquina.

</details>

## Todos los ajustes

En `/etc/oxhive/folders.toml`:

| Ajuste | Qué es | Si falta |
|---|---|---|
| `user` | El usuario que ejecuta Oxhive | Tiene que estar: `oxhive` |
| `as` | El usuario cuyos permisos cuentan en las carpetas. No `root` | `oxhive-folders` |
| `[[folders]]` `name` | Cómo se llama en la página y dentro. Hasta 32 letras minúsculas, cifras o guiones | |
| `[[folders]]` `path` | La ruta completa, sin enlaces | |
| `[[folders]]` `write` | Si se puede dejar que una máquina escriba | No |

En la página:

| Función | Dónde | Quién puede usarla |
|---|---|---|
| **Change** | **Folders of the node**, en la página de la máquina | Administrador de todo, o quien tiene *Share folders of the node with machines* (compartir carpetas del nodo con máquinas) |
| **It can also write** | El mismo diálogo, si el archivo lo permite | Lo mismo |

Para programas, `GET /vms/{id}/folders` dice cuáles hay y cuáles quiere la máquina, y `PUT /vms/{id}/folders` las cambia.

Funciona con Linux en x86-64, y no con máquinas para [ARM](../../ARM.md). Windows necesitaría WinFsp y el servicio VirtIO-FS de los controladores de VirtIO.

## Para saber más

- [Carpetas del nodo dentro de una máquina](../../FOLDERS.md): cómo está confinado, y qué se probó. En inglés.
- Las [ubicaciones](21-locations.md) son otra cosa: dónde se guardan los discos de las máquinas.
