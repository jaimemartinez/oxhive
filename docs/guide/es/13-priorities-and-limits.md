<!-- made from 36487cd3, text 3f2823c494a0 -->
# Prioridades, garantías y límites

[English](../13-priorities-and-limits.md)

Al final de este capítulo podrás decidir qué máquina va primero cuando el nodo no tiene bastante para todas, prometer a una lo que necesita, y poner un límite a la que toma demasiado.
Antes, lee [Máquinas](10-machines.md).

Quién va primero, un límite de procesador, el techo de memoria y qué máquina se termina primero se probaron con Ubuntu 24.04 en un servidor virtual. Lo demás viene del programa y de su
documento [Lo que recibe cada máquina de su nodo](../../RESOURCES.md), en inglés, que tiene las cifras que se midieron, y dónde.

## Dos preguntas distintas

Un nodo presta su procesador y su memoria a sus máquinas. Mientras hay bastante, nadie tiene que decidir nada, y casi todos los nodos viven así. Hay dos momentos en los que alguien tiene que decidir:

- **Todas quieren el procesador a la vez.** No se termina ninguna. Cada una va más lenta, y la pregunta es cuánto más lenta.
- **No queda memoria.** La memoria no se puede compartir por turnos como el procesador. El sistema del nodo termina un programa para poder seguir, y la pregunta es cuál.

Respondes a las dos con una sola palabra para cada máquina, su **Importance** (importancia):

| Importancia | Procesador, por cada núcleo | Si el nodo se queda sin memoria | Para qué |
|---|---|---|---|
| **Critical** (crítica) | 4 veces lo de una máquina normal | La última que se termina | La base de datos que necesitan las demás |
| **Normal** | | | Todo, si no decides nada |
| **Background** (en segundo plano) | Una cuarta parte de una máquina normal | La primera que se termina | Informes, pruebas, copias |

![Si piden las tres, la máquina crítica recibe la mayor parte del nodo. Si solo pide la de segundo plano, lo recibe todo](img/13-share.svg)

El dibujo es de un nodo con 4 núcleos y tres máquinas con 4 núcleos cada una. Mira la segunda línea: la importancia no le quita nada a nadie mientras hay bastante. Una máquina en segundo plano que está sola usa el nodo entero.

Oxhive se guarda una décima parte del procesador, porque la página y la [alta disponibilidad](62-high-availability.md) dependen de ella. Mientras arrancan máquinas se guarda la cuarta parte, para que puedan arrancar muchas a la vez. No quita nada de lo que está garantizado. Lo que no usa es para las máquinas.

> **Cuidado.** Si todo es crítico, nada lo es. Tres máquinas críticas se reparten el nodo igual que tres normales. Guarda la palabra para una o dos.

## Un caso real: los informes frenan la tienda

El nodo de Ana tiene tres máquinas: `db`, la base de datos; `shop`, que la usa; y `reports`, que suma las ventas cada noche. Ahora los informes duran hasta las diez de la mañana, y los primeros clientes esperan.

1. Abre la página de `db`. En el panel **Priority, guarantees and limits** (prioridad, garantías y límites), pulsa **Change…** (cambiar).
2. En **Importance**, elige **Critical**. El diálogo dice en una frase lo que significa. Pulsa **Save** (guardar).
3. Haz lo mismo en `reports` con **Background**.

Cuenta enseguida. No hay que reiniciar ninguna máquina, y nadie nota nada dentro, salvo la velocidad.

Ahora el panel de `shop` dice lo que Ana quiere saber:

