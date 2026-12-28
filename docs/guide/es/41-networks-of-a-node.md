<!-- made from 9a108461, text 7bfe5da9207c -->
# Redes de un nodo

[English](../41-networks-of-a-node.md)

Al final de este capítulo sabrás unir las máquinas de un nodo en redes propias, llevarlas a la red de tu oficina o a una VLAN, y seguir trabajando cuando falla un cable. Necesitas
saber qué son una dirección, un router y una VLAN ([las ideas de las redes](40-network-ideas.md)), y tener [una máquina](02-first-machine.md).

## La idea

Una red de Oxhive es un switch hecho por un programa. En él enchufas las tarjetas de las máquinas. Lo que cambia de una red a otra es qué más hay enchufado.

![En una red de solo este nodo no sale nada, en una física está también la oficina, y con NAT cada máquina sale sola](img/41-kinds.svg)

| Cómo está conectada | ¿Las máquinas se ven entre sí? | ¿Salen? | ¿Quién puede llegar a ellas? |
|---|---|---|---|
| **NAT** | No | Sí, detrás del nodo | Solo el nodo, por los puertos que publiques |
| Una red que llega a **Only this node** (solo este nodo) | Sí, si una regla lo permite | No | Las otras máquinas de la red |
| Una red que llega a **A physical network** (una red física) | Lo mismo | Sí, por el router de esa red | Los ordenadores de esa red, si una regla lo permite |

Una máquina nueva tiene NAT, porque funciona en todas partes. Basta para instalar y para probar cosas. Cuando dos máquinas tienen que hablar entre sí, o alguien tiene que llegar a
una, dale una red.

En todas las redes de Oxhive, nadie puede llamar a una máquina hasta que tú lo permites. Ese es el trabajo del [cortafuegos](43-firewall.md). Este capítulo hace el camino, y aquel
abre las puertas.

## La primera vez

El servicio que crea las redes está aparte, porque cambia la red del nodo. Si la página **Networks** (redes) dice "Networks of your own are turned off" (las redes propias están
desactivadas), actívalo en el nodo:

```sh
sudo apt install nftables
sudo systemctl enable --now oxhive-net
```

Las máquinas con NAT no lo necesitan.

## Un caso real: una tienda, una oficina y unas cámaras

Vamos a crear tres redes. La tienda necesita una que nadie de fuera vea, para su base de datos. Su página web tiene que estar en la red de la oficina. Y hay unas cámaras en la VLAN
20, para una máquina que las graba.

### 1. Una red para lo que nadie de fuera debe ver

1. En **Networks**, pulsa **New network** (red nueva). En **Name** (nombre) escribe `inside`.
2. En **Reaches** (llega a) deja **Only this node**.
3. En **Its machines get their address** (sus máquinas reciben su dirección) elige **From this node, and also names** (de este nodo, y también los nombres).
4. En **Addresses** (direcciones) escribe el bloque: `10.10.0.0/24`. Deja vacío lo demás, y pulsa **Continue** (continuar).

Oxhive muestra lo que va a hacer antes de hacerlo:

```text
This will be done on the node:
  Load the firewall (74 lines)
  Create the switch oxb-inside
  Set the MTU of oxb-inside to 1500
  Bring oxb-inside up
  Create oxd-inside, where addresses are given
  …
If the node cannot be reached afterwards, the change undoes itself within a minute.
```

Dice que cargará el cortafuegos y creará el switch de la red. La última línea avisa de que, si después no se puede llegar al nodo, el cambio se deshace solo antes de un minuto.

Pulsa **Apply** (aplicar). En la lista, la red dice **Working** (funciona).

Ahora dásela a las máquinas. En los ajustes de cada una, en su tarjeta de red, elige **Network** (red) en **Connection** (conexión), e `inside` en **Name**. También puedes añadir
una segunda tarjeta a una máquina que ya tiene una.

