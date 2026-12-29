<!-- made from 5ff0ae16, text 5b05daf0a79f -->
# El mapa de las redes

[English](../46-map-of-the-networks.md)

Al final de este capítulo podrás ver de un vistazo por qué cable sale cada máquina, saber qué se queda sin red antes de quitar ese cable, y encontrar por qué dos máquinas no se ven. Necesitas
[una red](41-networks-of-a-node.md) con alguna máquina en ella.

## La idea

Entre una máquina y el exterior hay una cadena: la red, quizá una VLAN, una tarjeta o un grupo de tarjetas, y un cable. Las listas de **Networks** (redes) enseñan cada parte por separado. El mapa enseña la cadena.

Lo que importa no es solo qué está unido, sino qué queda cuando algo falla:

![Falla la tarjeta eno2: web-1 tiene otro camino por office, y nvr-1 solo llega a su propio nodo](img/46-falls.svg)

El mapa hace esa cuenta por ti, para cada pieza, con las cosas como están en ese momento.

## Un caso real: un cable que nadie echa de menos hasta que es tarde

Lo hicimos con un nodo llamado `a`. Dos tarjetas, `ox1` y `ox2`, trabajan como el grupo `main`. Por él van dos redes: `office`, y `cams` en la VLAN 20. Hay tres máquinas: `web`, `recorder` y `db`, que está apagada. Un segundo nodo, `b`, comparte una red con él.

### 1. Ábrelo

En **Networks**, abre la pestaña **Map** (mapa). La página lo recuerda: la próxima vez, **Networks** abre lo último que usaste.

![Los nodos con sus tarjetas a la izquierda, las redes en el centro y las máquinas a la derecha, unidos por líneas](../img/46-map.png)

Se lee de izquierda a derecha. Cada pieza tiene su estado, con una marca y con palabras. Con pocas máquinas está todo. Con muchas, se abre en un resumen: los nodos y las redes juntos por clases, cada grupo con sus cuentas.

### 2. Pregunta qué pasa si falla una tarjeta

Pulsa `ox1`. Lo demás se va, y queda solo lo que pasa por esa tarjeta. Arriba dice que nadie se queda sin red, porque el grupo sigue con la otra:

```text
If it fails: Nobody is left without network: main goes on with ox2.
```

Vuelve con **Whole map** (mapa entero), y pulsa el grupo, `main`. Ahora tres máquinas pierden sus redes: dos tienen otra salida, y una solo llega a lo que está en su mismo nodo:

```text
If it fails: 3 machines lose cams and office. 2 have another way out. 1 reaches only what is on the same node. Nobody is left without network.
```

Dos de ellas tienen otro camino porque tienen una segunda tarjeta, con NAT, que sale por otra tarjeta del nodo.

### 3. Quita un cable

Quitamos el cable de `ox1`. Todas las máquinas siguieron funcionando, y ese es el peligro: nadie se da cuenta. El mapa lo dijo en la tarjeta, en su nodo y en la cuenta de arriba. No tiene enlace, así que el grupo tiene una tarjeta menos:

```text
It has no link, so the group main has one card less: look at its cable
```

![La tarjeta ox1 en rojo con su texto, y el resto funcionando](../img/46-cable.png)

Y la respuesta para `ox2` ya no era la misma. Ahora era la única, así que si fallaba, tres máquinas perderían sus redes. La quitamos también, y así fue: ni `web` ni `recorder` llegaban al otro lado, y NAT siguió.

### 4. Pregunta si dos se ven

1. Pulsa **Do these two see each other?** (¿se ven estas dos?).
2. Escribe en **From** (desde) y en **To** (hasta) una máquina o una dirección, y en **On** (en) para qué, como `tcp/443` o `icmp`.
3. Pulsa **Check** (comprobar).

![De una dirección a la máquina web, la red office lo para, con su motivo](../img/46-see.png)

Dibuja por qué red va, y dice qué regla lo deja pasar o dónde se para. No se envía nada a las máquinas. Es la misma respuesta que **Why does this not arrive?** (¿por qué no llega esto?) en [el cortafuegos](43-firewall.md).

## Lleva una máquina a otra red

1. Pulsa la máquina, y luego **Move a card…** (mover una tarjeta).
2. Elige la tarjeta y la red, y pulsa **Go on** (seguir).
3. Se abren los ajustes de la máquina, con el cambio escrito y encima lo que significa: qué dirección pierde, qué reglas la nombran, a quién se corta y cuándo.
4. Léelo. Escribe la dirección nueva si necesita una fija, y pulsa **Save** (guardar).

![Encima de la tarjeta, cuatro líneas dicen qué pasa con su dirección, sus reglas, a quién se corta y cuándo](../img/46-move.png)

