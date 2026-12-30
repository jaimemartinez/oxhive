<!-- made from d022208b, text ffc8b4dde0e3 -->
# Las ideas de las redes

[English](../40-network-ideas.md)

Al final de este capítulo sabrás leer una dirección como `192.0.2.20/24`, decir qué camino toma un paquete y explicar qué son una VLAN y una MTU. No necesitas
saber nada de redes. Si las palabras máquina y nodo son nuevas para ti, lee antes [las ideas](00-ideas.md).

Los ejemplos se ejecutaron en web-1, una máquina con Ubuntu 24.04. Puedes escribirlos en cualquier Linux.

## Un cable, un switch y una tarjeta

Dos ordenadores se pueden unir con un cable. Para más de dos está el **switch** (conmutador): una caja donde se enchufan todos los cables, que lleva cada mensaje al
ordenador al que va dirigido.

El lugar donde el cable entra en el ordenador es la **tarjeta de red**. Cada tarjeta tiene un número propio de fábrica, la **dirección MAC**, como
`52:54:00:10:00:65`. El switch solo mira ese número.

Una máquina también tiene tarjetas, y el nodo tiene un switch hecho por un programa para cada red. La máquina no nota la diferencia. En web-1, esta orden muestra las
tarjetas, con sus direcciones MAC:

```sh
ip -br link
```

```text
lo               UNKNOWN        00:00:00:00:00:00 <LOOPBACK,UP,LOWER_UP>
eth0             UP             52:54:00:10:00:65 <BROADCAST,MULTICAST,UP,LOWER_UP>
enp3s0           UP             52:54:00:20:00:65 <BROADCAST,MULTICAST,UP,LOWER_UP>
```

`eth0` y `enp3s0` son sus dos tarjetas. `lo` no es una tarjeta: es como la máquina habla consigo misma, y su dirección es siempre `127.0.0.1`.

Lo que se envía no viaja entero. Se corta en **paquetes**, trozos pequeños que dicen cada uno de quién son y para quién.

## Una dirección

Una dirección MAC dice qué tarjeta es, pero no dónde está. Para eso está la **dirección IP**, cuatro números de 0 a 255 con puntos entre ellos. Tiene dos partes, como
una calle y un número de casa.

![En 192.0.2.20/24 los tres primeros números son la red, y el último es la máquina](img/40-address.svg)

Lo que va después de la barra dice dónde está el corte. Se llama **máscara**. Cada número de la dirección tiene 8 bits, así que `/24` significa que los tres primeros números
son de la red. Algunos programas escriben la misma máscara como `255.255.255.0`.

| Máscara | Es de la red | Direcciones para máquinas | Habitual para |
|---|---|---|---|
| `/32` | Todo | 1, esa dirección sola | Una regla sobre un solo ordenador |
| `/28` | Tres números y medio | 14 | Una red pequeña |
| `/24` | Tres números | 254 | Casi cualquier red |
| `/16` | Dos números | 65 534 | Una empresa entera, para cortarla en otras más pequeñas |

Una `/24` tiene 256 números y solo 254 son para máquinas. El primero, `192.0.2.0`, es el nombre de la propia red. El último, `192.0.2.255`, sirve para hablar con todas sus
máquinas a la vez.

Una red se escribe con su primera dirección y su máscara: `192.0.2.0/24`. Oxhive lo llama **block** (bloque), y la página pide uno en **Addresses** (direcciones).

### ¿Qué direcciones puedes usar?

Las direcciones de Internet tienen dueño. Estos tres bloques no lo tienen, y están para las redes de casas y empresas:

- `10.0.0.0/8`, de `10.0.0.0` a `10.255.255.255`
- `172.16.0.0/12`, de `172.16.0.0` a `172.31.255.255`
- `192.168.0.0/16`, de `192.168.0.0` a `192.168.255.255`

Se llaman **direcciones privadas**. Cualquiera puede usarlas, y nadie puede llegar a ellas desde Internet. Para una red nueva toma un trozo que no se use en tu casa, en tu
oficina ni en los sitios desde los que te vas a conectar. Dos redes con las mismas direcciones no se pueden unir después sin cambiar una de ellas.

> **Conviene saber.** Esta guía escribe `192.0.2.0/24` para la oficina y `198.51.100.0/24` para el mundo de fuera. Están reservadas para ejemplos. Pon las tuyas en su
> lugar.

## El camino de un paquete

