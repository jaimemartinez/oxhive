<!-- made from 7bb17db6, text a7e771dade06 -->
# Las ideas

[English](../00-ideas.md)

Al final de este capítulo sabrás qué significan las palabras de la página: máquina, contenedor, nodo, red, instantánea, copia de seguridad y clúster. No
necesitas saber nada antes, ni tener Oxhive instalado.

## Un ordenador que hace el trabajo de varios

Un servidor es un ordenador que trabaja para otros: guarda la web de una tienda, el correo de una oficina, las fotografías de una familia. La manera prudente de
tener tres de esos trabajos es tener tres ordenadores, para que un fallo en uno no estropee los demás. También es un derroche, porque cada uno está casi sin
hacer nada la mayor parte del tiempo.

Una **máquina virtual** es un ordenador hecho por un programa. Tiene procesador, memoria, un disco y una pantalla, y el sistema que instalas dentro cree que son
reales. En esta guía es solo una **máquina**. En un ordenador real caben varias, cada una separada del resto.

![Tres ordenadores casi sin uso pasan a ser tres máquinas en un nodo, y lo que estaba libre queda junto](img/00-one-for-each.svg)

El ordenador real es un **nodo**. El programa que hace posibles las máquinas es un **hipervisor**. En Oxhive es KVM, que ya está dentro del Linux del nodo,
junto con QEMU, que hace las piezas de cada máquina. Oxhive es lo que los rodea: la página donde creas las máquinas, sus discos, sus redes, sus copias y quién
puede tocarlas.

## Una máquina

![Dos máquinas con un sistema propio y un contenedor que usa el del nodo, encima del hardware](img/00-node.svg)

Una máquina tiene un sistema entero y propio, desde el primer programa que la arranca. Por eso un nodo puede tener máquinas Linux y Windows una al lado de otra.
Lo que pasa dentro de una, incluso un sistema que falla o al que atacan, se queda dentro.

Vista desde el nodo, una máquina son dos cosas que se guardan: sus **ajustes** (cuántos procesadores, cuánta memoria, qué tarjetas) y su **disco**, con todos
sus datos.

![Apagada, una máquina son sus ajustes y su disco. Encendida, un programa usa procesador y memoria, y escribe en el disco](img/00-off-and-on.svg)

De ahí salen algunas consecuencias, que explican buena parte de la página:

- Una máquina apagada solo cuesta el espacio de su disco.
- Copiar una máquina es copiar su disco y sus ajustes. Por eso diez máquinas iguales llevan minutos, y no días.
- Mover una máquina a otro nodo es llevar allí sus ajustes, y lo que hay en su memoria si está en marcha. Su disco también va, a no ser que los dos nodos ya
  puedan verlo.
- Cambiar un ajuste no es abrir un ordenador con un destornillador. Muchos cambian [en marcha](12-change-while-running.md).

La memoria es lo que limita cuántas máquinas caben. Un procesador se puede repartir entre muchas, porque casi nunca lo necesitan a la vez. La memoria que usa
una máquina no está libre para las demás.

## Un contenedor

Un **contenedor** no tiene un sistema propio. Es un grupo de programas, con sus archivos, que el Linux del nodo mantiene separado de todo lo demás. Arranca
antes y ocupa menos, porque no hay un segundo sistema que arrancar. A cambio, solo ejecuta programas para Linux, y la pared que lo rodea es más fina: todos los
contenedores de un nodo confían en el mismo Linux.

| | Máquina | Contenedor |
|---|---|---|
| Sistema de dentro | Cualquiera: Linux, Windows, BSD | Solo los programas de un Linux |
| Lo que comparte con el nodo | El hardware | El hardware y el Linux |
| Se mueve a otro nodo en marcha | Sí | No |
| Va bien para | Un Windows, un sistema que no preparaste tú, lo que usan desconocidos | Una aplicación que se publica como imagen, muchos servicios pequeños de Linux |

No tienes que elegir uno para todo. [Un contenedor o una máquina](19-container-or-machine.md) ayuda en cada caso.

## Una red

Una máquina tiene tarjetas de red, como un ordenador real. La pregunta es qué hay al otro extremo del cable.

![Una máquina con NAT solo sale hacia fuera. Dos en una red se ven entre sí, y otros pueden llegar a ellas](img/00-networks.svg)

**NAT** es como se conecta una máquina nueva si no cambias nada. Puede llegar a Internet, y nadie puede empezar una conversación con ella. Va bien para instalar
y para probar. Si necesitas entrar, publicas un puerto, y entonces el propio nodo puede llegar a ese puerto.

Una **red** une máquinas como si estuvieran enchufadas a la misma caja. Tienen direcciones en ella, se ven entre sí, y tú decides si sale al resto de tus
ordenadores. Una web y su base de datos van en una.

La parte [Redes](40-network-ideas.md) empieza por qué es una dirección.

## Una instantánea no es una copia de seguridad

Esta es la diferencia que hace que la gente pierda sus datos.

Una **instantánea** recuerda cómo estaba el disco de una máquina en un instante. Se hace rápido y ocupa poco, porque solo guarda lo que cambia después. Esa es
también su debilidad: está en la misma unidad, y la necesita.

Una **copia de seguridad** es una copia entera, guardada en otro sitio, que se puede leer sin el original. Tarda más. Una **segunda copia** es esa misma copia
de seguridad otra vez, en otro lugar.

