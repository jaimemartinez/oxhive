<!-- made from 43f570c5, text 0bbc100a1653 -->
# Acceso remoto

[English](../45-remote-access.md)

Al final de este capítulo tú y la gente de tu empresa llegaréis a vuestras máquinas desde casa o desde la calle, con un teléfono o un portátil, sin abrir las máquinas a Internet.
Necesitas [una red](41-networks-of-a-node.md) de un nodo con una máquina en ella, y [un usuario](50-people-and-roles.md) para cada persona.

## La idea

La manera antigua de entrar desde fuera es abrir un puerto en el router para cada cosa. Entonces todo Internet puede llamar a él. La otra manera es una **VPN**: un túnel cifrado
desde el dispositivo de la persona hasta la red.

En la mayoría de las VPN, quien está dentro llega a todo. Aquí cada dispositivo llega a **las máquinas que puede usar su dueño, y a nada más**.

![El portátil de Marta llega a web-1 por el túnel, y no llega a db-1 ni al nodo](img/45-door.svg)

El permiso es el que la persona ya tiene en Oxhive. No hay una segunda lista que mantener. Si quitas a alguien una máquina, su portátil deja de llegar a ella, aunque estuviera en
medio de algo.

El programa del dispositivo es **WireGuard**, que es gratis, y existe para iPhone, Android, Windows, macOS y Linux.

## Un caso real: Marta trabaja desde casa

Marta se ocupa de la página de la tienda, web-1. No tiene nada que ver con la base de datos, db-1. Las dos están en la red `inside`.

### 1. Actívalo

1. En **Users** (usuarios), abre **Remote access** (acceso remoto), y pulsa **Turn on…** (activar).
2. En **Name or address from outside** (nombre o dirección desde fuera) escribe cómo se encuentra tu nodo desde Internet, por ejemplo `office.example.com`. Sin puerto.
3. Deja **Port** (puerto) en 14794, y **Addresses of the devices** (direcciones de los dispositivos) como están. Pulsa **Turn on**.

Si hay un router delante del nodo, envía al nodo su puerto **UDP** 14794. Suele llamarse "port forwarding" (redirección de puertos). Es el único puerto que hay que abrir. A quien
no tiene una clave tuya, WireGuard no le responde nada.

> **Cuidado.** El nombre y el puerto están escritos en cada dispositivo. Si los cambias, hay que añadir otra vez todos los dispositivos. Elige un nombre que vaya a durar, y no una
> dirección que tu proveedor pueda cambiar.

### 2. Abre la red

Hasta que abres una red, los dispositivos no llegan a nada.

1. En **Networks** (redes), abre el menú de `inside`, y elige **Edit…** (editar).
2. En **Devices of people** (dispositivos de personas) elige **Reach it by remote access** (llegan a ella por el acceso remoto). Pulsa **Continue** (continuar) y **Apply**
   (aplicar).

![El diálogo de la red inside, con sus direcciones, y los dispositivos de las personas llegando a ella por el acceso remoto](../img/45-inside.png)

Uno de los pasos dice "Create oxr-inside, where remote access comes in" (crear oxr-inside, por donde entra el acceso remoto). Es la puerta del dibujo, y toma una dirección cerca
del final del bloque, `10.10.0.252` en la nuestra. Las máquinas ven esa dirección como la que las llama, y no la del portátil.

### 3. Dale a Marta su máquina

Marta tiene un usuario con el rol de lector (viewer), solo sobre web-1. Basta con eso: el permiso se llama "Connect to machines from their own phone or laptop, over the VPN" (conectarse a las
máquinas desde su propio teléfono o portátil), y los lectores lo tienen. [Personas y roles](50-people-and-roles.md) dice cómo darlo aparte.

### 4. Marta añade su portátil

Esto lo hace cada persona en su cuenta, no el administrador:

1. En **My account** (mi cuenta), busca **Remote access**, y pulsa **Add device…** (añadir dispositivo).
2. Escribe un nombre, por ejemplo `Laptop`, la contraseña, y el código del segundo factor si tienes uno.
3. Instala WireGuard. En un portátil pulsa **Save the file** (guardar el archivo), e impórtalo como un túnel. En un teléfono, apunta con la cámara al código QR.
4. Activa el túnel en WireGuard.

> **Cuidado.** Ese código y ese archivo dejan entrar a quien los tenga, como si fueras tú. Se muestran una vez. Borra el archivo cuando esté importado, y no lo envíes por correo.

La clave la crea el navegador. El nodo solo recibe la mitad que es pública, así que robar los datos del nodo no da a nadie la entrada.