<!-- pending: all the cards are set up inside at the first start, and a card added later at the next one -->
Oxhive escribe la configuración de todas las tarjetas de una máquina que usa [cloud-init](11-templates-and-cloud-init.md). Están listas en su primer arranque. Una tarjeta que
añades después está lista la próxima vez que la máquina se apaga y se arranca.

En web-1, con dos tarjetas, se vio esto:

```sh
ip -br address
```

```text
lo               UNKNOWN        127.0.0.1/8 ::1/128
eth0             UP             192.0.2.20/24 fe80::5054:ff:fe10:65/64
enp3s0           UP             10.10.0.128/24 metric 100 fe80::5054:ff:fe20:65/64
```

El nodo le dio `10.10.0.128`. Es suya mientras la máquina exista. Y con los nombres, las demás la encuentran sin saber el número:

```sh
resolvectl query db-1.inside.internal
```

```text
db-1.inside.internal: 10.10.0.129              -- link: enp3s0
```

El nombre es el de la máquina, el de la red e `internal`, un final reservado para redes privadas.

### 2. Una red que es la de la oficina

La página de la tienda se tiene que ver desde la oficina, así que web-1 necesita una dirección de la oficina. Esa red ya existe: es la que está al otro extremo de un cable del
nodo. Lo que creas es el lugar por donde entra.

1. Pulsa **New network** y llámala `office`. En **Reaches** elige **A physical network**.
2. En **Interface** (interfaz) elige la tarjeta del nodo donde está el cable de la oficina. Deja vacío **VLAN**.
3. En **Addresses** escribe el bloque de la oficina, `192.0.2.0/24`, y en **Router** su router, `192.0.2.1`. Ninguna máquina podrá tomar esa dirección.

Aquí el nodo no da las direcciones, porque en la oficina ya hay quien lo hace. Dos no se pondrían de acuerdo.

> **Cuidado.** Sin una VLAN, la red toma **la tarjeta entera**, y el nodo no puede usarla para sí. No lo hagas con la tarjeta por la que llegas a la página. Oxhive se niega:
> "Networks may not use eno1 on this node (eno1 carries the default route)" (las redes no pueden usar eno1 en este nodo, porque lleva la ruta por defecto).

Así que las máquinas necesitan en el nodo una tarjeta propia, aparte de la que lo administra. Si tu nodo tiene una sola tarjeta, hay dos maneras:

- **Una VLAN en esa misma tarjeta.** No cambia la tarjeta que hay debajo, así que el nodo la sigue usando. El switch tiene que llevar esa VLAN.
- **Un puente** (bridge) hecho en los ajustes de red del nodo, fuera de Oxhive. Después elige **Bridge** (puente) en **Connection**, en la tarjeta de la máquina. Ese camino no pasa
  por el cortafuegos de Oxhive. No lo probamos para este capítulo.

### 3. Las cámaras, en la VLAN 20

Las cámaras están en la VLAN 20 del switch. En la tarjeta que la lleva al nodo, esa VLAN va con etiqueta.

1. Pulsa **New network**, y llámala `cams`. En **Reaches** elige **A physical network**, y la tarjeta en **Interface**.
2. En **VLAN** escribe `20`. En **Addresses**, el bloque de las cámaras: `10.30.0.0/24`.
3. Mira los pasos. Uno de ellos dice "Create oxv-cams: VLAN 20 of…" (crear oxv-cams: la VLAN 20 de…). Pulsa **Apply**.

Una máquina que estaba en marcha recibió una segunda tarjeta en `cams`, con la dirección fija `10.30.0.20`. Desde dentro pudimos llegar a un ordenador de esa VLAN:

```sh
ping -c 3 10.30.0.50
```

```text
3 packets transmitted, 3 received, 0% packet loss, time 2004ms
```

Al otro extremo del cable los paquetes se vieron con su número. Si alguna vez dudas de si el switch lleva una VLAN, se mira así, en un Linux que esté en el cable. `sw` es el nombre
de su tarjeta:

```sh
sudo tcpdump -c 2 -nei sw
```