web-1 tiene la dirección `192.0.2.20/24` y quiere hablar con alguien. Primero compara la parte de red de la otra dirección con la suya.

![En la misma red llama directamente, y para lo demás da el paquete al router](img/40-path.svg)

- **Es la misma.** El otro está en el mismo switch. web-1 pregunta en voz alta "¿quién tiene 192.0.2.30?", el dueño responde con su dirección MAC, y el paquete va allí
  directamente.
- **Es otra.** web-1 no puede llegar por sí misma. Da el paquete al **router**, un ordenador que está en varias redes a la vez y pasa paquetes entre ellas. En una casa es el
  aparato de la compañía de Internet. Algunos programas lo llaman **gateway** o puerta de enlace.

Así que una máquina necesita tres cosas para hablar con el mundo: una dirección, una máscara y la dirección de su router. Míralas en la tuya:

```sh
ip -br address
ip route
```

```text
lo               UNKNOWN        127.0.0.1/8 ::1/128
eth0             UP             192.0.2.20/24 fe80::5054:ff:fe10:65/64
enp3s0           UP             10.10.0.128/24 metric 100 fe80::5054:ff:fe20:65/64

default via 192.0.2.1 dev eth0 proto static
10.10.0.0/24 dev enp3s0 proto kernel scope link src 10.10.0.128 metric 100
192.0.2.0/24 dev eth0 proto kernel scope link src 192.0.2.20
…
```

web-1 está en dos redes, una con cada tarjeta. En la segunda lista, `default via 192.0.2.1` es el router: allí va todo lo que no está en las otras líneas. Las direcciones que
empiezan por `fe80::` son de IPv6, que tiene [su propio capítulo](44-ipv6.md).

Puedes preguntar qué camino tomaría para una dirección, sin enviar nada:

```sh
ip route get 10.10.0.129
ip route get 198.51.100.7
```

```text
10.10.0.129 dev enp3s0 src 10.10.0.128 uid 1000
198.51.100.7 via 192.0.2.1 dev eth0 src 192.0.2.20 uid 1000
```

La primera no tiene `via`: va directamente, por la tarjeta `enp3s0`. La segunda va al router.

> **Cuidado.** Una máquina debe tener un solo router, en una de sus tarjetas. Con dos, las respuestas pueden salir por el que no es, y las conexiones fallan de maneras difíciles de
> entender.

## Quién da la dirección

Hay dos maneras:

- **A mano.** Escribes la dirección, la máscara y el router en la máquina. Va bien para servidores, que los demás tienen que encontrar siempre en el mismo sitio.
- **Sola.** La máquina pregunta al arrancar, y alguien de la red responde con todo lo que necesita. Eso es **DHCP**. En una casa lo hace el router. En una red de Oxhive que no
  sale del nodo, puede hacerlo el nodo.

Si dos máquinas tienen la misma dirección, las dos funcionan mal, unas veces una y otras veces la otra. Así que nunca escribas a mano una dirección que el servidor DHCP pueda dar
a otra máquina.

> **Conviene saber.** En una red donde el nodo da las direcciones, cada máquina conserva la suya mientras existe, también cuando está apagada.

## Nombres

Nadie recuerda números. **DNS** es el servicio que responde qué dirección tiene un nombre. Cada máquina conoce la dirección de un servidor DNS y le pregunta. Así se pregunta por la
dirección de otra máquina:

```sh
resolvectl query db-1.inside.internal
```

```text
db-1.inside.internal: 10.10.0.129              -- link: enp3s0
```

Cuando "Internet no funciona", muchas veces son solo los nombres. Para distinguirlo, prueba también una dirección. Si la dirección funciona y el nombre no, el problema es el
servidor DNS.

## Los puertos, y qué es una conexión

Una dirección puede ofrecer muchas cosas a la vez: una página web, una base de datos, una entrada para administrarla. Cada una espera en un **puerto**, un número de 1 a 65535. La
dirección te lleva al edificio, y el puerto a la puerta.

| Puerto | Habitualmente |
|---|---|
| 22 | SSH, para trabajar en un Linux desde lejos |
| 53 | DNS |
| 80, 443 | Páginas web, sin cifrar y cifradas |
| 3389 | El escritorio de un Windows |
| 5432, 3306 | Bases de datos, PostgreSQL y MySQL |