| Línea del panel | Qué dice |
|---|---|
| **Importance** | La palabra que elegiste |
| **Processor** (procesador) | `At least 0.7 cores` (al menos 0.7 núcleos), *if every machine wants all it can use* (si todas las máquinas quieren todo lo que pueden usar) |
| **Guaranteed** (garantizado) | Lo que le prometiste, y si se cumple: **Kept**. Solo con una [garantía](#una-garantía) |
| **Limit of processor** (límite de procesador) | `None` (ninguno), o el que pusiste |
| **Waiting for the processor** (esperando al procesador) | Durante qué parte de los últimos segundos quiso el procesador y no lo tuvo |
| **At its limit** (en su límite) | Durante qué parte de los últimos segundos la frenó su propio límite. Solo con un límite |
| **Limit of its disks** (límite de sus discos), **Limit of each card** (límite de cada tarjeta) | Los que pusiste. Solo con un [límite](#un-límite-para-sus-discos-y-su-red) |
| **Memory with its process** (memoria con su proceso) | `At most …` (como mucho …): si lo pasa, [solo se termina esta máquina](#una-máquina-que-toma-demasiada-memoria) |
| **Not limited** (sin limitar) | Lo que no se pudo aplicar en este nodo, y por qué. Si no aparece, cuenta todo |

**Processor** es el peor caso: todas las máquinas pidiéndolo todo a la vez. Lo normal es que reciba más. Tampoco es una promesa: si mañana arrancas otra máquina, la cifra baja. Para una promesa está la garantía.

**Waiting for the processor** es la línea que hay que mirar cuando alguien dice que una máquina va lenta. Si está cerca de cero, la causa no es el procesador del nodo, y más importancia no cambiará nada. Mira entonces los [discos y la red](80-find-a-fault.md).

## Cuenta por cada núcleo

Una máquina con 8 núcleos recibe 4 veces lo que recibe una con 2, con la misma importancia. Es como si cada núcleo fuera una persona en una cola: una máquina más grande manda a más personas.

Así que más núcleos también es más prioridad. Para frenar una máquina que tiene demasiados, quítale núcleos, o ponla en **Background**.

## Una garantía

La importancia dice quién va primero. Una garantía dice cuánto, y el nodo la cumple hagan lo que hagan las demás. En el mismo diálogo:

- **Always at least** (siempre al menos): tantos núcleos del nodo. Lo que la máquina no usa es para las demás mientras tanto.
- **Memory that is always its own** (memoria que siempre es suya): tantos MiB. Cuando al nodo le falta, pide a sus máquinas la memoria que tienen libre. Esta parte no se pide nunca.

Un nodo solo promete lo que puede cumplir:

<!-- pending: when each machine counts with what QEMU needs besides its own memory: the row of the memory, the 15 GiB below and the exercise. Together with chapter 82 -->
| | Lo que puede prometer un nodo | Lo que cuenta contra ello |
|---|---|---|
| Procesador | El 90% de sus núcleos. El resto es para Oxhive | Lo que garantizaste a las máquinas que están en marcha |
| Memoria | Toda menos una dieciseisava parte, que nunca es menos de 256 MiB ni más de 4 GiB | Toda la memoria de las máquinas y los contenedores en marcha, garantizada o no |

Así, un nodo con 4 núcleos y 16 GiB puede prometer 3.6 núcleos y 15 GiB. Si Ana garantiza 2 núcleos a `db`, quedan 1.6 para prometer a otras.

Mira la segunda fila. Mientras una máquina tenga memoria garantizada, el nodo no da más memoria de la que tiene, a ninguna máquina. Una máquina sin ninguna garantía también se rechaza, si no hay memoria para todas.

Una máquina apagada no cuenta nada. Si alguien pide más de lo que hay, al escribirlo, al arrancar la máquina o al moverla en marcha, Oxhive dice que no y da las cifras. Si la arranca la [alta disponibilidad](62-high-availability.md), o arranca el nodo y no hay nadie mirando, funciona de todos modos: mejor una máquina sin su garantía que ninguna. Entonces su página dice **Not kept now** (ahora no se cumple), y por qué.

En un nodo lleno tarda más o menos un minuto en tener todo el procesador que garantizaste.

La garantía es para la máquina entera. El trabajo de sus discos y de su red también se paga con ella, así que a una base de datos que lee mucho le queda menos para sus propios programas: dale un poco más de
lo que necesitan sus programas. Con 1 núcleo garantizado y todos los demás ocupados, los programas de una máquina que solo calculaba tuvieron casi el núcleo entero. Los de una que además leía entre 1160 y 1660
veces por segundo tuvieron entre 0.73 y 0.89 ([medidas](../../RESOURCES.md)).

> **Cuidado.** Garantiza aquello sin lo que la máquina no puede trabajar, y no lo que tiene. Si garantizas todo a todas, la siguiente máquina no arranca.

## Un límite

Una prioridad solo cuenta cuando no hay bastante. Un **límite** cuenta siempre: con **Never more than** (nunca más de) 0.5 núcleos, una máquina usa medio núcleo aunque el resto del nodo esté dormido.

Es para pocos casos: una máquina que alquilas a alguien, un programa que calienta el nodo para nada, o probar cómo se comporta algo en un ordenador pequeño. En cualquier otro caso usa la importancia, que no desperdicia nada.

> **Cuidado.** Los límites se olvidan. Una máquina va lenta durante meses y nadie recuerda por qué. Antes de buscar la causa de una máquina lenta, mira la línea **At its limit**.

El trabajo que hace el nodo para los discos y la pantalla de la máquina también cuenta. Con un límite muy bajo, sus discos también van más lentos.

## Un límite para sus discos y su red

Una máquina que copia archivos toda la noche puede hacer lentas a las demás sin usar el procesador. El diálogo tiene tres campos para eso:

- **Its disks, never more than** (sus discos, nunca más de): MiB por segundo, leyendo y escribiendo, todos sus discos juntos.
- **Operations of its disks** (operaciones de sus discos): cuántas lecturas y escrituras por segundo, todos sus discos juntos. Es el que sirve para muchos trozos pequeños, como en una base de datos.
- **Each network card, never more than** (cada tarjeta de red, nunca más de): Mbit por segundo enviando, y otros tantos recibiendo. Después de una pausa, lo que cabe en un segundo sale de golpe.

Cuentan enseguida, y la máquina sigue en marcha. El límite de la red es solo para tarjetas en las [redes del nodo](41-networks-of-a-node.md): con una en NAT o en un puente no cuenta, y la página lo dice.

La importancia no cuenta para los discos. Ahí una máquina crítica no va primero. Si una molesta a las demás, pon un límite a esa.

## Con números

Si no te bastan tres palabras, abre **With a number instead** (con un número en su lugar) en el diálogo y escribe una **Share of the processor** (parte del procesador). Es por cada núcleo, y 100 es una máquina normal. **Critical** es 400 y **Background** es 25. Con 200, una máquina recibe el doble que una normal.

El número solo cambia el procesador. Cuál se termina primero cuando no hay memoria sigue dependiendo de la importancia.

## Una máquina que toma demasiada memoria

![Las máquinas en segundo plano se terminan primero y las críticas al final. Si una toma mucha más memoria de la que tiene, solo se termina esa](img/13-memory.svg)

Tú das memoria a una máquina, y QEMU, el programa que la hace funcionar, necesita algo más alrededor. El proceso de cada máquina tiene un techo: su memoria, una dieciseisava parte más, y 1 GiB. Para una máquina de 4 GiB, son 5.25 GiB. En un nodo sin KVM es 1 GiB más.

Una máquina sana nunca llega ahí. La que llega tiene un fallo, o alguien se ha hecho con su control. El sistema termina esa y no toca las demás. No tienes que configurar nada, y no lo puedes desactivar.

Esto no es la memoria de dentro de la máquina. Si los programas de dentro la usan toda, se ocupa el sistema de dentro, y el nodo no ve nada raro.

## Qué puede ir mal

**The node ran out of memory and the system stopped this machine.** (El nodo se quedó sin memoria y el sistema paró esta máquina.) Diste a las máquinas más memoria de la que tiene el nodo, y la usaron. Vuelve a arrancarla cuando haya sitio, da menos memoria a alguna máquina, o mueve una a [otro nodo](61-moving-machines.md). Si se terminó la que no debía, mira su importancia.

**Its process took much more memory than the machine has, so the system ended it. The others were not touched. Its log may say more.** (Su proceso tomó mucha más memoria de la que tiene la máquina, así que el sistema la terminó. Las demás no se tocaron. Puede que su registro diga más.) Llegó a su techo. Mira su registro en la página. Si vuelve a pasar, actualiza el nodo: es un fallo de un programa y no de tus ajustes.

**Its memory: it was already running when its limits came, so they count from its next start.** (Su memoria: ya estaba en marcha cuando llegaron sus límites, así que cuentan desde su próximo arranque.) Está en **Not limited**. Su procesador ya cuenta. Reiníciala desde la página cuando puedas.

**Its processor and memory: …** (Su procesador y su memoria: …) en **Not limited**. El nodo no puede repartir. Necesita systemd 254 o posterior, grupos de control (control groups) de la versión 2, y que Oxhive haya arrancado como un servicio. Un nodo instalado desde la imagen los tiene, así que alguien cambió algo. Las máquinas funcionan de todos modos, sin reparto, límites ni techo.

**The share of the processor goes from 1 to 10000, and 100 is a normal machine** (la parte del procesador va de 1 a 10000, y 100 es una máquina normal), y **The limit of processor goes from 10 to 12800, and 100 is one core.** (El límite de procesador va de 10 a 12800, y 100 es un núcleo.) Las ves desde un programa que usa la API. Ahí, los límites van en centésimas de núcleo.

**This node could not keep what it guarantees: …** (Este nodo no podría cumplir lo que garantiza: …) Lo que sigue dice cuánto falta y a quién está prometido. Quita algo de la garantía de otra máquina, pide menos, o usa otro nodo. Quien no puede ver el nodo entero lee **What this node has guaranteed to its machines leaves no place for this one now** (lo que este nodo ha garantizado a sus máquinas no deja sitio ahora para esta), sin las cifras.

**It cannot be guaranteed more processor than its limit.** (No se le puede garantizar más procesador que su límite.) Escribiste los dos, y uno dice lo contrario que el otro. La garantía tampoco puede ser mayor que los núcleos de la máquina, ni mayor que su memoria.

**Leave a guarantee empty rather than 0.** (Deja una garantía vacía en lugar de 0.) Un campo vacío es ninguna garantía.

**No se puede pulsar Change.** Lo que gana una máquina lo pierden las demás, así que no basta con ser administrador de una máquina. Hace falta el permiso *Decide what each machine gets of the node* (decidir qué recibe cada máquina del nodo), sobre todo el nodo. Mira [Personas y roles](50-people-and-roles.md).

## Lo que no hace

- **Turnos para el disco.** Hay límites para él, pero ahí la importancia no cuenta.
- Los **contenedores** tienen límites propios, y no cuentan en *at least* (al menos). Están en [Contenedores](18-containers.md).
- **Otros programas del nodo.** Lo que alguien ejecuta a mano en él también toma su parte, incluso de lo que garantizaste.

## Pruébalo

**1.** Un nodo tiene 4 núcleos. Dos máquinas con 4 núcleos cada una, las dos **Normal**, trabajan todo lo que pueden. ¿Cuánto recibe cada una? ¿Y si pones las dos en **Critical**?

<details><summary>Respuesta</summary>

Oxhive se guarda hasta una décima parte, así que al menos 1.8 núcleos cada una. Si las dos son críticas, lo mismo: la importancia solo compara.

</details>

**2.** Da a una máquina Linux un límite de 0.5 núcleos, y ejecuta `sha256sum /dev/zero` dentro. Mira **Limit of processor** y **At its limit**. Después quita el límite sin parar el programa.

<details><summary>Respuesta</summary>

**At its limit** sube, aunque nadie más quiera el procesador. Cuando vacías el campo **Never more than** y guardas, desaparece en unos segundos y el programa va más deprisa. Páralo con Ctrl+C.

</details>

**3.** `shop` va lenta. Su panel dice que espera el 1% del tiempo y que no tiene límite. ¿La pones en **Critical**?

<details><summary>Respuesta</summary>

No. Ya tiene todo el procesador que pide. La causa está en otro lugar: su disco, su red, la memoria de dentro, o la base de datos a la que espera.

</details>

**4.** Un nodo tiene 4 núcleos. `db` tiene 2 núcleos garantizados y `shop` tiene 1, y las dos están en marcha. Quieres garantizar 1 núcleo a `reports`. ¿Qué pasa?

<details><summary>Respuesta</summary>

Se rechaza si `reports` está en marcha, y si no, cuando la arrancas. El nodo puede prometer 3.6 núcleos y ya hay 3 prometidos, así que faltan 0.4. Pide 0.6, o nada: sin garantía arranca, y toma lo que dejan las demás.

</details>

## Todos los ajustes

| Ajuste | Valores | Si no pones nada |
|---|---|---|
| **Importance** | **Critical**, **Normal**, **Background** | **Normal** |
| **Always at least** | Núcleos del nodo, hasta los de la máquina y hasta su límite | Sin garantía |
| **Memory that is always its own** | MiB, hasta la memoria de la máquina | Sin garantía |
| **Never more than** | De 0.1 a 128 núcleos del nodo | Sin límite |
| **Its disks, never more than** | De 1 a 1000000 MiB por segundo, todos juntos | Sin límite |
| **Operations of its disks** | De 50 a 10000000 por segundo, todos juntos | Sin límite |
| **Each network card, never more than** | De 1 a 100000 Mbit por segundo, en cada sentido | Sin límite |
| **Open connections of each card, at most** | De 100 a 4000000 | La octava parte de las que el nodo puede seguir: 32768 en casi todos |
| **Share of the processor** | De 1 a 10000, y 100 es una máquina normal | 400, 100 o 25, según su importancia |

Están en el panel **Priority, guarantees and limits**, y en **Edit…** (editar) de **Hardware**. En un programa son `resources` en los ajustes: `PUT /vms/{id}` con `importance`, `cpu_guaranteed`, `memory_guaranteed`, `cpu_limit`, `disk_limit`, `disk_operations`, `network_limit`, `connection_limit` y `cpu_share`. Para el procesador, ahí 100 es un núcleo. Lo que muestra el panel es `share` en `GET /vms/{id}`.

El nodo sigue las conexiones de todas sus máquinas en una sola tabla. Con su límite, una máquina que abre demasiadas deja sitio a las demás para las suyas. Cuando llega a él, las que están abiertas siguen y no empiezan otras nuevas. El panel dice cuántas se rechazaron, y hay una [alerta](70-every-day.md). Súbelo en una máquina que atiende a mucha gente a la vez.

Qué pasa con ellos:

| Cuando | |
|---|---|
| La máquina se mueve a otro nodo | Van con ella |
| Vuelve a una instantánea, o se restaura una copia de seguridad encima de ella | Se quedan como están ahora |
| Se mueve a un nodo que no puede cumplir su garantía | Una máquina en marcha se rechaza, con el motivo. Una apagada se mueve, y se mira cuando arranca |
| Se crea otra máquina a partir de ella, de su copia de seguridad o de su plantilla | Tiene los mismos. Si quien la crea no puede decidir esto, no recibe lo que la pone por delante de las demás |

[Prometheus](../../METRICS.md) también los recibe: `oxhive_vm_cpu_least_cores`, `oxhive_vm_cpu_waited_seconds_total`, `oxhive_vm_cpu_held_seconds_total`, `oxhive_vm_memory_ceiling_bytes`, `oxhive_vm_cpu_guaranteed_cores`, `oxhive_vm_memory_guaranteed_bytes` y `oxhive_vm_guarantee_kept`, que es 0 mientras algo no se cumple.

## Para saber más

- [Lo que recibe cada máquina de su nodo](../../RESOURCES.md): cómo se hace con los grupos de control de Linux, y por qué. En inglés.
- [Cambiarla en marcha](12-change-while-running.md): más procesadores y memoria para una máquina.
