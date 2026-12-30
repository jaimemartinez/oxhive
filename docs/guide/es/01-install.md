<!-- made from 056711c7, text b91e7a8dc5da -->
# Instalarlo

[English](../01-install.md)

Al final de este capítulo un ordenador vacío será un nodo de Oxhive, y tendrás su página abierta en tu navegador, con una conexión cifrada, una contraseña que
solo sabes tú y un segundo factor. Necesitas saber qué son un [nodo y una máquina](00-ideas.md). No hace falta que sepas Linux.

Oxhive se instala con una **imagen**: un archivo con el sistema entero del nodo, Debian 13 y Oxhive encima. La escribes en una unidad USB, arrancas el ordenador desde ella y respondes cinco
páginas de preguntas. Con un SSD, copiar el sistema tarda uno o dos minutos.

<!-- Take out this line when the image is published, and make "the page of the download" below a link to it. -->
> **Conviene saber.** La imagen todavía no está publicada. Cuando lo esté, su descarga se enlazará aquí, y el resto del capítulo ya está como será.

> **Cuidado.** El instalador borra entera la unidad que elijas. Además, Oxhive está en una etapa temprana: usa un ordenador que no tenga nada que fueras a echar de menos.

Este capítulo se hizo con la imagen en ordenadores virtuales, con estas mismas órdenes. No se ha probado en un servidor real, ni tampoco los programas que escriben unidades USB.

## Qué ordenador necesitas

| | Como mínimo | Mejor |
|---|---|---|
| Procesador | De 64 bits, Intel o AMD, con virtualización (Intel la llama VT-x, AMD la llama AMD-V) | Uno con más núcleos: las máquinas los comparten |
| Memoria | 4 GiB | 16 GiB o más. Es lo primero que se acaba |
| Unidad | 40 GB, que se pueda borrar entera. El instalador acepta desde 17 GB, con poco sitio para máquinas | Un SSD, y una segunda unidad para las copias de seguridad |
| Red | Una tarjeta con su cable. La wifi no sirve | Una dirección fija |

La primera columna es lo que necesitas para seguir esta guía con una o dos máquinas Linux pequeñas, no un límite del programa. No hay que instalar antes ningún otro sistema: la imagen trae el suyo.
También necesitas otro ordenador, para escribir la imagen y para abrir la página.

**Activa ahora la virtualización**, en la configuración del ordenador. Se abre al encenderlo, con una tecla como `F2` o `Del` (`Supr`). Busca allí "Virtualization", "VT-x" o "SVM". Sin
ella las máquinas también funcionan, pero tan despacio que no querrás usarlas.

**Secure Boot** (arranque seguro) puede quedarse activado. Las partes que arrancan el nodo son las de Debian, con su firma.

### Si falla la unidad del nodo