Con un ratón también puedes soltar la máquina sobre la red. Abre los mismos ajustes. Soltarla no cambia nada por sí solo.

## Con muchas máquinas

- **Busca** por nombre, dirección, red, tarjeta o nodo. Intro va derecho al camino de lo primero.
- **Filtra** por nodo, VLAN o etiqueta, o **Only with faults** (solo con fallos).
- Un grupo cerrado dice los fallos que tiene dentro. Pulsa el texto del fallo para ir a su sitio.
- En una red con muchas máquinas se ven las que tienen un fallo, y las demás se cuentan. **Together by node** (juntas por nodo) puede ser también por etiqueta o por red. Pulsa un grupo para abrirlo.
- La dirección del navegador es la de lo que estás mirando. Envíasela a un compañero, que verá lo mismo si sus permisos le dejan.

## Todos los botones

| Qué | Qué hace |
|---|---|
| **See as a list** (ver como lista) | Lo mismo, una cosa debajo de otra. Un teléfono lo enseña así desde el principio, y un lector de pantalla lee los dos |
| **Only with faults** (solo con fallos) | Deja solo lo que falla y por dónde pasa |
| **Who speaks with whom** (quién habla con quién) | En un camino: qué máquinas hablan ahora, en qué y cuánto. Está apagado al principio, y solo cuenta mientras está encendido |
| **Save as SVG** (guardar como SVG) | El dibujo como se ve, en el menú de los tres puntos. Lleva los nombres que ves: piensa a quién se lo envías |
| **Print…** (imprimir) | Lo mismo en papel |
| **In the list** (en la lista) | Va a la lista de siempre, donde se cambian las redes |

Desde una máquina, su menú tiene **Show in the map** (ver en el mapa).

Con el teclado, el tabulador pasa por las piezas, las flechas van a la de al lado, e Intro la abre.

## Lo que no sabe

- Si el switch o el router tienen un segundo camino. Para el mapa, el mundo acaba en el cable.
- Si dos nodos con una red del mismo nombre y VLAN están unidos por el switch. Los dibuja como una.
- Por qué tarjeta sale NAT, si has escrito rutas propias. Toma la tarjeta de la ruta por defecto.

## Quién lo ve

Cada persona ve lo mismo que en las listas. Quien solo tiene una máquina ve esa máquina y los nombres de las redes que puede usar. No ve las tarjetas del nodo, ni otras máquinas, ni cuántas hay.

## Lo que sale mal

| Mensaje | Qué significa | Qué hacer |
|---|---|---|
| It has no link: look at its cable | La tarjeta no oye al switch | El cable, los dos extremos, y el puerto del switch |
| It has no link, so the group main has one card less: look at its cable | Las otras siguen. El próximo fallo es el último | Lo mismo, hoy |
| The switch does not answer to LACP, so only one card works: set those ports as one group on the switch | El grupo pide LACP, y nadie contesta | Prepara los puertos del switch |
| It does not answer through the tunnel | Dos nodos no se oyen para una [red entre nodos](42-networks-between-nodes.md) | La red entre ellos, y el puerto UDP 14790 |
| It runs, and its card on office is not connected to the network | La máquina está encendida, y su tarjeta está suelta | Apágala y arráncala |
| The network module is not running: machines on its networks keep their traffic, and cannot start | El servicio de redes de ese nodo está parado | `sudo systemctl start oxhive-net` en ese nodo, y mira por qué se paró |
| This node does not say it yet: it has an earlier version | Ese nodo no tiene mapa | [Actualízalo](71-updates.md) |

## Pruébalo

**1.** Tu nodo tiene dos tarjetas en un grupo, y el mapa dice de una de ellas que nadie se queda sin red. ¿Puedes quitar su cable?

<details><summary>Respuesta</summary>

Sí. La otra sigue. Mira antes esa otra: si tuviera un fallo, el texto sería otro, porque el mapa cuenta con las cosas como están ahora.

</details>

**2.** Una máquina dice "It reaches only what is on its node without the group main" (sin el grupo main solo llega a lo que está en su nodo). ¿Se queda sin red?

<details><summary>Respuesta</summary>

No del todo. Sigue hablando con las máquinas de su red que están en el mismo nodo, porque ese switch está dentro del nodo. No llega al router ni a nada de fuera.

</details>

## Para saber más

- [Cómo está hecho, y qué contesta a un programa](../../NETWORK-MAP.md).
- [El cortafuegos](43-firewall.md), que decide quién puede llegar a quién.
- [Encontrar un fallo](80-find-a-fault.md), cuando lo que falla no es la red.
