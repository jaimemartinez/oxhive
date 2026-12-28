<!-- made from 417a6a8e, text 9f9127bb3a2e -->
# Instalarlo

[English](../01-install.md)

Al final de este capítulo tendrás la página de Oxhive abierta en tu navegador, con una conexión cifrada, una contraseña que solo sabes tú y un segundo factor.
Necesitas saber qué son un [nodo y una máquina](00-ideas.md), y poder abrir una terminal en un Linux y copiar órdenes en ella.

> **Cuidado.** Oxhive está en una etapa temprana. Usa un ordenador que no tenga nada que fueras a echar de menos.

## Qué ordenador necesitas

| | Como mínimo | Mejor |
|---|---|---|
| Procesador | De 64 bits, Intel o AMD, con virtualización (Intel la llama VT-x, AMD la llama AMD-V) | Uno con más núcleos: las máquinas los comparten |
| Memoria | 4 GiB | 16 GiB o más. Es lo primero que se acaba |
| Unidad | 40 GiB libres | Un SSD, y una segunda unidad para las copias de seguridad |
| Sistema | Ubuntu 24.04 o Debian 13, o uno posterior. Los anteriores tienen un QEMU demasiado antiguo | Ubuntu 24.04, que es donde más se ha probado |

La primera columna es lo que necesitas para seguir esta guía con una o dos máquinas Linux pequeñas, no un límite del programa.

Mira si tu procesador tiene virtualización, y si está activada:

```sh
ls -l /dev/kvm
```

Si responde con una línea, lo está. Si dice `No such file or directory` (no existe ese archivo o carpeta), casi siempre está desactivada en la configuración del
ordenador, que se abre al encenderlo, con una tecla como `F2` o `Del` (`Supr`). Busca allí "Virtualization", "VT-x" o "SVM", y actívala. Sin ella las máquinas
también funcionan, pero tan despacio que no querrás usarlas.

Hay una imagen que instala Oxhive en un ordenador vacío, pero no se ha probado en ordenadores reales y no está publicada. Por ahora se instala en un Linux que
ya funciona.

### Si falla la unidad del nodo

Oxhive no hace un espejo de dos unidades, y no avisa cuando falla una de las dos de un espejo. Con una sola unidad, si falla, el nodo no arranca, y las máquinas
que solo estaban en ella se pierden. Hay tres maneras de prepararse para ese día:

- **Un espejo hecho antes.** Puede hacerlo una tarjeta RAID, o el instalador de tu Linux. Activa los avisos de la tarjeta o del servidor, porque Oxhive no da
  ninguno. El RAID que ofrecen algunas placas base sin tarjeta no cuenta.
- **[Copias de seguridad](30-backups.md)** en otra unidad o, mejor, en otro ordenador. Vuelves a instalar en una unidad nueva, y restauras.
- **Varios nodos**, con [alta disponibilidad](62-high-availability.md) y los discos en una unidad compartida.

Un espejo no sustituye a las copias de seguridad: lo que se borra por error se borra en las dos unidades.

## Crea el paquete e instálalo

Todavía no hay un paquete para descargar: lo creas tú a partir del código fuente, una vez. Con un procesador de cuatro núcleos tardó ocho minutos desde la
primera orden hasta la última. Ocupa unos 4 GiB de la unidad, de los que 3 son solo para compilar y se pueden liberar después.

**1.** Instala lo que hace falta para compilarlo.

```sh
sudo apt update
sudo apt install git curl build-essential pkg-config python3
```

`sudo` pide tu contraseña, y no muestra nada mientras la escribes. `apt` enumera lo que va a traer y pregunta `Continue? [Y/n]` (¿continuar?). Pulsa Enter: la
letra mayúscula es lo que toma si no escribes nada.