**Con dos unidades, el instalador hace un espejo**: las dos tienen lo mismo, y el nodo sigue y arranca con cualquiera de ellas. Es la mejor respuesta, y la más fácil. Sirven dos unidades del mismo tamaño, conectadas dentro del ordenador.
[Cómo se elige](#dos-unidades-como-espejo) está más abajo, y [el día que falle una](28-the-drives-of-the-system.md) tiene su propio capítulo.

Si el nodo solo tiene una unidad y falla, el nodo no arranca, y las máquinas que solo estaban en ella se pierden. Hay otras maneras de prepararse para ese día:

- **Una segunda unidad más tarde.** La página [la añade](28-the-drives-of-the-system.md#un-nodo-con-una-unidad) con el nodo en marcha.
- **Una tarjeta RAID**, que hace un espejo de dos unidades antes de instalar. El instalador las ve como una. Activa los avisos de la tarjeta o del servidor, porque Oxhive no dice cuándo falla una de las
  dos. El RAID que ofrecen algunas placas base sin tarjeta no cuenta.
- **[Copias de seguridad](30-backups.md)** en otra unidad o, mejor, en otro ordenador. Vuelves a instalar en una unidad nueva, y restauras.
- **Varios nodos**, con [alta disponibilidad](62-high-availability.md) y los discos en una unidad compartida.

Un espejo no sustituye a las copias de seguridad: lo que se borra por error se borra en las dos unidades.

## Consigue la imagen y compruébala

En la página de la descarga hay dos archivos: la imagen, `oxhive-VERSION-amd64.iso`, y `SHA256SUMS`, un texto con su **suma**. La suma es un número largo que cambia si cambia una sola letra del
archivo. Pon los dos en la misma carpeta, y comprueba que la imagen llegó entera. En Linux:

```sh
sha256sum -c SHA256SUMS
```

Tiene que decir `OK` junto al nombre. En un Mac, lo mismo es `shasum -a 256 -c SHA256SUMS`. En Windows, abre PowerShell en esa carpeta y compara a ojo lo que escriben estas dos:

```text
Get-FileHash oxhive-*.iso
Get-Content SHA256SUMS
```

Si no son iguales, vuelve a descargar la imagen. No instales con ella.

## Escríbela en una unidad USB

Hace falta una unidad USB de 1 GB o más. **Se borra todo lo que tiene.** No sirve copiar el archivo a la unidad como se copia una fotografía: hay que escribirlo con un programa.

- **Windows**: [Rufus](https://rufus.ie). En **Device** (dispositivo) elige la unidad USB, en **Boot selection** (elección de arranque) la imagen, y pulsa **Start** (empezar). Si pregunta cómo escribirla, elige el modo **DD**.
- **Windows, macOS o Linux**: [balenaEtcher](https://etcher.balena.io). Elige la imagen, elige la unidad USB, y escríbela.
- **Linux, en una terminal**: mira el nombre de la unidad USB con `lsblk`, como `sdX`, y escríbela entera, sin número al final.

  ```sh
  sudo dd if=oxhive-VERSION-amd64.iso of=/dev/sdX bs=4M conv=fsync status=progress
  ```

- **macOS, en una terminal**: `diskutil list` dice su nombre, como `disk4`.

  ```sh
  diskutil unmountDisk /dev/disk4
  sudo dd if=oxhive-VERSION-amd64.iso of=/dev/rdisk4 bs=4m
  ```

> **Cuidado.** `dd` no pregunta nada. Con el nombre de otra unidad, borra esa. Mira el tamaño antes de pulsar Enter.

Al terminar, tu ordenador puede decir que no puede leer la unidad USB, y ofrecerse a formatearla. Di que no.

### Sin una unidad USB

- **Un servidor con tarjeta remota**, como iDRAC, iLO u otra con IPMI: abre su consola en el navegador, busca el CD virtual o "virtual media" (medios virtuales), y dale el archivo de la imagen. Después
  elige arrancar desde él. Respondes desde tu silla.
- **Una máquina virtual**, para verlo antes de darle un ordenador: dale la imagen como CD, un disco de 40 GB y 4 GiB de memoria. Para que dentro funcionen las máquinas de Oxhive, el programa que
  la ejecuta tiene que pasarle la virtualización del procesador, lo que suele llamarse "nested" (anidada).

## Arranca desde ella

Conecta la unidad USB y el cable de red, enciende el ordenador y pulsa la tecla que elige desde dónde arrancar. Suele ser `F12`, `F11`, `F8` o `Esc`, y casi siempre la dice la primera pantalla. Elige
la unidad USB.

![El menú de la imagen: instalar, instalar en texto, en texto por el puerto serie, y con gráficos sencillos](../img/01-menu.png)

A los cinco segundos toma sola la primera línea, y con eso no se escribe nada. Las demás son para cuando la primera no sirve:

| Línea | Cuándo |
|---|---|
| **Install Oxhive** (instalar) | Casi siempre |
| **Install Oxhive (in text)** (en texto) | Las mismas preguntas en texto, para un ordenador con poca memoria o una pantalla rara |
| **Install Oxhive (in text, by the serial port)** (en texto, por el puerto serie) | Un servidor sin pantalla, con un cable en su puerto serie |
| **Install Oxhive (simple graphics, if the screen stays black)** (gráficos sencillos, si la pantalla se queda negra) | La primera deja la pantalla negra |

## Responde a las preguntas

Todo se hace con el teclado. **Tab** va al campo siguiente, las **flechas** eligen, **Enter** (Intro) sigue, y **Esc** vuelve atrás. No hace falta ratón. Hasta la última página no se escribe nada en ninguna unidad, así que puedes dejarlo
apagando el ordenador. Las preguntas están en inglés o en español, y aquí se ven en español.

### 1. Idioma, teclado y zona horaria

![La primera página: el idioma, el teclado con un campo para probarlo, y la zona horaria, con Madrid elegida](img/01-language.png)

- **Idioma** es solo el del instalador.
- **Teclado** es también el de la pantalla del nodo. Escribe algunos símbolos en el campo de abajo, los de tu contraseña, y mira que salgan bien.
- **Zona horaria**: escribe tu ciudad o tu país, y elige la línea. Es el reloj con el que empiezan las copias de seguridad automáticas.

### 2. La unidad

![Las unidades, cada una con su modelo, su tamaño, su número de serie y lo que contiene, y ninguna elegida](img/01-drives.png)

El instalador las llama discos. Cada una se muestra con su modelo, su tamaño, su número de serie y lo que contiene ahora. Ninguna viene elegida, y la unidad USB del instalador no se puede elegir. **Se borra todo lo que hay en la que elijas. Las demás
no se tocan.** Si falta una, conéctala: aparece sola.

Si la unidad tiene algo, hay una página más. Dice lo que se perdería, y pide los cuatro últimos caracteres de su número de serie, que están arriba. Es para que mires cuál es.

![Una unidad con Windows: se ven sus particiones, y pide los cuatro últimos caracteres del número de serie](img/01-not-empty.png)

Si no es la que pensabas, **Elegir otro disco**.

#### Dos unidades, como espejo

Si hay otra unidad que se pueda usar, el instalador pregunta por una segunda. La que es como la primera sale recomendada. Las que no pueden ir con ella dicen por qué. Ninguna viene elegida.

![La segunda unidad: solo un disco, uno más grande con datos, o uno que es como el primero y se recomienda](img/01-second.png)

- **Un segundo disco**: los dos tienen lo mismo, y el nodo sigue si falla uno. También se borra, y si tiene algo, pide los cuatro últimos caracteres de su propio número de serie.
- **Solo un disco**: si falla, se pierde el nodo. Puedes añadir el segundo más tarde, desde la página.

La más pequeña de las dos dice cuánto sitio hay. Antes de borrar nada, la última página muestra las dos, cada una con su número de serie.

![La última página: las dos unidades que se borrarán, y las que no se tocan](img/01-review-two.png)

### 3. La red

![La red: la tarjeta, con su cable, y una dirección fija con su puerta de enlace y su servidor de nombres](img/01-network.png)

Si hay varias tarjetas, elige la del cable que va a tu red. Después, la dirección, que es donde encontrarás la página:

- **Automática**: la da tu router. Basta para probar, pero un día puede dar otra.
- **Fija**: mejor para un servidor. Escribe una dirección de tu red que no use nadie, con su prefijo, como `192.0.2.10/24`; la **Puerta de enlace**, que es la dirección de tu router; y el **DNS**, el
  servidor de nombres, que a menudo también es el router. Si no las sabes, elige **Automática** y pide a tu router que dé a este ordenador siempre la misma.

### 4. El nombre y la contraseña

![El nombre del servidor, y la contraseña escrita dos veces, que son iguales](img/01-access.png)

El nombre distingue este nodo de los demás. Si vas a tener varios, no lo repitas.

La contraseña necesita 10 caracteres como mínimo. Una frase de cuatro o cinco palabras es más fácil de recordar que una palabra con símbolos, y más difícil de adivinar. **F2** muestra lo que escribes. Es la contraseña de dos usuarios, que desde
ahora van por separado: `admin`, que entra en la página, y `root`, que entra en la pantalla del nodo.

### 5. La última mirada

![El resumen: la unidad que se borra, la red, el nombre, y el botón Borrar e instalar](img/01-review.png)

Vuelve a leer cuál es la unidad. **Borrar e instalar** es el botón que escribe. Antes de él, no se ha tocado nada.

Prepara la unidad, copia el sistema y lo lee otra vez entero para ver que la unidad lo guardó. No lo apagues mientras tanto. Si se va la luz, vuelve a instalar desde el principio.

![Oxhive está instalado: la dirección de la página, también como código QR, y el botón Reiniciar](img/01-done.png)

Apunta la dirección, saca la unidad USB y pulsa **Reiniciar**.

## El primer arranque

El primer arranque tarda un poco más que los siguientes, porque el nodo crea sus propias claves. Después su pantalla muestra esto, y ahí se queda:

![La pantalla del nodo: su nombre, la dirección de su página y la huella de su certificado](../img/01-console.png)

Está en inglés. La **huella** (fingerprint) es un número largo que pertenece al certificado de tu nodo y a ningún otro. Déjala a la vista: la necesitas ahora.

## La primera entrada

**1.** Desde tu ordenador, en la misma red, abre la dirección que dice la pantalla, como `https://192.0.2.10:8443`. Empieza por `https`.

**2.** El navegador avisa de que no se fía del certificado. Hace bien: no lo ha firmado nadie que él conozca, porque lo hizo el propio nodo. No puede distinguir
tu nodo de alguien que se hace pasar por él. Tú sí puedes: abre el certificado en el aviso, busca "SHA-256", y compáralo con el de la pantalla del nodo. Si son iguales,
sigue. Si no, no escribas ahí tu contraseña.

Lo haces una vez en cada navegador. El certificado dura algo más de dos años, y después hay uno nuevo con otra huella.

**3.** Inicia sesión con `admin` y la contraseña que escribiste en el instalador.

![La primera pantalla pide el usuario y la contraseña](../img/01-login.png)

Si alguien más vio esa contraseña, cámbiala: haz clic en tu nombre, arriba a la derecha, después en **My account** (mi cuenta), y en **Change password…** (cambiar la contraseña). La de `root` no cambia con ella.

## El segundo factor

Con un **segundo factor**, quien te robe la contraseña no puede entrar: también necesita algo que tienes tú, como tu teléfono. La página de Oxhive puede borrar
todas las máquinas, así que actívalo.

Necesitas una aplicación de autenticación en tu teléfono. Vale cualquiera que dé códigos de seis cifras.

**1.** En **My account**, junto a **Second factor** (segundo factor), haz clic en **Turn on…** (activar), y escribe tu contraseña.

**2.** Oxhive muestra un código QR. En la aplicación, añade una cuenta y apunta con la cámara. Sin cámara, escribe en la aplicación la clave que hay
debajo, como una cuenta "por tiempo" de seis cifras. Si estás leyendo la página en el propio teléfono, **open it on this device** (ábrelo en este dispositivo) la lleva a la aplicación.

![El código QR para la cámara, la misma clave para escribirla a mano, y el campo para el código que da la app](../img/01-second-factor.png)

**3.** Escribe el código que muestra la aplicación. Hasta que lo hagas no cambia nada, así que una clave mal copiada no te deja fuera.

**4.** Oxhive muestra los **recovery codes** (códigos de recuperación). Cada uno te deja entrar una vez si pierdes el teléfono. Guárdalos en papel o en tu
gestor de contraseñas, no en el teléfono. No se vuelven a mostrar.

Desde ahora pide un código después de la contraseña. [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md) explica la otra manera, que es más
rápida: tu huella dactilar o una llave de seguridad.

## Una terminal en el nodo

Casi todo se hace en la página. Para lo demás, esta guía dice "en una terminal del nodo". Allí eres `root`, el usuario de su Linux que puede hacerlo todo. Es el único que hay, así que las órdenes de
esta guía están escritas tal cual, sin `sudo`, que el nodo no tiene. Hay dos maneras de tener una.

**En la pantalla y el teclado del nodo.** Pulsa Enter si no ves `login:`, escribe `root`, y después la contraseña. No se muestra nada mientras la escribes. Pruébalo:

```sh
oxhive status
```

```text
MODULE               STATE          PID   RESTARTS  LAST EXIT
vm                   running      12063          0  -
watch                running      12064          0  -
advice               running      12066          0  -
far                  running      12065          0  -
```

Cada línea es un **módulo**, un programa de Oxhive que hace un trabajo. `vm` es el que ejecuta las máquinas y da la página. `running` significa que está en marcha. Para salir, escribe `exit`.

**Desde otro ordenador, por SSH.** Viene apagado, y por él `root` solo entra con una **clave**, un archivo que ocupa el lugar de la contraseña. Esto se hace una vez.

**1.** En tu ordenador, crea una clave si no tienes ninguna. Pulsa Enter en cada pregunta.

```sh
ssh-keygen -t ed25519
```

**2.** En la pantalla del nodo, activa SSH y deja entrar la contraseña por un momento:

```sh
echo 'PermitRootLogin yes' > /etc/ssh/sshd_config.d/first-key.conf
systemctl enable --now ssh
systemctl reload ssh
```

**3.** En tu ordenador, copia la clave al nodo. Pide la contraseña de `root`.

```sh
ssh-copy-id root@192.0.2.10
```

Windows no tiene esa orden. En PowerShell, esto hace lo mismo:

```text
type $env:USERPROFILE\.ssh\id_ed25519.pub | ssh root@192.0.2.10 "mkdir -p .ssh && cat >> .ssh/authorized_keys"
```

**4.** En la pantalla del nodo, cierra otra vez esa puerta:

```sh
rm /etc/ssh/sshd_config.d/first-key.conf
systemctl reload ssh
```

Desde ahora, `ssh root@192.0.2.10` entra con tu clave, y nadie entra con una contraseña. Los archivos se copian con `scp` de la misma manera.

En una terminal, los archivos se cambian con `nano`: `nano /etc/oxhive/oxhive.toml`. Te mueves con las flechas y escribes. Para guardar, pulsa `Ctrl+O` y después Enter. Para salir, `Ctrl+X`.

## Dos puertas

![El puerto 8080 solo responde al propio nodo. El puerto 8443 está cifrado, y es el de los demás ordenadores](img/01-doors.svg)

Un **puerto** es un número que dice para qué programa de un ordenador es una conexión. Oxhive abre el 8080 solo para el propio nodo, porque lo que pasa por él
no está cifrado: en una red, otros podrían leer tu contraseña. Para el resto está **HTTPS**, el cifrado, en el 8443. La imagen deja los dos así.

Para usar otro puerto, abre el archivo que lo decide, cambia el 8443 y reinicia el servicio. Las máquinas que están en marcha no lo notan.

```sh
nano /etc/systemd/system/oxhive.service.d/https.conf
systemctl daemon-reload
systemctl restart oxhive
```

## Qué certificado

El que hace el propio nodo basta en casa. Con varias personas es mejor que ningún navegador avise, porque quien se acostumbra a saltarse un aviso se salta
también el malo.

![Sin un nombre, el que hace él mismo. Con un nombre al que llega Internet, uno de una autoridad. Si no, tus propios archivos](img/01-certificate.svg)

| Tienes | Añades a `args` |
|---|---|
| Nada especial | Nada |
| Tus propios archivos | `"--https-cert", "FILE.pem", "--https-key", "KEY.pem"`. Se vuelven a leer cuando cambian |
| Un nombre al que llega Internet | `"--https-name", "node.example.com", "--https-acme", "ADDRESS", "--https-acme-agree"`, con la dirección que da la autoridad para ACME en lugar de `ADDRESS` |

Con el último, el nodo pide el certificado y lo renueva solo. La autoridad viene a mirar en el puerto 443 de ese nombre, así que tu router tiene que llevar ese
puerto al 8443 del nodo. Si te resulta más fácil el puerto 80, también hay una manera. **Nodes** (nodos), **Certificate** (certificado) muestra cuál se está
usando, cuándo termina y, si no se pudo renovar, por qué. [Certificados para HTTPS](../../CERTIFICATES.md#with-the-package) tiene los detalles, y la manera por
el puerto 80. Está en inglés.

Si no se pudo renovar, el nodo lo vuelve a intentar solo: a los 5 minutos, a los 20, a los 80, y así hasta 12 horas. Mientras tanto sigue el que tenías. Cuando
hayas corregido lo que dice, por ejemplo un nombre que no llevaba a tu nodo, pulsa allí **Try now** (intentar ahora) en lugar de esperar. El botón solo está
mientras hay un certificado pendiente. Funciona una vez por minuto, porque las autoridades rechazan a quien insiste, y espera más si la autoridad lo pidió.

## Instala sin una pantalla

Para instalar varios nodos, o uno delante del que no se sienta nadie, las respuestas van en un archivo. El instalador lo busca al arrancar, y si está no pregunta nada.

**1.** Toma una segunda unidad USB, formatéala como FAT32 y ponle el nombre `OXHIVE`, en mayúsculas. En una máquina virtual puede ser un segundo disco o CD.

**2.** Haz el **hash** de tu contraseña. Es un texto con el que el nodo puede comprobar la contraseña, y del que no se puede volver a sacar. En un nodo que ya tengas:

```sh
/usr/lib/oxhive/oxhive-vm hash-password
openssl passwd -6
```

El primero es para `admin`, en la página, y el segundo para `root`, en la pantalla del nodo. Si todavía no tienes ningún nodo, un equipo con Debian hace también el primero, después de instalar su paquete `argon2`:

```sh
argon2 "$(openssl rand -hex 8)" -id -t 2 -m 16 -p 1 -e
```

Espera la contraseña: escríbela, y pulsa `Ctrl+D` dos veces, sin Enter.

**3.** Escribe un archivo `oxhive.toml` en esa unidad USB:

```toml
language = "en"
keyboard = "us"
timezone = "Europe/Madrid"
name = "node2"
password_hash = '$argon2id$v=19$…'
root_password_hash = '$6$…'
drives = ["SN20480A7F2"]
erase = false
after = "poweroff"

[network]
address = "192.0.2.10/24"
gateway = "192.0.2.1"
dns = ["192.0.2.53"]
```

| Respuesta | Qué es | Si no está |
|---|---|---|
| `language`, `keyboard` | Los de la primera página: `en` o `es`, y por ejemplo `us` o `es` | Inglés, y el teclado habitual del idioma |
| `timezone` | Como la llama el sistema, o `UTC` | Se para |
| `name` | El nombre del nodo | `oxhive-` y cuatro letras de su tarjeta |
| `password_hash` | De `admin`. Se rechaza una contraseña sin cifrar | Se para |
| `root_password_hash` | De `root` | Nadie entra en la pantalla del nodo |
| `drives` | El número de serie de la unidad, que está en su etiqueta. Con dos, como `["SN20480A7F2", "SN20480B1C9"]`, son un espejo | Se para |
| `erase` | `true` acepta perder lo que hay en esa unidad, o en las dos | Si hay algo en ella, se para |
| `after` | `reboot` (reiniciar), o `poweroff` (apagar) para sacar con calma las unidades USB | Reinicia |
| `mac`, en `[network]` | El número de la tarjeta de red, si hay varias con cable | La única con cable |
| `address`, en `[network]` | `dhcp`, o una fija con su prefijo. Entonces también `gateway` (puerta de enlace) y `dns` | `dhcp` |

**4.** Conecta las dos unidades USB y arranca desde la que tiene la imagen. Si algo no encaja, se para antes de escribir nada, y dice qué en la pantalla y por el puerto serie.

Después llévate la unidad con las respuestas, y bórrala. Los hashes no dicen la contraseña, pero quien los tenga puede probar muchas deprisa en su propio ordenador.

## Vuelve a instalar

**Al instalar no se conserva nada de la unidad que se borra**: ni las máquinas ni los ajustes. Si el nodo solo tiene un fallo, mira antes [Encuentra un fallo](80-find-a-fault.md). Si tienes que instalar:

1. Si el nodo todavía arranca, haz una [copia de seguridad](30-backups.md) de cada máquina en otra unidad, y [una copia de sus ajustes](81-disasters.md#antes-los-ajustes-de-cada-nodo).
2. Instala como en este capítulo. Si las otras unidades tienen máquinas o copias, mira dos veces cuál eliges. Las demás no las toca.
3. Monta otra vez esas unidades, y añade sus [ubicaciones](21-locations.md) con los mismos nombres.
4. Pon los ajustes en su sitio y [restaura](31-restore.md#se-perdió-el-nodo) las máquinas.

Para cambiar la versión de Oxhive no se vuelve a instalar: [Actualizaciones](71-updates.md).

## Dónde está todo

| Qué | Dónde |
|---|---|
| Programas | `/usr/lib/oxhive`, y la orden `oxhive` |
| Ajustes de los servicios | `/etc/oxhive/oxhive.toml` |
| Máquinas, discos de instalación, copias de seguridad y registros | `/var/lib/oxhive`, que tiene su propia parte de la unidad. El sistema tiene 32 GiB, o un tercio de una pequeña |
| La dirección del nodo | `/etc/systemd/network/10-oxhive.network` |
| Mensajes del servicio | `journalctl -u oxhive` |
| Lo que hizo el instalador | `/var/log/oxhive-install.log` |

Y las opciones de este capítulo, todas del módulo `vm`. Van en su `args`, en `/etc/oxhive/oxhive.toml`:

| Opción | Qué hace | Si no dices nada |
|---|---|---|
| `--listen` | La dirección sin cifrar, para el propio nodo | `127.0.0.1:8080` |
| `--https` | La dirección cifrada, para los demás ordenadores. Cuenta más que el archivo de [Dos puertas](#dos-puertas) | `[::]:8443`, de ese archivo |
| `--https-cert`, `--https-key` | Tu propio certificado y su clave | Uno hecho por el nodo |
| `--https-name` | Un nombre para el certificado. Se puede repetir | Los nombres y direcciones del nodo |
| `--https-acme`, `--https-acme-agree` | La autoridad a la que se pide, y que aceptas sus condiciones | No se pide a ninguna |
| `--https-acme-mail`, `--https-acme-ca`, `--https-acme-http` | Para casos especiales de la autoridad | [Se explican aquí](../../CERTIFICATES.md), en inglés |
| `--plain-http-behind-proxy` | Permite llegar a `--listen` desde fuera, solo para un proxy HTTPS tuyo que esté delante | No se permite |
| `--trusted-proxy` | La dirección de ese proxy, para que la página y el registro de auditoría sepan [quién hay detrás](../../ACCESS.md#behind-a-proxy). Se puede repetir | Todos tienen la dirección del proxy |
| `--data` | La carpeta con todo | `/var/lib/oxhive` |

Algunos servicios vienen apagados, porque no todo el mundo los necesita. Cada uno se activa en su capítulo, los dos primeros con un botón de la página: [contenedores](18-containers.md),
[redes](41-networks-of-a-node.md), [LVM y ZFS](21-locations.md) y [carpetas del nodo](17-folders-of-the-node.md).

## Qué puede ir mal

Mientras instalas:

| Ves | Qué hacer |
|---|---|
| El ordenador arranca su sistema de antes, o dice que no hay nada desde lo que arrancar | Elige la unidad USB con la tecla del arranque. Si no está en la lista, escríbela otra vez, con otro programa o en otra unidad USB |
| La pantalla se queda negra después del menú | Arranca otra vez, y elige la línea de los gráficos sencillos. Si no, la de texto |
| No hay ninguna unidad, o falta la tuya | Mira su cable, y pulsa F5. Si está detrás de una tarjeta RAID, haz antes el volumen en la configuración de la tarjeta. Si la configuración del ordenador tiene las unidades en un modo "RAID" o "RST", elige AHCI |
| "No hay ninguna tarjeta de red que este sistema conozca. Algunas necesitan un firmware que no está en esta imagen" | Esa tarjeta no sirve. Pon otra: se conocen casi todas las de Intel, Broadcom y Realtek con cable |
| La tarjeta dice **Sin cable** | El cable, su otro extremo, o es otra tarjeta |
| Una unidad no se puede elegir, por sus sectores de 4096 bytes | El ordenador arranca con BIOS, que no puede arrancar desde esa unidad. Elige UEFI en su configuración |
| "No se pudo instalar" | Dice por qué. La historia completa está en `/run/oxhive-install.log`: al cerrar el mensaje hay una terminal, donde `less` la muestra. Si dice que el disco no guardó lo que se escribió, cambia la unidad |

Y después:

| Ves | Qué hacer |
|---|---|
| La pantalla del nodo dice que no tiene dirección | El cable, o la red no da direcciones. La dirección está en `/etc/systemd/network/10-oxhive.network`: corrígela, y `systemctl restart systemd-networkd` |
| El navegador dice que no se puede conectar | Mira que escribiste `https` y `:8443`, y que tu ordenador está en la misma red. En el nodo, `ss -ltn` tiene que mostrar el puerto 8443 |
| Una máquina dice que no hay virtualización, o `ls /dev/kvm` en el nodo dice `No such file or directory` (no existe ese archivo o carpeta) | Está desactivada en la configuración del ordenador. Actívala, como al principio del capítulo |
| "Too many attempts; wait a few minutes" (demasiados intentos; espera unos minutos) | La contraseña estuvo mal varias veces desde tu dirección. Espera |
| "Too many wrong passwords for this user" (demasiadas contraseñas malas para este usuario) | Alguien está probando contraseñas con ese nombre. Espera lo que dice, usa una llave de acceso, o entra desde el navegador de siempre |
| "stop Oxhive first: it is using this data folder" (para antes Oxhive: está usando esta carpeta de datos) | La orden de abajo se ejecutó con el servicio en marcha. Páralo antes |

**Perdiste la contraseña de la página, o el teléfono y los códigos de recuperación.** En una terminal del nodo:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
systemctl start oxhive
```

Pide la contraseña nueva dos veces, y no muestra nada mientras la escribes. Las máquinas siguen mientras tanto. Quien puede hacer esto es `root`
en el nodo, así que ya era dueño de todo lo que hay en él.

## Pruébalo

**1.** Reinicia el servicio con la página abierta. ¿Qué le pasa a la página, y qué le pasaría a una máquina?

<details><summary>Respuesta</summary>

`systemctl restart oxhive`. La página dice "No connection to Oxhive" (sin conexión con Oxhive) y desde cuándo, y después te pide que vuelvas a iniciar
sesión. Una máquina seguiría en marcha: es un programa aparte, y Oxhive la vuelve a encontrar cuando regresa.

</details>

**2.** Desde otro ordenador, abre `http://192.0.2.10:8080`, con la dirección de tu nodo. ¿Por qué no funciona?

<details><summary>Respuesta</summary>

Esa puerta es solo para el propio nodo, porque no está cifrada. No es un fallo, y no hay que corregirlo.

</details>

**3.** Alguien pide entrar por SSH con la contraseña de `root`. ¿Qué le dices?

<details><summary>Respuesta</summary>

Que el nodo no la acepta, a propósito: las contraseñas las adivinan programas que prueban de día y de noche. Te da su clave pública, el archivo que termina en `.pub`, y la añades como una línea de
`/root/.ssh/authorized_keys`. Cuando ya no tenga que entrar, borras esa línea, y nadie tiene que aprender una contraseña nueva.

</details>

## Para saber más

- [La primera máquina](02-first-machine.md) es el capítulo siguiente.
- [La imagen que instala un nodo](../../ISO.md): qué hace con la unidad, qué comprueba, y qué se ha probado. En inglés.
- [Proteger el nodo](55-hardening.md): qué cerrar antes de que otros lo usen.

La imagen se basa en Debian 13. Debian es una marca registrada de Software in the Public Interest, Inc. Oxhive no está afiliado a Debian ni cuenta con su respaldo. Tiene cuatro paquetes de firmware para tarjetas de red y de almacenamiento que no son
software libre: [cuáles, y por qué](../../ISO.md), en inglés.