### 5. Pruébalo

Desde su portátil, que está en otra red:

```sh
curl http://10.10.0.128
```

```text
The shop has 12 orders
```

Y aquello a lo que no debe llegar, que es la base de datos y el propio nodo:

```sh
curl -m 5 telnet://10.10.0.129:5432
curl -m 5 http://10.10.0.254:8080
nc -vz -w 3 10.10.0.252 22
```

```text
curl: (28) Connection timed out after 5002 milliseconds
curl: (28) Connection timed out after 5002 milliseconds
nc: connect to 10.10.0.252 port 22 (tcp) timed out: Operation now in progress
```

En los tres casos se agota el tiempo.

## A qué llega, exactamente

- **A todos los puertos de la máquina.** Las reglas de [el cortafuegos](43-firewall.md) son entre máquinas, y no valen para los dispositivos. El permiso es sobre la máquina, y no
  sobre uno de sus servicios. Si Marta solo debe ver la página y no probar SSH, pon una contraseña o una clave en SSH, cosa que deberías hacer de todos modos.
- **No a la página de Oxhive, ni al SSH del nodo.** No debe ser tu única manera de entrar: si fallara la red, te quedarías fuera.
- **No a los dispositivos de otros.** Ellos tampoco llegan a los tuyos.
- **Lo demás va como siempre.** Cuando Marta ve una película en casa, no pasa por tu oficina.
- **Por la dirección, no por el nombre.** La página de su cuenta dice cuál tiene cada máquina.

## Quítalo

Esto vale más que la propia entrada. Dejamos un `ping` en marcha desde el portátil de Marta, y le quitamos web-1 en **Users**. En poco más de tres segundos dejó de llegar. Se la
devolvimos, y en dos volvió a llegar. Marta no hizo nada.

| Qué haces | Qué pasa con sus dispositivos |
|---|---|
| Le quitas una máquina, un grupo o una etiqueta | Esa máquina se corta, en 5 segundos como mucho |
| Desactivas el usuario, o lo borras | Se cortan al momento, y se quitan |
| Le quitas el segundo factor, o cambia la contraseña | Lo mismo. Quien conocía la antigua puede haber añadido un dispositivo |
| Pulsas **Cut…** (cortar) junto a un dispositivo | Queda fuera al momento. Su dueño puede añadirlo otra vez |
| La persona no entra en la página durante 30 días | Esperan hasta que la persona entra |
| El directorio de la empresa dice que se fue | Se cortan en la siguiente consulta, cada 5 minutos |
| Entra con una cuenta de OpenID | A ese servicio no se le puede preguntar, así que esperan a los 7 días. Para cortar a alguien antes, desactiva aquí el usuario |

Los dispositivos de todos están en **Users**, **Remote access**, con la última vez que se conectó cada uno:

![La sección de acceso remoto en Users: está activado, la red inside está abierta, y marta tiene un portátil conectado y un teléfono que no lo está](../img/45-devices.png)

Así que cuando alguien pierde un teléfono: **Remove…** (quitar) en **My account**, o **Cut…** en **Users**. Cuando alguien deja la empresa: desactiva el usuario. [Cuentas de
empresa](52-company-accounts.md) tiene la lista entera para ese día.

## Todos los ajustes

| Ajuste | Para qué sirve | Ten en cuenta |
|---|---|---|
| **Name or address from outside** | A dónde llaman los dispositivos | Sin el puerto. Escrito en cada dispositivo |
| **Port** | UDP, 14794 | De 1024 a 65535. Escrito en cada dispositivo |
| **Addresses of the devices** | Un bloque privado para ellos | No debe estar en uso aquí, ni donde se conecta la gente. Entre /16 y /28 |
| **Turn off…** (desactivar) | No entra nadie | Los dispositivos se conservan, para cuando lo actives otra vez |
| **Devices of people**, en una red | Si llegan a esa red | Solo en redes de un nodo, por IPv4 |

En la lista **Devices** (dispositivos) está de quién es cada uno, su estado, cuándo se conectó por última vez, y qué ha descargado y enviado. "Machines that no device reaches"
(máquinas a las que no llega ningún dispositivo) da el motivo junto a cada una.

En **My account**, **I have my own key** (tengo mi propia clave) es para quien crea la clave en el dispositivo: escribe solo la pública. Al archivo que guardas le falta entonces la
clave privada, y tienes que escribirla tú.