Hay dos maneras de hablar con un puerto. Con **TCP** hay primero un saludo. Lo que se pierde se vuelve a enviar, y los dos lados saben que el otro está ahí. Con **UDP** no hay
saludo: cada paquete va por su cuenta y nadie dice si llegó. Las páginas, el correo y las bases de datos usan TCP. Los nombres, las llamadas y los juegos suelen usar UDP. Por eso
una regla dice `tcp/443` o `udp/53`, y no solo un número.

`ping` no usa ninguna de las dos. Envía un "¿estás ahí?" (**ICMP**) que muchos ordenadores no responden a propósito. El de web-1 tampoco responde mientras ninguna regla lo permita:

```sh
ping -c 2 -W 1 192.0.2.20
```

```text
2 packets transmitted, 0 received, 100% packet loss, time 1047ms
```

Y su página web funcionaba en ese momento. **Que ese `ping` falle no significa que la máquina esté apagada.** Qué llamadas entran lo decide [el cortafuegos](43-firewall.md).

## NAT, o muchos detrás de una dirección

Las direcciones privadas no sirven en Internet. Cuando abres una página desde casa, tu router escribe en el paquete su propia dirección, recuerda quién preguntó y te da la respuesta
cuando vuelve. Eso es **NAT**.

Tiene una consecuencia. Quien está detrás puede llamar hacia fuera, y nadie puede llamar hacia dentro, porque el router no sabe para qué ordenador es una llamada que nadie esperaba.
Para dejar entrar una, le dices al router: "lo que llegue al puerto 8443 es para este". Eso es **publicar un puerto**.

Una máquina nueva de Oxhive está conectada así, con el nodo como router. Es cómodo para probar cosas, y no basta cuando otros tienen que llegar a la máquina.

## VLAN: varias redes en un cable

Una oficina quiere tener las cámaras separadas de los ordenadores. Podría comprar otro switch y tender otros cables. O puede usar una **VLAN**: el switch escribe un número en cada
paquete, de 1 a 4094, y solo junta los que tienen el mismo número.

![Por un solo cable van la oficina, sin número, y las cámaras, con el número 20](img/40-vlan.svg)

El número lo ponen y lo quitan los switches y el nodo. Las cámaras y las máquinas no lo ven nunca. Un ordenador de la red de la oficina no puede llegar a las cámaras, a no ser que un
router una las dos redes.

En la página de un switch, en su manual o en un correo de quien administra la red, leerás:

| Palabra | Qué significa |
|---|---|
| Untagged (sin etiqueta) | Va sin número. Un ordenador normal espera esto |
| Tagged (con etiqueta) | Va con su número. El otro extremo tiene que saber qué hacer con él: un nodo, otro switch |
| Trunk (troncal) | Un puerto del switch que lleva varias VLAN, con etiqueta. El cable del nodo necesita uno |
| Access port (puerto de acceso) | Un puerto para una sola VLAN, sin etiqueta. Para un ordenador o una cámara |

El error más frecuente es que nadie se lo dijo al switch. El nodo pide la VLAN 20, el puerto del switch no la lleva, y no llega nada. Nadie da un error.

## MTU: qué tamaño puede tener un paquete

Una tarjeta de red acepta paquetes hasta un tamaño, la **MTU**. En casi todas las redes es de 1500 bytes. `ping` puede comprobarlo. Esto envía un paquete de 1500 exactos, y después
otro con un byte más:

```sh
ping -M do -c 1 -s 1472 192.0.2.50
ping -M do -c 1 -s 1473 192.0.2.50
```

```text
1480 bytes from 192.0.2.50: icmp_seq=1 ttl=64 time=4.62 ms
…
ping: local error: message too long, mtu=1500
```

El número es 1472 porque `ping` y la dirección ocupan 28 bytes más. `-M do` significa "no lo cortes en trozos". El error dice que el mensaje es demasiado largo.

Te encontrarás con la MTU cuando una red viaje dentro de otra. Un **túnel** mete cada paquete dentro de otro mayor, para cifrarlo o para llevarlo a otro nodo. El envoltorio también
ocupa sitio.

![Un túnel que añade 150 bytes deja 1350 para la máquina, y uno de 1500 no cabe](img/40-mtu.svg)

Si alguien por el camino cree que caben 1500 y no caben, los paquetes grandes se pierden. El síntoma es extraño: `ping` funciona, puedes entrar por SSH, y una lista larga o una página
web se queda a medias. **Cuando lo pequeño funciona y lo grande se cuelga, piensa en la MTU.**

