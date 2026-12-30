<!-- made from a50da736, text 3c8df60b86bc -->
# Plantillas y cloud-init

[English](../11-templates-and-cloud-init.md)

Al final de este capítulo podrás preparar un sistema una vez y crear diez máquinas a partir de él, cada una con su propio nombre, su propio usuario y su propia
dirección. Antes de empezar, lee [Máquinas](10-machines.md).

Esto se hizo con Ubuntu 24.04 en un servidor virtual, pidiendo por la API lo que pide la página: una copia, una plantilla con una máquina enlazada, una copia de
seguridad restaurada, y las tarjetas de red, arranque tras arranque.

## Maneras de tener otra

Tienes una máquina que funciona y necesitas una más como ella.

| | Qué hace | Cuándo |
|---|---|---|
| **Copy…** (copiar) | Con la máquina apagada. Copia sus discos enteros. La nueva no depende de la primera | Una máquina más |
| **Copy it as it is now…** (copiarla como está ahora) | Con la máquina en marcha. Crea de 1 a 20 en segundos, que [comparten sus discos](#una-copia-de-una-máquina-en-marcha) hasta que los separas | Un ensayo antes de un cambio, con los datos de hoy |
| **Turn into template…** (convertir en plantilla) y **New machine…** (máquina nueva) | Congela una máquina preparada, y crea otras que solo guardan lo que tienen distinto de ella | Varias máquinas iguales |
| Restaurar su [copia de seguridad](31-restore.md) como otra máquina | Lo mismo que una copia, pero como estaba aquel día | La primera ya no está |

Una **plantilla** es una máquina que ya no arranca. Solo está ahí para crear otras a partir de ella.

![Dos copias completas tienen todo el disco cada una. Dos máquinas enlazadas guardan solo sus diferencias y leen el resto de la plantilla](img/11-linked.svg)

Una máquina **enlazada** (linked) está lista en un momento y es pequeña. A cambio, necesita para siempre el disco de la plantilla. Por eso Oxhive no te deja
borrar ni cambiar una plantilla mientras haya una máquina enlazada a ella.

> **Cuidado.** Todas las máquinas enlazadas leen el mismo disco de la plantilla. Si falla la unidad donde está, fallan todas. Sus copias de seguridad son
> completas, y se restauran sin la plantilla.

## Un sistema que se configura solo

Diez máquinas del mismo disco tendrían el mismo nombre, la misma contraseña y las mismas claves. Algo tiene que hacer distinta a cada una.

En Linux eso lo hace **cloud-init**, un pequeño programa dentro del sistema que busca instrucciones en el primer arranque. La mayoría de las distribuciones
publican *imágenes de nube* (cloud images): discos con un sistema ya instalado que lo lleva. No las instalas. Las arrancas y les dices quiénes son.

![Escribes el nombre, el usuario y la clave. Oxhive los pone en un disco, y cloud-init lo lee dentro en el primer arranque](img/11-cloud-init.svg)

En Oxhive esas instrucciones son la **Initial configuration** (configuración inicial) de la máquina. Con un sistema que no tiene cloud-init, como uno que
instalaste tú desde un disco de instalación o Windows, no hacen nada.

Las imágenes de nube de FreeBSD tienen su propio programa para esto. Pone el nombre, el usuario, las claves y la contraseña. Ahí hay tres diferencias. Deja
marcado **Install the QEMU guest agent**, porque `sudo` viene con él. Deja la dirección en **Automatic**, porque una fija se queda sin su puerta de enlace. Y una
tarjeta que añadas después hay que configurarla dentro.

## Un caso real: tres servidores web iguales

Ana necesita tres servidores web pequeños para tres tiendas, con los mismos programas y nombres distintos.

### 1. La primera

1. En **Images** (imágenes), abre la pestaña **Disk images** (imágenes de disco). Pulsa **From an address…** (desde una dirección) y da la dirección de la imagen
   de nube de Ubuntu, de su [propia página](https://cloud-images.ubuntu.com/). O descárgala en tu ordenador y usa **Upload image** (subir una imagen).
2. Pulsa **Create machine…** (crear una máquina) junto a ella. Llámala `base`. En **Firmware** elige **UEFI**, y en **Disk bus** (conexión del disco), **VirtIO,
   fastest** (el más rápido). Las imágenes de nube tienen el controlador.
3. En **Initial configuration**, elige **Set by Oxhive** (la pone Oxhive) y escribe el usuario `ana` y tu clave pública de SSH. Es la línea de un archivo que
   termina en `.pub`, como `~/.ssh/id_ed25519.pub`.
4. Pulsa **Import** (importar). Cuando termine, arranca la máquina.

Después de uno o dos minutos puedes entrar con `ssh ana@` y la dirección de la máquina, sin contraseña.

### 2. Lo que tendrán las tres

Dentro de `base`, instala lo que es común a todas:

```sh
sudo apt update && sudo apt upgrade
sudo apt install nginx
```

No pongas en ella nada que tenga que ser distinto o secreto: ni datos de un cliente, ni la contraseña de una base de datos, ni un certificado. Lo que haya ahí
estará en todas las máquinas.

### 3. Déjala como nueva

El sistema ya ha anotado quién es. Haz que lo olvide, para que cada máquina nueva lo decida otra vez:

```sh
sudo cloud-init clean --logs --machine-id
sudo rm -f /etc/ssh/ssh_host_*
sudo poweroff
```

La primera línea tiene dos efectos. El próximo arranque volverá a ser un primer arranque. Y el número de `/etc/machine-id`, por el que Linux se conoce a sí
mismo, se crea de nuevo.

> **Cuidado.** No te saltes esto. Dos máquinas con el mismo `machine-id` pueden pasar por la misma en una red donde otro aparato da las direcciones, y las dos
> reciben la misma dirección. Entonces funciona una o funciona la otra, nunca las dos.

No vuelvas a arrancar `base` después de esto. Si lo haces, repítelo.

### 4. La plantilla

En el menú de `base`, pulsa **Turn into template…**. Lee el aviso y acepta. La máquina está ahora en **Templates** (plantillas) en la lista, y **Start**
(arrancar) está desactivado.

### 5. Las tres máquinas

1. En el menú de la plantilla, pulsa **New machine…**.
2. Llámala `shop-one`. En **Disks** (discos), deja **Linked, stores only the differences** (enlazada, guarda solo las diferencias).
3. En **Configuration** (configuración) deja **Same as the original, with a new host name** (la misma que la original, con un nombre nuevo). El usuario y la
   clave son los de `base`, y el nombre es el de la máquina.
4. Pulsa **Create** (crear), y arráncala.

Hazlo otra vez con `shop-two` y `shop-three`. Si te vale una palabra con un número, haz las tres a la vez: llámala `shop` y escribe 3 en **How many** (cuántas), y son `shop-1`, `shop-2` y `shop-3`. En **Hardware** de cada una, **Linked to** (enlazada a) dice la plantilla. En la plantilla, **Linked machines**
(máquinas enlazadas) dice las tres.

Cada máquina recibe su propia dirección de red (MAC). Los puertos publicados no se copian, porque dos máquinas no pueden tener el mismo puerto del nodo. Da a
cada una el suyo.

### 6. El mes que viene

Hay actualizaciones. Las tres máquinas ya van por su cuenta: cada una se actualiza dentro, como cualquier otra. La plantilla no cambia debajo de ellas.

Para las máquinas que crees desde ahora, haz una plantilla nueva: **Full copy…** (copia completa) de la antigua, arráncala, actualízala, déjala otra vez como
nueva, y conviértela en plantilla. Borra la antigua cuando no haya ninguna máquina enlazada a ella.

## La configuración inicial, campo por campo

| Campo | Qué es |
|---|---|
| **Configuration** | **None** (ninguna) deja el sistema como está. **Set by Oxhive** abre el resto |
| **Host name** (nombre del equipo) | El nombre dentro. Si está vacío, el de la máquina |
| **User** (usuario) | Hasta 32 letras minúsculas, cifras, `-` o `_`. No `root`. Ocupa el lugar del usuario habitual de la imagen, con su permiso para usar `sudo` |
| **SSH public keys** (claves públicas de SSH) | Una en cada línea, hasta 32. La pública, nunca la otra |
| **Password** (contraseña) | **None, only SSH keys** (ninguna, solo claves SSH), que es lo mejor; **A new one** (una nueva); o **Keep the current one** (conservar la actual) si tenía una |
| **Address** (dirección) | **Automatic (DHCP)** (automática), o **Fixed** (fija) con su dirección y prefijo (`192.0.2.10/24`), su **Gateway** (puerta de enlace) y hasta 4 **DNS servers** (servidores DNS) |
| **Install the QEMU guest agent** (instalar el agente invitado de QEMU) | Lo instala en el primer arranque. Entonces necesita Internet. [Para qué sirve](10-machines.md#el-agente-invitado) |

La contraseña también te sirve para entrar con la consola de texto: sin ella no puedes, porque ahí una clave no vale. Si falla la red de una máquina, una
contraseña es la única entrada desde la página.

**Address** es para la primera tarjeta de red. Las demás piden la suya en su red. Una tarjeta que añadas después se configura en el próximo arranque.

Lo observamos en Ubuntu 24.04: una segunda tarjeta con una dirección fija la tuvo desde el primer arranque, y una tercera, añadida después, tuvo la suya tras el
siguiente. Seguía siendo el mismo sistema, y su primera tarjeta conservó su dirección.

Una máquina que se configuró antes de que Oxhive configurara todas las tarjetas se queda como estaba: solo se configura su primera tarjeta, y nadie toca lo que
escribiste a mano para las demás. Vuelve a guardar su **Initial configuration…** y se configuran todas sus tarjetas. Antes lee [Cambiarla
después](#cambiarla-después).

### Cambiarla después

Con la máquina apagada, **Initial configuration…** está en su menú. El diálogo lo dice con claridad: *Saving makes the system configure itself again on the next
start, as if it were new.* (Al guardar, el sistema se configura otra vez en el próximo arranque, como si fuera nuevo.) Piensa en tres cosas:

- Las claves por las que SSH conoce a la máquina pueden crearse de nuevo. Tu ordenador te avisará de que la máquina ha cambiado.
- No deshace nada. Si cambias el usuario, el anterior se queda dentro, con sus archivos y su clave. Bórralo a mano.
- Lo que escribiste a mano en el archivo de red de cloud-init se pierde en cada arranque. En Ubuntu ese archivo es `/etc/netplan/50-cloud-init.yaml`. Escribe lo
  tuyo en otro archivo al lado. Hicimos las dos cosas: lo que había en el primero había desaparecido después del siguiente arranque, y lo que había en el otro
  se quedó y se tuvo en cuenta.

### La contraseña

Oxhive no guarda la contraseña, solo un hash: una cifra que se calcula con ella y que no permite volver a ella. El hash está en los ajustes de la máquina y en
sus copias de seguridad. Quien es `root` dentro de la máquina puede leerlo. No uses ahí una contraseña que uses en otro sitio.

## Una copia de una máquina que instalaste tú

**Copy…** también funciona con un sistema sin cloud-init, y con Windows. La copia es exacta, y su sistema cree que es el original. Si las dos estuvieran en la
misma red, podrían recibir la misma dirección.

Por eso una copia sin configuración inicial **arranca aparte**: tiene sus tarjetas de red, pero no están conectadas a nada. Si su [agente
invitado](10-machines.md#el-agente-invitado) responde y es un Linux, Oxhive le da otro nombre y otra identidad, y la arranca otra vez en sus redes. Necesita dos
arranques, y tú no haces nada.

En estos casos te espera, y su página dice por qué:

- No tiene agente, o es Windows.
- Tiene una dirección fija. Cámbiala antes desde su pantalla.

Después pulsa **Connect to its networks…** (conectar a sus redes) en su página. Una copia con una configuración inicial, o con todas sus tarjetas en NAT, está
en sus redes desde el primer arranque.

Piensa también en qué más no puede estar dos veces:

- **Su lugar en un dominio**, si está en uno.
- **El trabajo que hace sola.** Una copia de la tienda también envía las cartas a los clientes.
- **Windows** tiene números propios y una licencia. Para hacer muchos a partir de uno, prepáralo con la herramienta de Microsoft para eso,
  [Sysprep](https://learn.microsoft.com/windows-hardware/manufacture/desktop/sysprep--system-preparation--overview), y mira qué permite tu licencia.

Si la máquina tiene un TPM, la copia recibe otro, vacío. Un disco cifrado con BitLocker pedirá su clave de recuperación. Tenla a mano, o descifra el disco antes
de hacer una plantilla. [Windows](15-windows.md) cuenta más.

### Una copia de una máquina en marcha

Ana quiere probar una actualización en `shop` sin pararla, y con los pedidos de hoy.

1. En el menú de `shop`, pulsa **Copy it as it is now…**.
2. Escribe **Name** (nombre) y **How many** (cuántas). Deja marcado **Start them** (arrancarlas), y pulsa **Copy**.

`shop` sigue en marcha. La copia arranca desde los discos tal como están en ese instante, como después de un corte de luz, y no desde la memoria. Si el agente
invitado responde, antes sus archivos están en reposo. Después la copia pasa por lo que se dijo arriba: arranca aparte, recibe otro nombre y otra identidad, y
arranca otra vez en sus redes. Con imágenes de nube de 1 GiB de memoria, una copia se pudo usar después de 36 a 63 segundos
([medidas](../../COPIES.md#the-identity), en inglés).

La copia no ocupa casi nada, porque lee de los discos de `shop` lo que no ha cambiado. Mientras lo hace:

- `shop` no se puede borrar ni mover, y lo que reescribe se guarda para la copia. Su página dice cuánto es.
- De la copia no se puede hacer una copia de seguridad, ni se puede copiar, mover o proteger, y no tiene instantáneas.

Si te la vas a quedar, pulsa **Give it disks of its own…** (darle discos propios) en su página, o **Separate it…** (separarla) en la de `shop`. Todo se copia en
segundo plano, y las dos siguen en marcha. También puedes pedirlo desde el principio, con **Give them disks of their own** (darles discos propios). Si no te la
vas a quedar, bórrala.

Una máquina protegida por la [alta disponibilidad](62-high-availability.md) no se puede copiar en marcha.

### Una copia de seguridad restaurada como otra máquina

Es el mismo caso: la máquina restaurada cree que es la original. Oxhive busca la original en este nodo y en los que están emparejados con él.

| La original | La máquina restaurada |
|---|---|
| Ya no está | Está en sus redes desde su primer arranque. Nadie te pregunta nada |
| Está, y elegiste **A new one** (una nueva) en **Network address** (dirección de red) | Arranca aparte, y su agente la conecta como a una copia. Sin agente, la conectas tú |
| Está, y dejaste **The one it had** (la que tenía) | Arranca aparte hasta que la conectes. Solo una de las dos puede usar esa dirección a la vez |
| No se sabe, porque un nodo no responde | Arranca aparte, y su página dice qué nodo |

Si perdiste una máquina y la restauras, estás en la primera línea. Si un nodo está apagado y sabes que la original no está ahí, pulsa **Connect to its
networks…**.

## Qué puede ir mal

**No puedes entrar, y la máquina pide una contraseña que nunca pusiste.** cloud-init no hizo su trabajo. Abre la [consola de
texto](14-screen-and-keyboard.md) y lee el arranque. Las causas habituales son una imagen sin cloud-init, y un sistema que ya había hecho su primer arranque:
vuelve a *Déjala como nueva*.

**Invalid SSH public key: paste one whole line of a .pub file for each key.** (Clave pública de SSH no válida: pega una línea entera de un archivo .pub por cada
clave.) Lo habitual es que la línea se partiera en dos al copiarla, o que sea la clave privada. Si pegaste la privada, no se guardó nada, pero no la dejes en el
portapapeles.

**The address must include its prefix length, such as 192.0.2.10/24.** (La dirección debe incluir la longitud de su prefijo, como 192.0.2.10/24.) La cifra
después de la barra dice lo grande que es la red. En casa es casi siempre 24. Mira [Las ideas de las redes](40-network-ideas.md).

**The gateway must be another address of the same kind.** (La puerta de enlace debe ser otra dirección del mismo tipo.) La puerta de enlace es tu router, y no
la máquina. Las dos tienen que ser IPv4, o las dos IPv6.

**The original has a fixed network address: give the copy its own initial configuration.** (La original tiene una dirección de red fija: da a la copia su propia configuración inicial.) Dos máquinas
no pueden tenerla. Elige **Set by Oxhive** y escribe otra dirección.

**Shut it down first.** (Apágala antes.) Solo una máquina apagada se puede convertir en plantilla, o recibir otra configuración inicial. Para copiar una que no
puede parar, usa [una copia de una máquina en marcha](#una-copia-de-una-máquina-en-marcha).

**While there are machines linked to a template, it cannot be deleted or changed.** (Mientras haya máquinas enlazadas a una plantilla, no se puede borrar ni
cambiar.) Mira cuáles son en **Linked machines**. Para librarte de la plantilla, haz una **Copy…** de cada una, que es entera, y borra la enlazada cuando la
copia funcione.

**Not enough free space: … MiB are needed and there are … MiB.** (No hay bastante espacio libre: hacen falta … MiB y hay … MiB.) Se dice antes de copiar nada.
Elige otra [ubicación](21-locations.md), o una máquina enlazada.

**It makes another machine, and you cannot create any.** (Esto crea otra máquina, y tú no puedes crear ninguna.) Ser administrador de una máquina no basta: una
copia ocupa sitio del nodo. Mira [Personas y roles](50-people-and-roles.md).

## Pruébalo

**1.** Creas tres máquinas enlazadas a partir de una plantilla de 3 GiB y escribes 1 GiB en cada una. ¿Cuánto de la unidad usan, con la plantilla? ¿Y con copias
completas?

<details><summary>Respuesta</summary>

Unos 6 GiB: 3 de la plantilla y 1 de cada una. Con copias completas, unos 15: 3 de la plantilla y 4 de cada una.

</details>

**2.** Encuentras un fallo grave en el sistema de la plantilla, con tres máquinas enlazadas a ella. ¿Basta con corregir la plantilla?

<details><summary>Respuesta</summary>

No, y Oxhive no te deja. Cada máquina se tiene que actualizar dentro. Si el disco de la plantilla cambiara debajo de ellas, sus diferencias ya no encajarían y
las tres se romperían. Haz una plantilla nueva para las próximas.

</details>

**3.** Crea una máquina a partir de una imagen de nube con una clave y sin contraseña. Quítale su tarjeta de red e intenta entrar desde la página. ¿Qué
necesitas?

<details><summary>Respuesta</summary>

Una contraseña. Apágala, abre **Initial configuration…**, y elige **A new one** en **Password**. En el próximo arranque puedes entrar con ella desde la consola
de texto.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Copy…**, **Full copy…** | Menú de una máquina apagada, o de una plantilla | Discos enteros. Sin instantáneas ni puertos publicados | Administrador de todo, o quien puede crear máquinas |
| **Copy it as it is now…** | Menú de una máquina en marcha | De 1 a 20, que comparten sus discos. No de una que está protegida, o que todavía comparte los discos de otra | Administrador de todo, o quien puede crear máquinas |
| **Give it disks of its own…**, **Separate it…** | La página de la copia, y la de la original | Después ninguna necesita a la otra | Administrador de la máquina. Para todas las copias de una, administrador de todo |
| **Cancel copy** (cancelar la copia) | El mismo menú, mientras copia | La detiene y borra lo copiado | Administrador de la máquina |
| **Turn into template…** | Menú de una máquina apagada, con discos | Ya no arranca ni cambia, y pierde su arranque automático | Administrador de la máquina |
| **New machine…** | Menú de una plantilla | **Linked** (enlazada) o **Full copy** (copia completa), con su lugar y su configuración inicial | Administrador de todo, o quien puede crear máquinas |
| **Turn back into machine** (volver a convertir en máquina) | Menú de una plantilla | Solo sin máquinas enlazadas | Administrador de la máquina |
| **Initial configuration…** | Menú de una máquina apagada | [Campo por campo](#la-configuración-inicial-campo-por-campo) | Administrador de la máquina |
| **Connect to its networks…** | La página de una copia, o de una máquina restaurada, que está aparte | Desde entonces es como cualquier otra | Administrador de la máquina |
| **Linked to**, **Linked machines** | **Hardware** | Quién depende de quién | Quien ve la máquina |

Para programas:

| Llamada | |
|---|---|
| `POST /vms/{id}/clone` | Crea otra: `name`, `linked`, y si quieres `id`, `guest` y `locations` |
| `POST /vms/{id}/clone/cancel` | Lo detiene |
| `POST /vms/{id}/copies` | Copia una en marcha: `name`, `count`, `start`, `separate` y `locations` |
| `POST /vms/{id}/separate`, `POST /vms/{id}/copies/separate` | Separa una copia, o todas las de una máquina |
| `PUT /vms/{id}/template` | `{"active": true}` o `false` |
| `GET /vms/{id}/links` | Su plantilla, y las máquinas enlazadas a ella |
| `POST /vms/{id}/connect` | Conecta a sus redes una que está aparte |
| `PUT /vms/{id}/guest` | La configuración inicial, o `null` para quitarla |

[Automatizar](72-automation.md) crea diez máquinas con unas pocas líneas.

## Para saber más

- [Almacenamiento](../../STORAGE.md): qué son los discos enlazados, y en qué ubicaciones pueden estar. En inglés, como la siguiente.
- [Copias](../../COPIES.md): cómo se copia una máquina en marcha, y qué puede hacer cada una mientras tanto.
- [Importar](16-import.md): todos los tipos de imagen que se pueden subir.
- [cloud-init](https://cloudinit.readthedocs.io/): su propia documentación, para lo que va más allá de estos campos.