| Ruta | Qué hace |
|---|---|
| `GET /vpn` | Los ajustes y los dispositivos de todos |
| `PUT /vpn/settings` | Lo activa o lo desactiva, y lo cambia |
| `DELETE /vpn/{user}/{device}` | Corta un dispositivo |
| `GET`, `POST /account/devices` | Tus dispositivos, y añadir uno |
| `DELETE /account/devices/{device}` | Quita uno de los tuyos |

Todas son solo para el navegador. Un [token](72-automation.md) no puede abrir una entrada.

Cada dispositivo que se añade o se corta, y cada cambio de los ajustes, está en [la auditoría](54-audit.md): "marta added the device Laptop for remote access" (marta añadió el
dispositivo Laptop para el acceso remoto).

## Qué puede ir mal

| Qué ves | Qué significa | Qué hacer |
|---|---|---|
| Write the name or the address by which the devices find this node from outside, without the port (escribe el nombre o la dirección con que los dispositivos encuentran este nodo desde fuera, sin el puerto) | Había un puerto, o un carácter que no va ahí | Solo el nombre |
| The port has to be between 1024 and 65535 (el puerto tiene que estar entre 1024 y 65535) | | Deja 14794 |
| The addresses of the devices have to be a private block between /16 and /28, like 10.213.0.0/20 (las direcciones de los dispositivos tienen que ser un bloque privado entre /16 y /28) | Era un bloque público, o de otro tamaño | Deja el que había |
| No network is open to the devices, so they reach nothing. Edit a network and open it. (no hay ninguna red abierta a los dispositivos, así que no llegan a nada; edita una red y ábrela) | Falta el paso 2 | Abre la red |
| None of your machines can be reached yet: an administrator has to open its network. (todavía no se puede llegar a ninguna de tus máquinas: un administrador tiene que abrir su red) | Lo mismo, visto por la persona | |
| There is no machine that you may reach like this: an administrator has to give you access to one. (no hay ninguna máquina a la que puedas llegar así: un administrador tiene que darte acceso a una) | La persona no tiene ninguna máquina | Dale una |
| It was added before office was open: to reach it, remove it and add it again (se añadió antes de que office estuviera abierta: para llegar a ella, quítalo y añádelo otra vez) | El dispositivo solo tiene escritas las redes que había | Haz eso |
| WireGuard dice que está activo, y no llega nada | WireGuard nunca dice que no responde nadie. Mira si ha recibido algo: si es 0, no llega al nodo | ¿Está abierto el puerto UDP del router? ¿Está bien el nombre? |
| Funciona con los datos del teléfono, y no en casa de un amigo | Esa casa usa las mismas direcciones que tu red | Elige desde el principio bloques que use poca gente, por ejemplo `10.87.40.0/24`, y no el que trae el router de todas las casas |
| Dejó de funcionar al instalar Docker en el nodo | Docker deja un cortafuegos que descarta lo que va de una red a otra | No pongas Docker en el nodo. Ponlo en una máquina |
| Dejó de funcionar al mover la máquina a otro nodo | La puerta es de un solo nodo | Activa el acceso remoto también allí, y añade el dispositivo |

Los tres últimos son límites conocidos. No los provocamos para este capítulo.

## Pruébalo

**1.** Alguien te pide que abras el puerto 3389 del router, para usar desde casa el escritorio de su máquina con Windows. ¿Qué le ofreces?

<details><summary>Respuesta</summary>

El acceso remoto. La máquina va en una red abierta a los dispositivos, y la persona añade su portátil. Después usa el escritorio remoto con la dirección de dentro. Nadie más en el
mundo ve ese puerto.

</details>

**2.** Marta cambia su contraseña, y dice que su teléfono "se ha roto".

<details><summary>Respuesta</summary>

Es a propósito. Con la contraseña se quitan todos sus dispositivos, porque quien conocía la antigua pudo añadir uno. Tiene que añadir otra vez los suyos.

</details>

**3.** ¿Puede un técnico externo entrar en una máquina durante una semana?

<details><summary>Respuesta</summary>

Sí. Crea un usuario, lector solo sobre esa máquina, y deja que añada su dispositivo. Pasada la semana, desactiva el usuario. Apúntalo en tu calendario, porque ningún ajuste lo hace
solo en una fecha.

Los 30 días sin entrar en la página no lo hacen por ti. Son más largos que la semana, empiezan de nuevo cada vez que entra el técnico, y después basta con entrar para que el
dispositivo vuelva a funcionar.

</details>

## Para saber más

- [Cómo está hecho, y por qué así](../../NETWORKS-ACCESS.md#remote-access).
- [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md), que aquí importan más que nunca: con la contraseña y el segundo factor se añade un dispositivo.
- [Proteger el nodo](55-hardening.md), con lo demás que conviene cerrar.