Oxhive se ocupa de esto en sus propias [redes entre nodos](42-networks-between-nodes.md): da a las máquinas el tamaño que cabe, y prueba un paquete grande entre los nodos para ver
que llega. Tienes que pensar en ello si usas túneles propios, o una red con paquetes grandes (**jumbo**, 9000): ahí todas las tarjetas y todos los switches del camino tienen que tener
el mismo tamaño.

## Todas las palabras

| Palabra | Qué es |
|---|---|
| Tarjeta de red | Por donde una máquina se une a una red |
| Dirección MAC | El número de una tarjeta |
| Switch | Lo que une las tarjetas de una red |
| Paquete | Un trozo de lo que se envía, con de quién es y para quién |
| Dirección IP | Dónde está una máquina: una parte para la red y otra para ella |
| Máscara | Por dónde se corta la dirección, como `/24` |
| Bloque | Todas las direcciones de una red, como `192.0.2.0/24` |
| Dirección privada | La que cualquiera puede usar por dentro, y que Internet no conoce |
| Router, gateway, puerta de enlace | Quien pasa paquetes de una red a otra |
| DHCP | Cómo se le da su dirección a una máquina |
| DNS | Cómo un nombre se convierte en una dirección |
| Puerto | El número de una puerta dentro de una dirección |
| TCP, UDP | Las dos maneras de hablar con un puerto |
| ICMP | Lo que usa `ping` |
| NAT | Muchos que salen con la dirección de uno |
| VLAN | Una red numerada dentro de un cable compartido |
| MTU | El paquete más grande que acepta una red |
| Túnel | Una red que viaja dentro de otra |

## Qué puede ir mal

| Qué ves | Qué suele ser | Cómo saberlo |
|---|---|---|
| `Network is unreachable` (no se puede llegar a la red) | La máquina no tiene router | `ip route` no tiene ninguna línea con `default` |
| La dirección empieza por `169.254` | Pidió una dirección y nadie respondió | Mira si alguien da direcciones en esa red |
| Una dirección funciona y su nombre no | El servidor DNS | `resolvectl status` dice a cuál se pregunta |
| Funciona a ratos | Dos con la misma dirección | Apaga una y haz `ping` a su dirección: alguien sigue respondiendo |
| Llega a su propia red y a nada más | El router, o la máscara | `ip route get` con una dirección de fuera |
| No llega nada en una VLAN | El switch no lleva ese número hasta el nodo | Pregunta a quien administra el switch si el puerto es un trunk con esa VLAN |
| Lo pequeño funciona y lo grande se cuelga | La MTU | `ping -M do -s 1472` al otro extremo, y cada vez menor hasta que responda |

Esto sale de cómo funcionan las redes en general, no de mensajes de Oxhive. En la prueba de este capítulo solo vimos el caso de la MTU.

## Pruébalo

**1.** Una máquina tiene `192.0.2.20/24`. ¿A cuáles de estas llega sin router: `192.0.2.200`, `192.0.3.20`, `198.51.100.20`?

<details><summary>Respuesta</summary>

Solo a `192.0.2.200`. Con `/24` tienen que ser iguales los tres primeros números. El tercer número de `192.0.3.20` es 3, así que es otra red.

</details>

**2.** Necesitas una red para 40 máquinas que nunca serán más de 100. La oficina usa `192.168.50.0/24`. ¿Qué bloque eliges?

<details><summary>Respuesta</summary>

Cualquier `/24` privada que no esté en uso, como `10.10.0.0/24`. Tiene 254 direcciones, más que suficientes, y es fácil de leer. `192.168.50.0/24` no: es la de la oficina, y entonces
nadie sabría de cuál de las dos es una dirección.

</details>

**3.** Las cámaras están en la VLAN 20. Un programa de la oficina tiene que verlas. ¿Qué falta, y dónde decidirías lo que puede pasar?

<details><summary>Respuesta</summary>

Un router con un pie en cada red, porque las VLAN no se ven entre sí. Ahí se decide lo que puede pasar. La otra manera es dar a una máquina dos tarjetas, una en cada red, y ejecutar
el programa en ella. Es lo que hace la tienda con su base de datos en [el cortafuegos](43-firewall.md).

</details>

## Para saber más

- [Redes de un nodo](41-networks-of-a-node.md): crea una, y llévala a una VLAN.
- [Encontrar un fallo](80-find-a-fault.md): las mismas preguntas, como un árbol.
- Todas las palabras de la guía están en [91-words.md](91-words.md).