```text
15:31:21.519667 52:54:00:10:00:66 > 46:87:60:50:a6:c1, ethertype 802.1Q (0x8100), length 102: vlan 20, p 0, ethertype IPv4 (0x0800), 10.30.0.20 > 10.30.0.50: ICMP echo reply, id 64728, seq 1, length 64
```

En una tarjeta puede haber tantas VLAN como quieras, cada una con su red, y además una red sin número.

## Un cambio del que te arrepientes se deshace solo

Cambiar la red de un ordenador que está lejos es peligroso. Un error te deja fuera, y alguien tiene que ir allí con un teclado. Oxhive hace el cambio y espera. Si la página todavía
llega al nodo, el cambio se queda. Si en un minuto nadie lo ha confirmado, el nodo vuelve a poner lo que había.

![Después de Apply, el cambio se queda si la página todavía llega al nodo, y se deshace si nadie responde antes de un minuto](img/41-undo.svg)

No tienes que hacer nada: la página lo confirma por ti. Si la cierras en ese momento, no confirma nadie. Lo probamos: creamos una red y no la confirmamos, y poco más de un minuto
después ya no estaba.

Mientras espera, la página dice "The last change undoes itself in 42 seconds unless you keep it." (el último cambio se deshace solo en 42 segundos si no lo conservas), con dos
botones: **Undo now** (deshacer ahora) y **Keep** (conservar).

Si el cambio pudiera dejarte fuera, la página dice "You could lose access to the node:" (podrías perder el acceso al nodo) con el motivo, y no te deja seguir hasta que marcas
**I understand and want to go on** (lo entiendo y quiero seguir). Entonces no confirma sola. Tienes que pulsar **Keep** cuando hayas visto que todo funciona.

Un corte de luz a la mitad no deja nada a medio hacer: el nodo arranca con el último cambio que se conservó.

## Dos tarjetas que trabajan como una

Si se rompe el cable de las máquinas, se quedan todas sin red. Con dos tarjetas en un **grupo**, la otra sigue.

![El cable de eno3 está cortado, y el tráfico de la máquina sigue por eno4](img/41-group.svg)

1. En **Networks**, busca **Physical cards** (tarjetas físicas), y pulsa **Group cards** (agrupar tarjetas).
2. Marca dos tarjetas. Solo se pueden elegir las que no usa nada más. Junto a las otras dice por qué no, por ejemplo "the node needs it" (el nodo la necesita).
3. En **They work** (trabajan), elige una de estas:

| They work | Qué ganas | Qué necesita el switch |
|---|---|---|
| **One, and the others wait for it to fail** (una, y las otras esperan a que falle) | Sigue si falla un cable, una tarjeta o un switch | Nada. Los cables pueden ir a dos switches distintos |
| **All at once (LACP)** (todas a la vez) | Lo mismo, y más capacidad entre muchas máquinas | Esos puertos tienen que ser un grupo LACP en él |

![El diálogo Group cards: se pueden marcar eno3 y eno4, y junto a eno1 y eno2 dice por qué no se puede](../img/41-group-cards.png)

Si no lo sabes, elige la primera. Las redes que estaban en una de las tarjetas pasan al grupo. Después, en **Interface**, el grupo es una opción más.

Esta es la lista con el grupo hecho. Una tarjeta trabaja y la otra espera a que falle, y **Used by** (la usa) dice quién lo notaría si se perdiera una tarjeta:

![Cinco filas: eno1 del nodo, eno2 de la red office, eno3 trabajando y eno4 esperando en el grupo main, y el grupo, que usa cams](../img/41-cards.png)

Hicimos el grupo `main` con `eno3` y `eno4`, y cortamos el primer cable. La máquina siguió llegando a las cámaras. En **Physical cards** la tarjeta decía esto, que no tiene enlace,
que por eso el grupo main tiene una tarjeta menos, y que mires su cable:

```text
eno3   Needs attention   It has no link, so the group main has one card less: look at its cable
eno4   Working
```