Y Rust, el lenguaje en el que está escrito, como dice [su página](https://rustup.rs):

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

Pregunta cómo instalarlo. Pulsa Enter, que es la manera normal.

**2.** Trae el código fuente y compílalo.

```sh
git clone https://github.com/jaimemartinez/oxhive.git
cd oxhive
cargo build --release --locked
packaging/build-deb.sh
```

La última orden deja el paquete en `target/deb`.

**3.** Instálalo. Esto trae también QEMU, que es lo que ejecuta las máquinas.

```sh
sudo apt install ./target/deb/oxhive_*.deb
```

Al final puede añadir una nota, `Download is performed unsandboxed as root`. No es un fallo: solo dice que el paquete estaba en tu propia carpeta.

**4.** Mira que funciona.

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

Cada línea es un **módulo**, un programa de Oxhive que hace un trabajo. `vm` es el que ejecuta las máquinas y da la página. `running` significa que está en
marcha.

Si usas la página desde el mismo ordenador, ya está en `http://127.0.0.1:8080`. Desde otro ordenador todavía no responde, a propósito.

## Una terminal en el nodo

Casi todo lo que haces se hace en la página. Para lo demás, esta guía dice "en una terminal del nodo". Es donde has estado escribiendo hasta ahora. Hay dos
maneras de tener una:

- En la pantalla y el teclado del propio nodo, con tu usuario de su Linux.
- Desde otro ordenador, por SSH: `ssh YOU@ADDRESS`, con ese mismo usuario en lugar de `YOU` y la dirección del nodo en lugar de `ADDRESS`. Ubuntu Server
  pregunta al instalarse si lo quieres. Si no responde, `sudo apt install openssh-server` en el nodo.

Ese usuario no es el de la página. `admin`, que verás dentro de un momento, solo existe en Oxhive.

## Dos puertas

![El puerto 8080 solo responde al propio nodo. El puerto 8443 está cifrado, y es el de los demás ordenadores](img/01-doors.svg)

Un **puerto** es un número que dice para qué programa de un ordenador es una conexión. Oxhive abre el 8080 solo para el propio nodo, porque lo que pasa por él
no está cifrado: en una red, otros podrían leer tu contraseña.

Para el resto está **HTTPS**, el cifrado, en el puerto que tú elijas. Actívalo.

**1.** Abre los ajustes del servicio.

```sh
sudo nano /etc/oxhive/oxhive.toml
```

**2.** En la parte del módulo `vm`, añade la dirección a `args`, para que quede así. `0.0.0.0` significa "desde cualquier red de este ordenador".

```toml
[[modules]]
name = "vm"
command = "oxhive-vm"
args = ["serve", "--https", "0.0.0.0:8443"]
health_url = "http://127.0.0.1:8080/healthz"
```

`nano` es un editor para la terminal: te mueves con las flechas y escribes. Para guardar, pulsa `Ctrl+O` y después Enter. Para salir, `Ctrl+X`.

**3.** Aplícalo. Las máquinas que están en marcha no lo notan.

```sh
sudo systemctl restart oxhive
```

**4.** Mira la primera contraseña y la huella. La **huella** (fingerprint) es un número largo que pertenece al certificado de tu nodo y a ningún otro.

```sh
sudo cat /var/lib/oxhive/logs/vm.log
```

```text
Oxhive at http://127.0.0.1:8080  (data: /var/lib/oxhive)
First start. User: admin  Password: …
Write it down: it will not be shown again. Change it in "My account".
…
Oxhive at https://0.0.0.0:8443  self-signed certificate; the browser will warn, so check that it shows this fingerprint
  SHA-256 8C:71:C5:E3:95:C3:4F:F2:…
```

Dice el usuario y la contraseña del primer arranque, que la apuntes porque no se volverá a mostrar, y que el navegador avisará: comprueba que muestra esta
huella.

## La primera entrada

**1.** Desde tu ordenador, abre `https://ADDRESS:8443`, con la dirección del nodo en lugar de `ADDRESS`. Si no la sabes, la dice `ip -brief address` en el nodo.

**2.** El navegador avisa de que no se fía del certificado. Hace bien: no lo ha firmado nadie que él conozca, porque lo hizo el propio nodo. No puede distinguir
tu nodo de alguien que se hace pasar por él. Tú sí puedes: abre el certificado en el aviso, busca "SHA-256", y compáralo con el del registro. Si son iguales,
sigue. Si no, no escribas ahí tu contraseña.

Lo haces una vez en cada navegador. El certificado dura algo más de dos años, y después hay uno nuevo con otra huella.

**3.** Inicia sesión con `admin` y la contraseña del registro.

![La primera pantalla pide el usuario y la contraseña](../img/01-login.png)

**4.** Haz clic en tu nombre, arriba a la derecha, después en **My account** (mi cuenta), y en **Change password** (cambiar la contraseña). Necesita 10
caracteres como mínimo. Una frase de cuatro o cinco palabras es más fácil de recordar que una palabra con símbolos, y más difícil de adivinar. Después de esto,
la contraseña del registro ya no vale.

## El segundo factor

Con un **segundo factor**, quien te robe la contraseña no puede entrar: también necesita algo que tienes tú, como tu teléfono. La página de Oxhive puede borrar
todas las máquinas, así que actívalo.

Necesitas una aplicación de autenticación en tu teléfono. Vale cualquiera que dé códigos de seis cifras.

**1.** En **My account**, junto a **Second factor** (segundo factor), haz clic en **Turn on** (activar), y escribe tu contraseña.

**2.** Oxhive muestra una clave. Escríbela en la aplicación, como una cuenta "por tiempo" de seis cifras. La página no tiene código QR. Si estás leyendo la
página en el propio teléfono, **open it on this device** (ábrelo en este dispositivo) la lleva a la aplicación.

![La clave que se escribe en la aplicación, y el campo para el código que la aplicación devuelve](../img/01-second-factor.png)

**3.** Escribe el código que muestra la aplicación. Hasta que lo hagas no cambia nada, así que una clave mal copiada no te deja fuera.

**4.** Oxhive muestra los **recovery codes** (códigos de recuperación). Cada uno te deja entrar una vez si pierdes el teléfono. Guárdalos en papel o en tu
gestor de contraseñas, no en el teléfono. No se vuelven a mostrar.

Desde ahora pide un código después de la contraseña. [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md) explica la otra manera, que es más
rápida: tu huella dactilar o una llave de seguridad.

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

## Dónde está todo

| Qué | Dónde |
|---|---|
| Programas | `/usr/lib/oxhive`, y la orden `oxhive` |
| Ajustes de los servicios | `/etc/oxhive/oxhive.toml` |
| Máquinas, discos de instalación, copias de seguridad y registros | `/var/lib/oxhive` |
| Mensajes del servicio | `sudo journalctl -u oxhive` |

Y las opciones que usó este capítulo, todas del módulo `vm`:

| Opción | Qué hace | Si no dices nada |
|---|---|---|
| `--listen` | La dirección sin cifrar, para el propio nodo | `127.0.0.1:8080` |
| `--https` | La dirección cifrada, para los demás ordenadores | Ninguna |
| `--https-cert`, `--https-key` | Tu propio certificado y su clave | Uno hecho por el nodo |
| `--https-name` | Un nombre para el certificado. Se puede repetir | Los nombres y direcciones del nodo |
| `--https-acme`, `--https-acme-agree` | La autoridad a la que se pide, y que aceptas sus condiciones | No se pide a ninguna |
| `--https-acme-mail`, `--https-acme-ca`, `--https-acme-http` | Para casos especiales de la autoridad | [Se explican aquí](../../CERTIFICATES.md), en inglés |
| `--plain-http-behind-proxy` | Permite llegar a `--listen` desde fuera, solo para un proxy HTTPS tuyo que esté delante | No se permite |
| `--data` | La carpeta con todo | `/var/lib/oxhive` en el paquete |

Algunos servicios vienen apagados, porque no todo el mundo los necesita. Cada uno se activa en su capítulo: [contenedores](18-containers.md),
[redes](41-networks-of-a-node.md), [LVM y ZFS](21-locations.md) y [carpetas del nodo](17-folders-of-the-node.md).

## Para quitarlo

```sh
sudo apt remove oxhive
```

Los programas se van. Las máquinas que estaban en marcha siguen en marcha, y no se borra nada de `/var/lib/oxhive`: si vuelves a instalarlo, todo está ahí.
Apaga antes las máquinas, si no quieres eso. Para borrarlo todo, borra tú esa carpeta después.

## Qué puede ir mal

| Ves | Qué hacer |
|---|---|
| El navegador dice que no se puede conectar | HTTPS no está activado, o hay un cortafuegos en medio. En el nodo, `ss -ltn` tiene que mostrar el puerto 8443. Si el nodo usa `ufw`, `sudo ufw allow 8443/tcp` |
| "Too many attempts; wait a few minutes" (demasiados intentos; espera unos minutos) | La contraseña estuvo mal varias veces desde tu dirección. Espera |
| "The password must have at least 10 characters" (la contraseña debe tener al menos 10 caracteres) | Elige una más larga |
| "stop Oxhive first: it is using this data folder" (para antes Oxhive: está usando esta carpeta de datos) | La orden de abajo se ejecutó con el servicio en marcha. Páralo antes |
| Falta `cc` o una biblioteca al compilar | Te saltaste el primer paso |

**Perdiste la contraseña, o el teléfono y los códigos de recuperación.** En el nodo:

```sh
sudo systemctl stop oxhive
sudo -u oxhive /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
sudo systemctl start oxhive
```

Pide la contraseña nueva, y aquí se ve mientras la escribes: mira quién hay detrás de ti. Las máquinas siguen mientras tanto. Quien puede hacer esto es `root`
en el nodo, así que ya era dueño de todo lo que hay en él.

## Pruébalo

**1.** Reinicia el servicio con la página abierta. ¿Qué le pasa a la página, y qué le pasaría a una máquina?

<details><summary>Respuesta</summary>

`sudo systemctl restart oxhive`. La página dice "No connection to Oxhive" (sin conexión con Oxhive) y desde cuándo, y después te pide que vuelvas a iniciar
sesión. Una máquina seguiría en marcha: es un programa aparte, y Oxhive la vuelve a encontrar cuando regresa.

</details>

**2.** Desde otro ordenador, abre `http://ADDRESS:8080`. ¿Por qué no funciona?

<details><summary>Respuesta</summary>

Esa puerta es solo para el propio nodo, porque no está cifrada. No es un fallo, y no hay que corregirlo.

</details>

## Para saber más

- [La primera máquina](02-first-machine.md) es el capítulo siguiente.
- [El paquete para Linux](../../../packaging/README.md): qué hace cada servicio y con qué permisos. En inglés.
- [Proteger el nodo](55-hardening.md): qué cerrar antes de que otros lo usen.
