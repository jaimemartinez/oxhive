<!-- made from 6a599938, text 73d98f0e76a4 -->
# Cómo diseñarlo

[English](../82-design.md)

Al final de este capítulo podrás decir cuántos nodos necesitas, cuánta memoria, qué unidades y qué red, antes de comprar nada. Hay tres ejemplos completos, con sus sumas, y tú pones tus cifras en su lugar. La prueba del segundo y del tercero, en servidores virtuales con una dieciseisava parte de esa memoria, no se ha hecho todavía.
Necesitas [Las ideas](00-ideas.md). [Alta disponibilidad](62-high-availability.md) y [Un plan de copias de seguridad](35-a-plan-of-backups.md) profundizan en dos de las decisiones.

> **Cuidado.** Oxhive está en una fase temprana: no lo uses todavía en producción. Pruébalo con lo que te puedas permitir perder, y con copias que hayas restaurado. Los diseños de este capítulo son para aprender a hacer las sumas. [Límites conocidos](../../LIMITS.md) (en inglés) dice qué no funciona o funciona de otra manera de la que esperarías. Léelo antes de comprar.

## Empieza por las personas

El tamaño del procesador va al final. Primero escribe, para cada cosa que usa la gente:

1. **¿Cuánto tiempo puede estar parada?** Un día, una hora, un minuto.
2. **¿Cuánto trabajo se puede perder?** El de un día, el de una hora, nada.
3. **¿Quién estará cuando falle?** Un clúster de tres nodos que no entiende nadie es peor que un nodo con buenas copias de seguridad.

Las respuestas de la cosa más exigente deciden la forma:

![Tres preguntas llevan a un nodo con copias, a dos nodos, a una unidad compartida con tres nodos o con dos y un tercer voto, o a un segundo sitio](img/82-which.svg)