Ese mensaje importa. Un grupo con un cable menos funciona como siempre, y si nadie se entera, el siguiente fallo es el último. Con los dos cables cortados, el grupo dice "None of
its cards has a link: look at the cables" (ninguna de sus tarjetas tiene enlace: mira los cables).

Con LACP hicimos lo mismo con un switch hecho por un programa que lo habla. Mientras sus puertos no estaban configurados, solo trabajaba una tarjeta, y la página decía por qué:
"The switch does not answer to LACP, so only one card works: set those ports as one group on the switch" (el switch no responde a LACP, así que solo trabaja una tarjeta: configura
esos puertos como un grupo en el switch). Cuando se configuraron, trabajaron las dos, y el grupo decía 20 Gb/s. Después cortamos un cable, lo volvimos a poner y cortamos el otro,
mientras pasaba un `ping` cinco veces por segundo. De 155, se perdió uno.

> **Conviene saber.** La tarjeta por la que llegas al nodo no puede estar en un grupo hecho aquí. Haz ese grupo donde está configurada la dirección del nodo, antes de instalar
> Oxhive o con un teclado delante del nodo.

<!-- trial: the group made after taking the cards out: part cables of packaging/trial/networks.py -->
### Si el sistema del nodo retiene la tarjeta

Un Debian o un Ubuntu hecho a partir de una imagen de nube, y también otras instalaciones, puede tener todas las tarjetas escritas en netplan, incluso las que no tienen dirección.
Entonces **Group cards** no te deja elegirlas: junto a cada una dice "kept by netplan, in /etc/netplan" (la retiene netplan, en /etc/netplan). Un programa recibe esta respuesta,
que dice que la saques antes de ahí, porque netplan la quitaría del grupo:

```text
eno3 is kept by netplan, in /etc/netplan, which would take it out of the group. Take it out of there first
```

Saca solo las tarjetas para las máquinas. La tarjeta por la que llegas al nodo se queda como está. En un terminal del nodo:

1. Mira lo que hay. Busca la entrada de la tarjeta que tiene la dirección del nodo, y no la toques.

   ```sh
   sudo netplan get
   ```

2. Saca cada una de las otras tarjetas. Esto cambia los archivos, y todavía no la red.

   ```sh
   sudo netplan set ethernets.eno3=null
   sudo netplan set ethernets.eno4=null
   ```

3. Mira otra vez con `sudo netplan get`. La tarjeta del nodo tiene que estar ahí, con su dirección.
4. Pruébalo:

   ```sh
   sudo netplan try --timeout 30
   ```

   ```text
   Do you want to keep these settings?


   Press ENTER before the timeout to accept the new configuration


   Changes will revert in 30 seconds
   ```

   Pregunta si quieres conservar estos ajustes. Si todavía llegas al nodo, pulsa Intro. Dice "Configuration accepted." (configuración aceptada), y en unos segundos
   **Physical cards** ya no dice que netplan las retiene. Si se cortó tu conexión, espera: la red vuelve sola.

> **Cuidado.** Lo que vuelve es la red, y no los archivos. Dejamos pasar el tiempo: la dirección estaba ahí otra vez, y la tarjeta seguía faltando en `/etc/netplan`. En el
> siguiente arranque el nodo habría hecho lo que decían los archivos. Así que si `netplan try` te corta, corrige los archivos antes que nada.

Una entrada también puede ser para muchas tarjetas a la vez, con un patrón como `name: "en*"`. Toma las tarjetas que acabas de sacar, incluso una que ahora se llama de otra manera,
porque también mira los nombres que tuvo antes la tarjeta. En ese caso escribe una entrada solo para la tarjeta del nodo, con su nombre, y saca la del patrón. Haz las dos cosas
antes de `netplan try`.

Hicimos esto en un Ubuntu 24.04, por SSH. La conexión no se cortó, y después de reiniciar las tarjetas seguían libres.

## Todos los ajustes

