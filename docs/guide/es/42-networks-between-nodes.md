<!-- made from a05a1170, text aa21e0521db7 -->
# Redes entre nodos

[English](../42-networks-between-nodes.md)

Al final de este capítulo sabrás unir en una red máquinas que están en nodos distintos, y mover una de ellas de un nodo a otro sin cortar sus conexiones. Necesitas dos nodos que
estén [emparejados](60-several-nodes.md), y conocer [las redes de un nodo](41-networks-of-a-node.md).

## La idea

Una red entre nodos es un solo switch que está en varios nodos a la vez. Las máquinas no lo saben. Son todas vecinas, funcionen en el ordenador en que funcionen.

![web-1 está en node-a y db-1 en node-b, en una sola red que va cifrada entre los nodos](img/42-one-network.svg)

Lo que va de un nodo a otro se cifra con **WireGuard**, un programa para túneles que viene con Linux. Así que los nodos pueden estar unidos por cualquier red, también por una de la
que no te fías.

Lo que ganas está en la última línea del dibujo. En un traslado normal, una máquina llega a un lugar con otra red, y su dirección ya no sirve. Aquí la red es la misma, así que se
lleva la dirección consigo.

Compárala con la otra manera de hacer lo mismo: una [VLAN](41-networks-of-a-node.md#3-las-cámaras-en-la-vlan-20) que llega a todos los nodos.

| | Red entre nodos | Una VLAN en todos los nodos |
|---|---|---|
| Qué necesitan los switches | Nada | Llevar la VLAN a cada nodo |
| Dónde se escribe | Una vez, en cualquier nodo | En cada nodo, y en los switches |
| Cifrada | Sí | No |
| Salida | Una máquina que pones tú | El router de esa red |
| Hasta | 32 nodos | Lo que permitan tus switches |

## Un caso real: la base de datos se va a otro nodo

La tienda tiene su página, web-1, y su base de datos, db-1, en node-a. Queremos que db-1 se vaya a node-b, porque hay que apagar node-a, y que nadie lo note.

### 1. Abre el puerto

Los nodos hablan entre sí por el **puerto UDP 14790**. Si hay un cortafuegos entre ellos, ábrelo en los dos sentidos. Cada nodo tiene que llegar directamente a todos los demás.

### 2. Crea la red

1. En node-a, en **Networks** (redes), pulsa **New network between nodes…** (red nueva entre nodos).
2. En **Name** (nombre) escribe `red`. En **Addresses** (direcciones), un bloque que no use nadie: `10.70.0.0/24`.
3. En **At most** (como mucho) elige cuántos nodos podrá tener alguna vez. Dejamos sitio para `4 nodes` (4 nodos).
4. En **Names** (nombres) elige "Machines find each other as web.red.internal" (las máquinas se encuentran como web.red.internal). Marca node-b, y pulsa **Create** (crear).

![El diálogo New network between nodes, vacío, con node-b para marcar y una nota sobre lo que no se puede cambiar después](../img/42-new-network.png)

> **Cuidado.** El nombre, las direcciones y el número de nodos no se pueden cambiar después. El bloque se reparte entre los nodos: con 4, cada uno da direcciones de su propia
> cuarta parte. Así dos nodos que no se oyen nunca dan la misma. Si dudas, elige un bloque más grande y más nodos.

### 3. Acéptala en el otro nodo

En node-b, **Networks** dice ahora "node-a invites this node to the network red, 10.70.0.0/24." (node-a invita a este nodo a la red `red`). Pulsa **Accept** (aceptar). Nadie puede
meter un nodo en una red sin su administrador.

En unos segundos, **Connections** (conexiones) dice **Connected** (conectado) en los dos lados. Eso se mide dentro del canal cifrado, así que también vale para el tráfico de las
máquinas.

Con las máquinas conectadas y la regla del paso 5, la página de node-a queda así. "1 of 1 node connected" (1 de 1 nodo conectado) está bien, aunque la red tiene dos nodos: cada
nodo cuenta a los demás, y no a sí mismo.

![La red llamada red con 1 de 1 nodo conectado, su conexión con node-b, su regla de web a db y sus dos grupos](../img/42-networks.png)

### 4. Conecta las máquinas

En los ajustes de cada máquina, dale una tarjeta con **Connection** (conexión) en "Network" (red) y **Name** en `red`. Dentro de web-1 vimos entonces:

```sh
ip -br address show enp1s0
```

```text
enp1s0           UP             10.70.0.1/24 metric 100 fe80::546f:99ff:fee3:7f61/64
```

La **MTU** de esta red es 1350 y no 1500, porque el cifrado ocupa algo de sitio en cada paquete. Las máquinas la aprenden solas. Una con una tarjeta que [no es VirtIO](10-machines.md#tarjetas-de-red) solo la aprende si pide su dirección por DHCP. Con una dirección fija, escribe 1350 en su sistema.

### 5. La regla

Como en todas las redes de Oxhive, nadie puede llamar hasta que lo dice una regla. Estas redes tienen sus propios grupos y reglas, que están en todos sus nodos.

1. En el menú de `red`, elige **New group…** (grupo nuevo). Llámalo `web`, y marca la tarjeta de web-1. Crea otro, `db`, con db-1.
2. Elige **New rule…** (regla nueva). **Who** (quién) es `web`, **May reach** (puede llegar a) es `db`, y **On** (en) es `tcp/5432`.

Desde web-1, por su nombre:

```sh
nc -w 4 db-1.red.internal 5432
```

```text
12 orders
```

### 6. Muévela

Una máquina solo puede ir a un nodo que tiene todas sus redes. La nuestra todavía tenía una tarjeta en `inside`, que es solo de node-a, y antes de moverla Oxhive dijo que node-b no
tiene ninguna red inside, y que la creáramos antes allí, o la aceptáramos si es entre nodos:

```text
On node-b: This node has no network inside: create it here first, or accept it if it is between nodes
```

Quitamos esa tarjeta. Después, en la página de db-1, [la movimos](61-moving-machines.md) a node-b en marcha. En web-1 había un programa que enviaba una letra a db-1 diez veces por
segundo por una conexión que era siempre la misma, y apuntaba la espera más larga:

```text
Now on node-b. The machine was stopped for 301 ms
1798213325 longest wait 1.26
```

La conexión no se cortó. La letra que más tardó volvió en 1.26 segundos, en un laboratorio pequeño donde los dos nodos estaban en un solo ordenador. La dirección seguía siendo
`10.70.0.2`, y la regla seguía valiendo.

## Cuando los nodos no se oyen

No hay ningún nodo al mando. Cada uno tiene escrita la red entera, y trabaja solo. Cortamos el cable entre los dos unos 50 segundos, y vimos esto:

- En menos de un minuto, el otro nodo estaba **Not connected** (no conectado).
- Las máquinas de un mismo nodo siguieron como siempre entre ellas.
- La conexión entre web-1 y db-1 esperó 53 segundos, y siguió cuando volvió el cable. No se cortó. Un programa que espera menos que eso se habría rendido.

### Dos versiones

Hay un caso que tienes que decidir tú. Si alguien cambia la red en cada lado mientras no se oyen, hay dos redes con el mismo nombre.

![Cada nodo pasa de la versión 3 a una versión 4 distinta, y una persona elige una](img/42-two-versions.svg)

Lo hicimos: en node-a añadimos una regla para `ping`, y en node-b una para SSH. Cuando volvió el cable, la página decía en los dos que `red` se había cambiado en ambos sitios sin que
se oyeran, y que cada nodo sigue con su propia versión:

```text
red was changed here and on node-b without them hearing each other. Each node goes on with its own version.
```

Pulsa **Choose one** (elegir una). Ves las diferencias entre las dos, y eliges en **Keep** (conservar). Lo que está solo en una de ellas va en negrita. La que eliges va a todos los
nodos, y lo que estaba solo en la otra se pierde. Si quieres las dos cosas, apunta antes lo que falta, y añádelo otra vez.

![Las dos versiones de red una debajo de la otra, cada una con la regla que le falta a la otra en negrita, y la elección en Keep](../img/42-versions.png)

Oxhive no las junta solo a propósito. La mitad de las reglas de una y la mitad de la otra serían un cortafuegos que no ha pensado nadie.

Para evitarlo: si falta un nodo, espera para hacer cambios.

## La salida

Esta red no sale a Internet por sí misma. Si sus máquinas lo necesitan, una de ellas es el router.

![db-1 sale a través de la máquina router, que está en otro nodo](img/42-way-out.svg)

1. Crea una máquina con dos tarjetas. Una está en una red que sale, como `office`. La otra está en `red`.
2. En esa segunda tarjeta, escribe la dirección del router en **Fixed addresses** (direcciones fijas), por ejemplo `10.70.0.60`, y desactiva **Spoofing protection** (protección
   contra suplantación). Un router envía paquetes de otros, y la protección los pararía.
3. Dentro de la máquina, escribe esa misma dirección en la tarjeta, y conviértela en un router. Sirve cualquier sistema para routers. En un Linux corriente son estas tres cosas:

   ```sh
   sudo sysctl -w net.ipv4.ip_forward=1
   sudo nft add table ip way
   sudo nft 'add chain ip way out { type nat hook postrouting priority 100; }'
   sudo nft add rule ip way out ip saddr 10.70.0.0/24 ip daddr != 10.70.0.0/24 masquerade
   ```

   Duran hasta que se apaga. El sistema tiene sus archivos para conservarlas.
4. En el menú de `red`, **Edit…** (editar), escribe esa dirección en **Router**. Las máquinas la aprenden la próxima vez que piden su dirección.
5. **Escribe una regla.** Pon el router en un grupo, y deja que las direcciones de la red, `10.70.0.0/24`, lleguen a ese grupo en lo que pueda salir.

El último paso es el que se olvida. Lo que va a Internet entra primero en el router, y nadie entra en una máquina sin una regla. Sin ella, desde db-1 se agota el tiempo de espera:

```text
curl: (28) Connection timed out after 5004 milliseconds
```

Con ella, llegó la misma página de un ordenador de la oficina. Esa regla también deja que las máquinas llamen al propio router, así que cierra dentro de él lo que no deban usar.

Si su nodo muere, las demás siguen hablando, y no sale nadie hasta que el router vuelve a estar en marcha. Es una buena máquina para la [alta
disponibilidad](62-high-availability.md).

La última dirección del bloque no puede ser el router. Es la que usa cada nodo para dar las direcciones, y Oxhive lo dice: "The router needs an address of 10.71.0.0/24, and not the
last one, 10.71.0.254, which is for giving the others" (el router necesita una dirección de 10.71.0.0/24, y no la última, 10.71.0.254, que es para dar las demás).

Muchas máquinas no lo necesitan. Dales una segunda tarjeta en una red de su nodo que salga, pero recuerda que esa tarjeta tiene que existir en cada nodo al que pueda ir la máquina.

## Todos los ajustes

| Ajuste | Para qué sirve | Ten en cuenta |
|---|---|---|
| **Name** | Cómo la llamas, y parte de los nombres | Hasta 11 letras, cifras o guiones. Para siempre |
| **Addresses** | El bloque | Para siempre. No puede solaparse con otra red |
| **At most** | 4, 8, 16 o 32 nodos | Para siempre. Más nodos, menos direcciones para cada uno |
| **Router** | La máquina que es la salida | Opcional |
| **DNS servers** (servidores DNS) | A quién preguntar por los nombres de fuera | Cada nodo pregunta por su cuenta, así que no pueden ser máquinas de esta red |
| **Names** | `machine.network.internal` | Todos los nodos necesitan una versión que lo conozca. Igual en todos los nodos |
| **IPv6** | `auto`, una `/64`, o nada | Lo mismo. Mira [IPv6](44-ipv6.md) |
| Los nodos | Quién está en ella | Solo los emparejados. Cada uno acepta |

**Leave…** (salir) saca este nodo de la red. No te deja mientras la use una máquina. Si otro nodo saca el tuyo, sus máquinas siguen entre ellas, y la página lo dice.

| Estado | Qué significa |
|---|---|
| **2 of 2 nodes connected** (2 de 2 nodos conectados) | Todo bien. El número no cuenta este nodo |
| **Only this node** (solo este nodo) | No hay nadie más en ella |
| **Two versions** (dos versiones) | Tienes que elegir una |
| **Needs attention** (necesita atención) | El motivo está encima de la lista |
| **This node was taken out** (se sacó este nodo) | Pasa sus máquinas a otra red, y sal de ella |

| Conexión | Qué significa |
|---|---|
| **Connected**, **Not connected** | Si se oyen ahora, y desde cuándo, en **Since** (desde) |
| **Connecting** (conectando) | Todavía no se ha medido |
| **Has not accepted it yet** (todavía no la ha aceptado) | Alguien tiene que pulsar allí **Accept** |
| **Not reachable, or has not accepted it** (no se llega a él, o no la ha aceptado) | Ese nodo no responde a este |
| **Not paired with this node** (no emparejado con este nodo) | [Emparéjalos](60-several-nodes.md). Todos los nodos de una red tienen que estar emparejados entre sí |

### Desde un programa

| Ruta | Qué hace |
|---|---|
| `GET /networks/shared` | Las redes, sus reglas, y quién está conectado |
| `POST /networks/shared` | Crea una |
| `PUT /networks/shared/{id}` | La cambia, con la `revision` que leíste. Aquí están también las reglas y los grupos |
| `POST /networks/shared/{id}/accept` | Acepta la invitación |
| `POST /networks/shared/{id}/resolve` | Elige entre dos versiones |
| `DELETE /networks/shared/{id}` | Sale de ella |

Para verlas hace falta poder ver el nodo entero, y para cambiarlas ser administrador de todo.

## Qué puede ir mal

| Mensaje | Qué significa | Qué hacer |
|---|---|---|
| node-b cannot be heard. Machines of this node go on among themselves. Check that UDP port 14790 is open between the nodes. (no se oye a node-b; las máquinas de este nodo siguen entre ellas; comprueba que el puerto UDP 14790 está abierto entre los nodos) | No llega nada de él | ¿Está encendido? ¿Está abierto el puerto en los dos sentidos? |
| Large packets do not reach node-b: the network in between has an MTU smaller than usual, and some connections may hang. (los paquetes grandes no llegan a node-b: la red de en medio tiene una MTU menor de lo habitual, y algunas conexiones pueden colgarse) | El cable entre los nodos lleva menos de 1500 | Corrige la MTU de ese camino. Hasta entonces una página web puede abrirse y un archivo grande quedarse a medias |
| There are two versions of this network: choose one before changing it (hay dos versiones de esta red: elige una antes de cambiarla) | Mira más arriba | **Choose one** |
| Somebody changed the network in the meantime. Look at it again before going on. (alguien cambió la red mientras tanto; mírala otra vez antes de seguir) | Otra persona fue más rápida | Ábrela otra vez, y repite tu cambio |
| On node-b: This node has no network inside: create it here first, or accept it if it is between nodes (este nodo no tiene ninguna red inside: créala antes aquí, o acéptala si es entre nodos) | La máquina tiene una tarjeta que no tendría adónde ir | Quita la tarjeta, o crea la red allí |
| Every node has to understand names before it is used, and node-b has not said that it does… (todos los nodos tienen que entender los nombres antes de que se usen, y node-b no ha dicho que los entienda) | Un nodo tiene un Oxhive más antiguo, o todavía no se le ha oído | Actualízalo, o espera. Las palabras se tomaron del programa: nuestros nodos eran iguales |
| red tiene una regla y no llega | Las reglas de una red entre nodos no son las de **Firewall** (cortafuegos) | **Why does this not arrive?** (¿por qué no llega esto?) ve las dos, y también si los nodos se oyen |

Si `oxhive-net` se para en un nodo, el tráfico sigue. Mientras tanto no se da ninguna dirección, y la página no sabe quién está conectado.

## Pruébalo

**1.** Tienes tres nodos y nunca tendrás más de seis. ¿Cuántos eliges en **At most**, con el bloque `10.70.0.0/24`?

<details><summary>Respuesta</summary>

8. Cada parte tiene 32 direcciones, así que cada nodo puede dar unas 30. Si vas a tener más máquinas que esas en un nodo, toma un bloque más grande, por ejemplo `10.70.0.0/22`.
   Después no se puede cambiar.

</details>

**2.** node-b estuvo apagado un fin de semana. Mientras tanto escribiste tres reglas en node-a. ¿Qué tienes que hacer cuando vuelva?

<details><summary>Respuesta</summary>

Nada. La versión de node-a viene de la que tiene node-b, así que node-b la toma. Solo hay dos versiones si se cambiaron las dos.

</details>

**3.** Una máquina con una tarjeta en `red` y otra en `office` tiene que poder moverse a node-b. ¿Qué falta?

<details><summary>Respuesta</summary>

Una red llamada `office` también en node-b, en un cable que llegue a la misma oficina. Si es otra red con el mismo nombre, la máquina llegará con una dirección que allí no sirve.

</details>

## Para saber más

- [Mover una máquina](61-moving-machines.md), con todo lo que puede impedirlo.
- [Cómo están hechas estas redes](../../NETWORKS.md): el camino de un paquete, quién puede decir qué, y los límites.