| Forma | Si muere un nodo | Qué te pide |
|---|---|---|
| **Un nodo** | Parado hasta que lo reparas o restauras en otro ordenador | Copias en otra unidad y en otro lugar |
| **Dos nodos** | Arrancas a mano lo importante en el otro, desde su copia | Lo mismo, y que en cada uno quepa lo importante del otro |
| **Dos nodos, una unidad compartida y un tercer voto** | Como con tres nodos, si todo cabe en el que queda | Un clúster, una unidad de NFS 4 en la red, y la mitad de la memoria libre. El [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto) puede estar en esa unidad |
| **Tres nodos y una unidad compartida** | Las máquinas protegidas arrancan solas en otro, en [medio minuto a unos dos minutos](62-high-availability.md#cuánto-tarda) | Un clúster, una unidad en la red, y alguien que conozca las dos cosas |

Dos nodos con [alta disponibilidad](62-high-availability.md#por-qué-tres-nodos) y nada más no es una forma. Si se pierde uno, el otro no tiene mayoría, y para las máquinas que debería proteger.

> **Conviene saber.** Con una unidad compartida, ahora lo que no puede fallar es la unidad. Tres nodos no ayudan si es una sola caja vieja. Necesita su propia redundancia, su propia corriente, y necesita copias de seguridad **fuera de ella**.

## Memoria

La memoria es lo primero que se agota. Suma tres cosas: la de las máquinas encendidas, lo que se guarda el nodo, y lo que viene de otro nodo si falla uno:

```text
memory of the machines that are on
+ what the node keeps for itself: 4 GiB, or a sixteenth if that is more
+ what comes from another node, if one fails
```

- Da a cada máquina lo que necesita, y no lo que podría necesitar algún día. Es fácil [darle más](12-change-while-running.md) después.
- No prometas más memoria de la que hay. Cuando se agota de verdad, el nodo [termina una máquina](13-priorities-and-limits.md).
- Para *n* nodos que tienen que aguantar la pérdida de uno, todas las máquinas protegidas tienen que caber en *n* − 1. Con tres nodos, llena cada uno a dos tercios como mucho.

<!-- pending: when each machine counts with what QEMU needs besides its own memory: this paragraph, the --memory-mib and the 56 of 60 GiB of the third example, which may stop fitting, and the answer of exercise 3. Together with chapter 13 -->
Ni **What if** (y si) ni la alta disponibilidad descuentan lo que usa el sistema del nodo. Cuentan la memoria de las máquinas, y la comparan con la que tiene el nodo. En un clúster, tú dices cuánta es: da `--memory-mib` sin la parte del nodo, como en el tercer ejemplo.

## Procesador

Los núcleos se pueden compartir, porque casi todas las máquinas duermen casi todo el tiempo. **What if** y la alta disponibilidad cuentan **cuatro núcleos virtuales por cada uno real**. Para oficinas corrientes es un comienzo razonable. Para máquinas que calculan todo el día, cuenta uno por cada uno.

En un clúster, compra todos los nodos con procesadores del mismo fabricante: ninguna máquina en marcha pasa entre Intel y AMD. Pueden ser de años distintos, y entonces las máquinas tienen [lo mejor que tienen todos](10-machines.md#clase-de-procesador), así que uno mucho más viejo frena a los demás.

## Unidades

Lo que hace lentas a las máquinas casi nunca es el procesador. Es el tiempo que tarda la unidad en confirmar una escritura, y [Las ideas del almacenamiento](20-storage-ideas.md#es-lo-que-hace-lenta-a-una-máquina) dice cómo medirlo.

| Para | Elige |
|---|---|
| Las máquinas | SSD o NVMe, dos en espejo, que [hace el instalador](01-install.md#dos-unidades-como-espejo). Para bases de datos, las de servidor, con protección contra cortes de luz |
| El sistema del nodo | Puede ir en las mismas. En un clúster, no lo pongas en una lenta: ahí se escribe el acuerdo de los nodos, y tiene que guardarse en 0.4 segundos o menos |
| Las copias de seguridad | Otra unidad, siempre. Un disco duro sirve bien para esto |
| La segunda copia | Otro edificio, o un lugar alquilado |

Un espejo protege de una unidad que se rompe. No protege de un borrado, un virus o un incendio. De eso solo protegen las copias de seguridad.

Para el tamaño: lo que las máquinas tienen escrito hoy, lo que crecerá en tres años, y una quinta parte libre. El de las copias se calcula paso a paso en [Un plan de copias de seguridad](35-a-plan-of-backups.md#paso-4-cuánto-espacio).

## Red

| Lo que viaja | Cómo calcularlo |
|---|---|
| Lo que hace la gente con las máquinas | 1 Gbit/s basta para la mayoría de las oficinas |
| Los discos, si están en una unidad compartida | 10 Gbit/s. Por ahí pasa cada escritura de cada máquina, con el retraso del cable |
| Las máquinas que se mueven | Su memoria. Mira abajo |
| El acuerdo del clúster | Muy poco, pero no debe cortarse. Si puedes, un cable y un switch propios |

Esto es solo aritmética, y una red real no llega a ello. Es la memoria dividida por la velocidad:

| Memoria que se mueve | 1 Gbit/s | 10 Gbit/s | 25 Gbit/s |
|---|---|---|---|
| 8 GiB | 69 s | 7 s | 3 s |
| 40 GiB, un nodo entero | 344 s | 34 s | 14 s |

Y la corriente: un SAI que aguante 10 minutos da tiempo a que las máquinas se apaguen en orden, si algo le dice al nodo que lo haga. Conecta también el switch.

## Tres ejemplos

### La tienda de Ana: un nodo

Tres máquinas: `shop` con 8 GiB, `files` con 4 y `test` con 4. La tienda puede estar parada una hora, y puede perder 4 horas de trabajo. Las líneas son la memoria, los núcleos, las unidades y las copias de seguridad, y al final lo que hay que comprar:

```text
Memory:   8 + 4 + 4           = 16 GiB of machines
          + 4 for the node    = 20 GiB   -> buy 32
Cores:    4 + 2 + 2           = 8 virtual -> 4 real are enough
Drives:   260 GiB written     -> two SSD of 1 TB as a mirror
Backups:  594 GiB             -> a hard drive of 1 TB, and a copy in another street
```

Las cifras de las unidades son las de [Un plan de copias de seguridad](35-a-plan-of-backups.md#el-ejemplo). Con 32 GiB hay sitio para arrancar una copia restaurada de la tienda al lado de la otra, y así es como Ana prueba sus copias.

**Lo que no cubre.** Si se quema el nodo, la tienda está parada hasta que haya otro ordenador. Ana lo tiene escrito, y lo acepta.

### Un taller: dos nodos

Dos nodos iguales, `north` y `south`, con 64 GiB. Las máquinas importantes son `erp`, con 16 GiB, y `mail`, con 8. Hay otras siete, que pueden esperar un día. Esto es lo que tiene cada nodo, y lo que tendría si muriera el otro:

```text
north:    erp 16 + three others of 8     = 40 GiB
south:    mail 8 + four others of 8      = 40 GiB
If north dies: 40 + 16 (erp)             = 56 GiB in south
If south dies: 40 + 8 (mail)             = 48 GiB in north
Each node has 64 - 4 for itself          = 60 GiB
```

Cabe. Las copias de `north` van a una unidad que también ve `south`, y al revés, para que la [restauración](31-restore.md) empiece enseguida. Están [emparejados](60-several-nodes.md), y no en un clúster: los discos de las máquinas están en cada nodo, así que ninguna podría arrancar sola en el otro.

**Lo que no cubre.** Alguien tiene que estar allí y arrancar `erp` a mano. Lo que se escribió después de la última copia se pierde.

### Una empresa: tres nodos y una unidad compartida

Tres nodos con 64 GiB y 16 núcleos, y una unidad en la red. Ocho máquinas, todas protegidas:

| | north | south | east |
|---|---|---|---|
| | `db` 24, `files` 16 | `erp` 24, `web-1` 8, `names` 8 | `mail` 16, `web-2` 8, `watch` 8 |
| Memoria en uso | 40 GiB | 40 GiB | 32 GiB |

Al clúster le dices 60 GiB por cada nodo, y no 64, para que el nodo se quede con 4: `--memory-mib 61440`.

![La memoria de tres nodos, y a dónde va cada máquina de north si muere: db a east y files a south, los dos dentro de 60 GiB](img/82-one-fails.svg)

Todas juntas, y lo que hay en los dos nodos que quedan:

```text
Together:              112 GiB
Two nodes that remain: 2 x 60 = 120 GiB
```

La suma cabe. Pero las máquinas no son agua: cada una tiene que caber entera. Así que mira cada nodo por separado:

| Muere | Dónde caben sus máquinas | El más lleno |
|---|---|---|
| `north` | `db` en `east`, `files` en `south` | 56 de 60 GiB |
| `south` | `erp` en `east`, `web-1` y `names` en `north` | 56 de 60 GiB |
| `east` | `mail` en `north`, `web-2` y `watch` en `south` | 56 de 60 GiB |

No hay sitio para nada más. Una máquina más de 16 GiB funcionaría hoy sin una queja, y el día del fallo algo se quedaría apagado. Cuando haga falta, compra antes memoria.

**Lo que no cubre.** Dos nodos a la vez, y la unidad compartida. Las copias van a otro aparato, en otra sala. Si la empresa no puede estar un día sin su unidad, necesita [otro sitio](33-another-site.md).

## Pregunta a Oxhive

No tienes que hacer estas sumas dos veces. **Capacity** (capacidad), **What if** responde con las máquinas que tienes:

- **A node fails** (falla un nodo): a dónde iría cada máquina, y cuáles no cabrían.
- **I add machines** (añado máquinas): cuántos núcleos, cuánta memoria, cuánto disco.
- **I replace a node** (cambio un nodo): con otro procesador y otra memoria.
- **I move a machine** (muevo una máquina).

No cambia nada, y funciona entre [nodos emparejados](60-several-nodes.md) sin un clúster. En un clúster, **Availability** (disponibilidad) lo dice todo el tiempo, máquina por máquina, en la columna **If its node failed now** (si su nodo fallara ahora).

Pregúntale después de cada máquina nueva. Un diseño solo es correcto el día en que se hace.

**Capacity** mira los nodos cada diez minutos, y su página dice cuándo lo hizo: *As of* (a fecha de), con la hora. Una máquina que acabas de crear, o un nodo que acabas de emparejar, puede no contar hasta entonces. Un nodo que todavía no ha visto no está en las listas.

## Qué puede ir mal

| Error | Qué pasa | Mejor |
|---|---|---|
| Dos nodos con alta disponibilidad | La pérdida de uno lo para todo | Un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto), un tercer nodo, o dos sin clúster |
| Tres nodos al 90 % de su memoria | Muere uno, y una parte no arranca en ningún sitio | Dos tercios como mucho |
| Las copias en la unidad compartida de las máquinas | El mismo fallo se lleva las dos cosas | Otro aparato, y otro lugar |
| Comprar para cinco años | Dinero que duerme, y que no rejuvenece | Para dos o tres, con ranuras libres para memoria |
| Todo redundante menos el switch | Un enchufe lo para todo | Sigue el cable de cada cosa, y pregunta qué pasa si se corta |
| Nunca se ensayó un fallo | El primero es en el peor día | [Un día tranquilo](62-high-availability.md#6-pruébalo-un-día-tranquilo), dos veces al año |

## Pruébalo

**1.** Tres nodos con 128 GiB. ¿Cuánta memoria pueden tener entre todas las máquinas protegidas?

<details><summary>Respuesta</summary>

Una dieciseisava parte para el nodo son 8 GiB, así que quedan 120 en cada uno. Dos que quedan tienen 240 GiB, que son 80 en cada nodo de los tres. Y ninguna máquina puede ser tan grande que no quepa en el hueco que queda: mira cada nodo por separado.

</details>

**2.** En el tercer ejemplo, alguien pide una máquina de 8 GiB para pruebas. Cabe en `east`, que tiene 28 GiB libres. ¿La creas ahí?

<details><summary>Respuesta</summary>

No para tenerla siempre encendida. Juntas serían 120 de 120 GiB, pero ningún nodo tendría un hueco para la más grande. Si muere `north`, `db` necesita 24 GiB, y `east` y `south` tendrían 20 cada uno. No importa que la nueva no esté protegida: ocupa el sitio de todos modos. Compra antes memoria, o enciéndela solo
mientras se usa, y apágala después. **What if** lo responde antes de que la crees.

</details>

**3.** Toma tu nodo. Escribe lo que tiene cada máquina, añade la parte del nodo, y compáralo con lo que hay. Después pregunta lo mismo a **What if**.

<details><summary>Respuesta</summary>

Si la tuya es mayor que su respuesta, es la parte del nodo, que no cuenta. Créete la tuya.

</details>

## La hoja

Pregunta por lo más exigente y cuánto puede estar parado o perder, la forma, la memoria de las máquinas con la de cada nodo y la de un fallo, los núcleos virtuales y reales, lo escrito hoy y dentro de tres años, cuánto tarda en confirmarse una escritura, a dónde van las copias, y lo que no cubre:

```text
DESIGN OF ______________________   Date: __________

The most demanding thing:     ____________________
  Can be off:  __________     Can lose:  __________
Shape:                        1 node / 2 nodes / 3 and a shared drive
Memory of the machines:       ______ GiB
  + for each node:            ______ GiB
  + if one fails:             ______ GiB
Virtual cores / real cores:   ______ / ______
Written today / in 3 years:   ______ / ______ GiB
A flush takes:                ______ ms
Backups go to:                ____________________
Does not cover:               ____________________
```

## Para saber más

- [Capacidad](../../ADVICE.md): cómo prevé lo que se va a agotar. En inglés.
- [Alta disponibilidad](../../HA.md): qué tienen que dar los nodos y sus unidades. En inglés.
- [Límites conocidos](../../LIMITS.md). En inglés.
- El capítulo siguiente, [Cómo funciona por dentro](83-how-it-works.md).