### De una red

| Ajuste | Para qué sirve | Ten en cuenta |
|---|---|---|
| **Name** | Cómo la llamas, y parte de los nombres de las máquinas | Hasta 11 letras minúsculas, cifras o guiones. No se puede cambiar |
| **Reaches** | **Only this node**, **A physical network**, u **Other nodes, by a tunnel** (otros nodos, por un túnel) | La tercera se explica más abajo |
| **Its machines get their address** | **By themselves, or from one of them** (solas, o de una de ellas); **From this node** (de este nodo); **From this node, and also names** | Solo en una red de este nodo |
| **DNS servers** (servidores DNS) | A quién preguntar por los nombres de fuera | Opcional. Mira más abajo |
| **Interface** | La tarjeta del nodo, o un grupo | Dice "used by the node" (la usa el nodo), "only with a VLAN" (solo con una VLAN) o "no link" (sin enlace) donde es así |
| **VLAN** | De 1 a 4094 | Vacío toma la tarjeta entera |
| **Addresses** | El bloque, uno o varios | No puede solaparse con otra red |
| **Router** | Su dirección, que ninguna máquina puede tomar | Opcional |
| **IPv6**, **IPv6 router** (router de IPv6) | Mira [IPv6](44-ipv6.md) | Vacío es desactivado |
| **Devices of people** (dispositivos de personas) | Si el [acceso remoto](45-remote-access.md) llega a ella | Desactivado al principio |

**Sobre las direcciones que da el nodo.** Las nuevas salen de la segunda mitad del bloque, así que la primera mitad queda libre para las que elijas tú. El nodo se guarda la última
dirección del bloque, para responder desde ella. Si ya había máquinas en la red, la página dice antes del cambio qué dirección tendrá cada una.

**Sobre los servidores DNS.** Con nombres, es el nodo quien pregunta a esos servidores todo lo que no es de esta red. Una red cerrada con servidores DNS no está cerrada del todo:
un programa puede sacar datos en los nombres por los que pregunta. Si eso te preocupa, déjalo vacío. Entonces solo se encuentran las máquinas de la red.

### De la tarjeta de una máquina

| Ajuste | Para qué sirve | Ten en cuenta |
|---|---|---|
| **Connection** | **NAT**, **Network** o **Bridge** | **Bridge** es para uno que hiciste tú en el nodo |
| **Name** | Qué red | Una red que ya no está dice "(not available)" (no disponible) |
| **Fixed addresses** (direcciones fijas) | Las únicas que puede usar esta tarjeta | Sin ellas, cualquiera de la red que nadie haya fijado. Si el nodo da las direcciones, dará esta |
| **Spoofing protection** (protección contra suplantación) | Activada, la tarjeta solo puede usar sus propias direcciones | Desactivada solo para una máquina que es un router, o que tiene máquinas dentro |
| **Serving DHCP** (dar direcciones por DHCP) | Si puede dar direcciones a las demás | Bloqueado, menos en la máquina que es el servidor DHCP. Donde las da el nodo, no puede nadie más |

Merece la pena escribir una dirección fija. Evita que la tomen otras máquinas, y así el cortafuegos y **Why does this not arrive?** (¿por qué no llega esto?) saben de quién es.

### La lista, y su menú

| Qué | Qué hace |
|---|---|
| **State** (estado) | **Working**, **Needs attention** (necesita atención) con el motivo encima, o **Not on this node** (no está en este nodo) |
| **Addresses…** | Qué dirección tiene cada máquina |
| **Edit…** (editar) | Los mismos ajustes, menos el nombre |
| **Delete…** (borrar) | Solo cuando no la usa ninguna máquina |
| **Repair** (reparar) | Aparece con "The node is not as it was decided" (el nodo no está como se decidió), cuando algo de fuera de Oxhive cambió lo que había hecho. Lo vuelve a poner |

### Tarjetas físicas