![Una instantánea se pierde con su unidad, una copia en otra unidad con el nodo, y una copia en otro lugar se conserva](img/00-where-copies-are.svg)

Haz una instantánea antes de cambiar algo, y bórrala cuando todo haya ido bien. Copias de seguridad, tenlas siempre.

![Dos preguntas que llevan a una instantánea, a una copia en otra unidad, o a una copia que además está en otro lugar](img/00-snapshot-or-backup.svg)

> **Cuidado.** Hasta que elijas otro lugar, Oxhive guarda sus copias de seguridad en la misma unidad que las máquinas. Te ayudan si borras algo, y no si la
> unidad se rompe. [Copias de seguridad](30-backups.md) dice cómo cambiarlo.

## Varios nodos

Con un nodo, lo que el nodo no puede hacer no se hace. Si se apaga para añadirle memoria, sus máquinas están apagadas mientras tanto.

Dos nodos se pueden **emparejar**: se conocen y confían el uno en el otro. Entonces una máquina se puede mover de uno a otro en marcha, y una sola página puede
mostrar los dos.

Tres o más, o dos con un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto), pueden formar un **clúster**: un grupo que se pone de acuerdo en quién hace qué, incluso cuando falta uno de ellos.

![Tres nodos que se ponen de acuerdo, comparten un almacenamiento y dejan que una máquina se mueva de uno a otro en marcha](img/00-cluster.svg)

Un clúster hace posible la **alta disponibilidad**: si se pierde un nodo, otro arranca sus máquinas. Tarda unos segundos, y por una buena razón. Cuando un nodo
deja de responder, los demás no pueden ver si está muerto o solo incomunicado. Si todavía estuviera ejecutando la máquina y otro la arrancara también, los dos
escribirían en el mismo disco y lo destruirían.

Por eso un nodo incomunicado termina primero su propia máquina, y los demás esperan hasta que ese tiempo haya pasado con seguridad.

![Un nodo pierde la red, termina su máquina entre los segundos 17 y 20, y otro puede arrancarla desde el segundo 22](img/00-node-lost.svg)

¿Y por qué tres, y no dos? Porque con dos, cuando dejan de oírse, ninguno sabe cuál es el incomunicado. Con tres, los dos que todavía se oyen son la mayoría.
[Alta disponibilidad](62-high-availability.md) lo cuenta segundo a segundo.

La alta disponibilidad no sustituye a las copias de seguridad. Si alguien borra un archivo, se borra en todos los nodos a la vez.

## Las palabras, juntas

| Palabra | Qué es |
|---|---|
| Nodo | Un ordenador real con Oxhive |
| Máquina | Un ordenador hecho por un programa, con un sistema propio |
| Contenedor | Programas mantenidos aparte, que usan el Linux del nodo |
| Hipervisor | El programa que hace posibles las máquinas: aquí, KVM con QEMU |
| Disco | Donde una máquina guarda sus datos. Para el nodo es un archivo o un volumen |
| Unidad | La pieza real donde el nodo guarda las cosas |
| NAT | Una conexión que sale, y no deja entrar a nadie |
| Red | Lo que une las máquinas entre sí, y con el resto |
| Instantánea | Cómo estaba un disco en un instante, en la misma unidad |
| Copia de seguridad | Una copia entera que no necesita el original |
| Segunda copia | Esa copia de seguridad, en otro lugar |
| Nodos emparejados | Dos que confían el uno en el otro |
| Clúster | Tres o más que se ponen de acuerdo en quién hace qué, o dos y un tercer voto |

Todas las palabras de la guía están en [91-words.md](91-words.md).

## Pruébalo

Piensa una respuesta antes de abrir cada una.

**1.** Tienes un ordenador con 16 GiB de memoria. Quieres un Windows con 8 GiB, un Linux con 4 y otro con 4. ¿Caben a la vez?

<details><summary>Respuesta</summary>

No. El Linux del nodo y Oxhive también necesitan memoria, y las tres máquinas ocupan los 16 enteros. Da menos a una, o ten solo dos en marcha. La tercera puede
existir, apagada, y ocupar solo su disco.

</details>

**2.** Antes de actualizar el sistema de una máquina haces una instantánea. La actualización sale mal. Al día siguiente falla la unidad. ¿Qué podía hacer la
instantánea en cada caso?

<details><summary>Respuesta</summary>

Después de la actualización, te devuelve atrás en un momento. Después del fallo, nada: estaba en la misma unidad. Solo ayuda una copia de seguridad en otra.

</details>

**3.** Una tienda tiene dos nodos y quiere que sus máquinas arranquen solas en el otro si uno falla. ¿Qué falta?

<details><summary>Respuesta</summary>

Un tercer voto. Con dos, cuando dejan de oírse, ninguno tiene mayoría, y arrancar la máquina podría destruir su disco. El tercero puede ser la unidad que comparten los dos, un [testigo](62-high-availability.md#con-dos-nodos-un-tercer-voto), o un nodo, que puede ser pequeño: está ahí
para votar. Además, los discos tienen que estar donde el otro nodo pueda verlos.

</details>

## Para saber más

- [Instalarlo](01-install.md) es el capítulo siguiente.
- [Contenedores](../../CONTAINERS.md), [instantáneas](../../SNAPSHOTS.md), [protección de los datos](../../PROTECTION.md) y [alta disponibilidad](../../HA.md):
  cómo está hecho cada uno y qué se probó. En inglés.