| Columna | Qué dice |
|---|---|
| **State** | **Working**, **Waiting** (esperando: de un grupo, en reserva), **No link** (sin enlace), **Off** (apagada) o **Needs attention** |
| **Speed** (velocidad) | La acordada con el switch. Si una tarjeta de 10 Gb/s dice 100 Mb/s, sospecha del cable |
| **Used by** | El nodo, una red o un grupo, y qué programa del nodo la retiene |
| **Traffic** (tráfico) | Lo que pasa ahora |
| **Errors** (errores) | Desde que se encontró la tarjeta. Deja el puntero encima para ver los recientes, que son los que importan |

### Otros nodos, por un túnel

Esto hace un túnel **VXLAN**: la misma red en varios nodos, hecha a mano en cada uno, con el mismo **Tunnel number** (número del túnel), la **Address of this node** (dirección de
este nodo) y la lista de **Other nodes** (otros nodos). **No va cifrado**, así que úsalo solo en un cable del que te fíes. Está para unirse con equipos que hablan VXLAN. Entre
nodos de Oxhive, usa una [red entre nodos](42-networks-between-nodes.md), que va cifrada y se define una sola vez.

Lo probamos con dos nodos. Esto es lo que tiene que ser igual, y lo que hay que hacer dos veces:

- El nombre de la red, su número y sus direcciones son los mismos en los dos. Cada nodo tiene su propia **Address of this node** y su propia lista.
- El túnel usa el puerto UDP 14789, y no el 4789, que es el habitual. Díselo al equipo del otro extremo.
- **Las reglas son de cada nodo.** Un grupo solo cuenta las máquinas que están en ese nodo, así que escribe las reglas con direcciones, como `10.87.0.0/24`, y no de un grupo a
  otro.
- Una máquina que mueves no se lleva sus grupos. Movimos una en marcha, y nadie llegó a ella hasta que la pusimos en el grupo en el otro nodo.

Su **MTU** es 1450, porque el túnel ocupa algo de sitio.

### Desde un programa

| Ruta | Qué hace |
|---|---|
| `GET /networks` | Todo lo de esta página, con la `revision` |
| `POST /networks/preview` | Los pasos, los avisos y los riesgos de un cambio, sin hacerlo |
| `PUT /networks` | Lo hace. Con `accept_risk` si hay riesgos |
| `POST /networks/confirm` | Lo conserva. **Un programa también tiene que hacerlo**, con el `id` de `pending`, o el cambio se deshace antes de un minuto |
| `POST /networks/revert` | Lo deshace ahora |

Están en la [API](../../API.md), y para cambiar redes hace falta el permiso "Change networks and the firewall" (cambiar las redes y el cortafuegos), que se da en [personas y
roles](50-people-and-roles.md).

## Qué puede ir mal

| Mensaje | Qué significa | Qué hacer |
|---|---|---|
| Networks may not use eno1 on this node (eno1 carries the default route). (las redes no pueden usar eno1 en este nodo) | Es la tarjeta del nodo. El mensaje acaba diciendo que quien administra el nodo puede permitirlo con `oxhive-net serve --uplinks` | Otra tarjeta, o una VLAN |
| 10.10.0.0/24 (inside) and 10.10.0.0/25 (x) overlap (se solapan) | Dos redes con las mismas direcciones | Elige otro bloque |
| The node only gives addresses on a network that does not leave it, and x does (el nodo solo da direcciones en una red que no sale de él, y x sale) | En una red física las da otro | Déjalo en **By themselves** |
| The gateway 10.51.0.1 is not an address of network x (la puerta de enlace no es una dirección de la red x) | El router tiene que estar dentro del bloque | Corrige uno de los dos |
| Networks office and x use the same VLAN of eno2 on node node-a (las redes office y x usan la misma VLAN de eno2 en el nodo node-a) | Ese cable, sin número, ya es otra red | Usa la que hay, u otra VLAN |
| There is no interface eno9 on this node (no hay ninguna interfaz eno9 en este nodo) | Se sacó la tarjeta, o ahora se llama de otra manera | Mira en **Physical cards** |
| eno3 cannot be part of a group of cards: it is not free on this node (eno3 no puede formar parte de un grupo de tarjetas: no está libre en este nodo) | La usa otra cosa, o la retiene | Junto a cada tarjeta dice quién |
| eno2 is kept by netplan, in /etc/netplan, which may take it out of the switch when it starts again (a eno2 la retiene netplan, que puede sacarla del switch cuando arranque otra vez) | Un aviso. Otro programa del nodo también administra esa tarjeta | [Saca la tarjeta](#si-el-sistema-del-nodo-retiene-la-tarjeta) de la configuración de ese programa |
| eno3 is kept by netplan, in /etc/netplan, which would take it out of the group. Take it out of there first (a eno3 la retiene netplan, que la sacaría del grupo; sácala antes de ahí) | No se puede hacer un grupo con ella mientras netplan la tenga escrita | [Sácala](#si-el-sistema-del-nodo-retiene-la-tarjeta), sin tocar la tarjeta del nodo |
| Network inside has cards of web-1; move them to another one first (la red inside tiene tarjetas de web-1; pásalas antes a otra) | No se puede borrar mientras se usa | Cambia esas tarjetas |
| La máquina está en la red y no recibe dirección | En una red física responde el DHCP de esa red, si lo hay | Mira **Physical cards**, la VLAN en el switch, y si la tarjeta está configurada dentro de la máquina |
| No llega a nadie | No se puede llamar a nadie sin una regla | [El cortafuegos](43-firewall.md) enseña a preguntarlo, en **Why does this not arrive?** |

## Si se para el servicio

Las redes están en el sistema del nodo, no en el servicio. Si `oxhive-net` se para, las máquinas en marcha siguen hablando. Mientras tanto no se da ninguna dirección, no se
responde ningún nombre, y no se puede arrancar ninguna máquina que tenga una tarjeta en estas redes. Después de reiniciar el nodo, el servicio vuelve a poner todo.

## Pruébalo

**1.** Creas una red de solo este nodo para dos máquinas. Reciben direcciones, y un `ping` de una a la otra no llega. ¿Está rota la red?

<details><summary>Respuesta</summary>

No. Nadie puede llamar a una máquina hasta que lo dice una regla, ni siquiera desde la misma red. Escribe una regla con `icmp`, y llega. Pregunta antes en
**Why does this not arrive?**: se para en **Arriving** (al llegar), con "No rule allows it and inbound traffic is denied by default." (ninguna regla lo permite, y el tráfico de
entrada se deniega si no se dice otra cosa).

</details>

**2.** Tu nodo tiene una sola tarjeta, y quieres que una máquina tenga una dirección de la oficina. ¿Qué haces?

<details><summary>Respuesta</summary>

Oxhive no da esa tarjeta entera a una red, porque perderías el nodo. Compra una segunda tarjeta, que es barata y separa las máquinas de la administración. O, si tu switch tiene
VLAN, pon en una la red de las máquinas. O haz a mano un puente en el nodo, sabiendo que no se filtra.

</details>

**3.** Crea una red, y cierra la página en cuanto pulses **Apply**. Ábrela otra vez a los dos minutos. ¿Está la red?

<details><summary>Respuesta</summary>

Depende de cuándo la cerraste. La página confirma el cambio unos tres segundos después de hacerlo. Si se cerró antes, no confirmó nadie, y la red ya no está. Es lo mismo que pasa
cuando un cambio corta el camino entre tú y el nodo.

</details>

## Para saber más

- [Redes entre nodos](42-networks-between-nodes.md), cuando hay más de un nodo.
- [El cortafuegos](43-firewall.md), que es lo que necesitas ahora.
- [Cómo se administran las tarjetas del nodo](../../NETWORKS.md#cards-of-the-node), y junto a qué otros programas se probó.
- [El módulo, por dentro](../../../crates/oxhive-net/README.md).
