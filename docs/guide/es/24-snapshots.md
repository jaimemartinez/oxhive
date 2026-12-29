<!-- made from 43f570c5, text 40038b3abccb -->
# Instantáneas

[English](../24-snapshots.md)

Al final de este capítulo podrás probar algo arriesgado en una máquina y volver atrás en segundos, y hacer que ese camino de vuelta se cree solo cada
pocas horas. Necesitas una máquina con un disco: [La primera máquina](02-first-machine.md). Cómo se guarda un disco está en [Las ideas del
almacenamiento](20-storage-ideas.md).

## Qué es

Una instantánea recuerda cómo estaban todos los discos de una máquina en un instante.

![Una instantánea no ocupa nada al hacerla. Cuando un bloque cambia, guarda el antiguo. Al volver atrás se usa otra vez el antiguo](img/24-what-it-keeps.svg)

No copia nada. Cuando la haces, anota qué bloques tiene el disco. Desde ese momento, cuando la máquina cambia un bloque, el nuevo se escribe en otro lugar y
el antiguo se queda, porque la instantánea lo necesita. Por eso:

- Hacerla es rápido, por grande que sea el disco.
- Al principio no ocupa espacio. Crece con lo que la máquina cambia después, y sigue creciendo hasta que la borras.
- Volver atrás también es rápido. Y todo lo escrito desde entonces se pierde.

> **Cuidado.** Una instantánea no es una copia de seguridad. Está dentro del mismo archivo que el disco, en la misma unidad. Si la unidad se rompe, o se
> borra la máquina, desaparecen los dos. Ten también [copias de seguridad](30-backups.md).

Una instantánea normal solo tiene los discos. La memoria no está en ella: una máquina que vuelve atrás arranca como después de un corte de luz. Tampoco están sus
ajustes, como su memoria o sus tarjetas de red. Con UEFI y un TPM, los de la máquina también vuelven si la instantánea los tiene.

Si al hacerla marcas **With its memory, to return to it running** (con su memoria, para volver a ella en marcha), la memoria y los ajustes están en ella, y la
máquina vuelve en marcha: [Suspender, e instantáneas con memoria](25-suspend-and-memory.md). El resto de este capítulo trata de las normales.

## Antes de una actualización

Es para lo que mejor sirve una instantánea. La máquina es la tienda de [Copias de seguridad](30-backups.md#la-primera-a-mano), y estaba en marcha.

1. En la página de la máquina, en **Snapshots** (instantáneas), pulsa **Take…** (hacer). Ponle un nombre que entiendas dentro de una semana:
   `before-upgrade`, antes de actualizar. Puede tener letras, cifras, puntos, guiones y guiones bajos, hasta 40.
2. Está en la lista con su fecha. La máquina se detuvo una décima de segundo mientras se hacía.
3. Haz la actualización. En nuestra prueba hicimos algo peor: borramos la carpeta de las facturas.
4. Salió mal. Apaga la máquina.
5. En el menú de la instantánea, **Restore…** (restaurar). Tardó menos de un segundo.
6. Arráncala. Las facturas han vuelto, con los pedidos hasta el instante de la instantánea.

Si la actualización salió bien, borra la instantánea a los pocos días. Eso solo borra el camino de vuelta; los discos de hoy no cambian.

![Las instantáneas de una máquina, una hecha a mano y las demás automáticas. Está en marcha: el menú deja borrar una, y restaurar está en gris](../img/24-panel.png)

En la imagen, "Shut it down first" (apágala antes) es el motivo de que **Restore…** esté en gris.

Para volver atrás no tienes que usar la última. Puedes restaurar cualquiera, y las más nuevas siguen en la lista.

**Una instantánea de una máquina en marcha** es como una copia de seguridad de una máquina en marcha. Con el [agente invitado](10-machines.md), su sistema
escribe antes lo que tiene pendiente. Sin él, la página dice **Consistent as after a power cut** (coherente como después de un corte de luz). Para una base
de datos, lo más seguro sigue siendo apagar la máquina antes de hacerla.

## Que se hagan solas

Una regla las hace por ti, para los errores que nadie anunció.

1. En **Backups** (copias de seguridad), en **Automatic snapshots** (instantáneas automáticas), pulsa **Change…** (cambiar).
2. **Make one** (hacer una) dice cada cuánto: cada hora, cada 4 horas, cada 12, cada día o cada semana.
3. Los cinco números dicen cuáles se quedan. Son los de las copias de seguridad, y [funcionan igual](30-backups.md#cuáles-se-quedan).
4. Debajo, la página dice qué se borraría ahora y qué habrá con el tiempo. Con una cada 4 horas, las 6 más nuevas y una al día durante 7 días, dice que
   cada máquina tendrá 11.
5. **Save** (guardar). Cada máquina en marcha recibe la primera en menos de un minuto.

![El diálogo de las instantáneas automáticas, con una cada 4 horas. Debajo, que cada máquina tendrá 11 con el tiempo, y cuáles](../img/24-rule.png)

Los campos del diálogo están en la tabla del final, con su significado. Junto a cada instantánea de la lista está el motivo por el que
se queda: "one of the newest" (una de las más nuevas) o "last of its day" (la última de su día).

Qué hace y qué no hace:

- Una máquina apagada no recibe ninguna, porque nada cambia en ella. Si le tocaba mientras estaba apagada, recibe una en el minuto siguiente a arrancar.
- Nunca borra las que hiciste a mano.
- Si las últimas copias de seguridad de una máquina [parecen un ataque](34-after-an-attack.md), no borra ninguna hasta que una persona lo mire.
- Una máquina puede tener una regla propia: **Change…** en su panel **Snapshots**.
- La regla es del nodo. Cuando una máquina se mueve a otro, cuenta la del otro.

Una regla habitual para una máquina donde trabaja gente es una cada 4 horas, las 6 más nuevas y una al día durante 7 días. Junto con una copia de seguridad al
día en otra unidad, cubre tanto el error de esta mañana como la unidad que se rompe.

### Cuando la unidad se está llenando

Las instantáneas son lo que llena una unidad sin que nadie se dé cuenta. Oxhive deja de hacer las automáticas cuando queda libre menos de una décima parte de la
unidad. Ese margen es de 2 GiB como mínimo y de 50 como máximo. La página de la máquina dice desde cuándo, qué instantáneas antiguas se podrían borrar y
cuánto se liberaría, más o menos. **Delete them…** (borrarlas) lo hace, después de mostrar sus fechas. No se borra nada sin la regla o sin ti.

## Lo que cuestan

Mientras se hace o se borra una, QEMU recorre la tabla de todo el disco, y la máquina espera. Con los discos pequeños de la tienda es una décima de segundo.
Crece con lo que hay escrito:

| Escrito en el disco | Hacerla | Borrarla |
|---|---|---|
| 20 GiB | de 0.6 a 0.7 s | de 1.2 a 1.9 s |
| 100 GiB | de 2.6 a 3.6 s | de 5.3 a 5.5 s |
| 400 GiB | de 10 a 11 s, y 167 s una vez | de 22 a 35 s |

Se midieron para la [página técnica](../../SNAPSHOTS.md), en un servidor muy ocupado con otro trabajo. Para un disco de varios TiB, una al día es mejor que una
cada hora. Cuando detuvo la tuya más de un segundo, su página dice cuánto tiempo.

También hay cosas que una máquina con instantáneas no puede hacer:

| | |
|---|---|
| Mover un disco a otra ubicación en marcha | Apágala antes, o bórralas |
| Moverse a un nodo que no ve sus discos | Bórralas. A uno que los ve, van con ella |
| Restaurar solo algunos de sus discos desde una copia | Restáuralos todos, o bórralas: [Restaurar](31-restore.md#sobre-la-máquina) |
| Dar un disco separado a otra máquina | Vuelve a conectarlo, bórralas, e inténtalo otra vez |

Y hay cosas en las que no están: una copia de seguridad, una copia de la máquina y una máquina creada desde una plantilla solo tienen los discos de ahora.

## Contenedores

Un contenedor también puede tener instantáneas, hechas a mano: son de sus volúmenes. La regla es solo para máquinas. [Contenedores](18-containers.md) las
muestra.

## Qué puede ir mal

**The machine must be stopped to do this.** (La máquina tiene que estar parada para hacer esto.) Volver atrás solo con los discos necesita que esté apagada.
Hacerlas y borrarlas no, ni tampoco [volver a una instantánea con su memoria](25-suspend-and-memory.md#vuelve-atrás-con-todo-en-marcha).

**Snapshot … already exists.** (La instantánea … ya existe.) Cada nombre se usa una vez en una máquina. Elige otro, o borra la antigua.

**That name is for the automatic snapshots, which are deleted by their rule: choose another.** (Ese nombre es para las instantáneas automáticas, que se borran
según su regla: elige otro.) Escribiste un nombre que esa regla podría poner. Cualquier otro vale.

**The disk was not moved, and the machine was not affected. This disk has snapshots, which can only be moved with the machine stopped: shut it down or delete them.**
(El disco no se movió, y la máquina no se vio afectada. Este disco tiene instantáneas, que solo se pueden mover con la máquina parada: apágala o bórralas.) Es
lo que dice la tabla de arriba. Con la máquina apagada, el disco se mueve con sus instantáneas.

**No automatic ones are made since …: only … are free in ….** (No se hacen automáticas desde …: solo quedan … libres en ….) La unidad se está llenando. Borra las
antiguas que te ofrece, o [haz sitio](21-locations.md#haz-sitio).

**The snapshot was made, but the old ones could not be deleted.** (La instantánea se hizo, pero no se pudieron borrar las antiguas.) Se vuelve a intentar con la
siguiente. Si se repite, el motivo está en **Activity** (actividad).

## Pruébalo

**1.** Haz una instantánea, escribe un archivo dentro de la máquina y restaura la instantánea. ¿Está el archivo? Y si hubieras hecho una segunda instantánea después
de escribirlo, ¿podrías recuperarlo?

<details><summary>Respuesta</summary>

El archivo no está. Con una segunda instantánea, sí: restaura la segunda. Las dos son independientes, y volver a la primera no borra la segunda.

</details>

**2.** Una máquina escribe 10 GiB de datos nuevos al día sobre los antiguos. Haces una instantánea y la olvidas un mes. ¿Cuánto espacio más ocupa?

<details><summary>Respuesta</summary>

Como mucho, lo que tenía el disco cuando la hiciste. Si la máquina escribe siempre sobre los mismos 10 GiB, la instantánea guarda los 10 GiB antiguos y nada
más. Si cada día escribe sobre otros distintos, guarda hasta 300 GiB, si había tantos.

</details>

**3.** Tienes una instantánea de cada hora de los últimos dos días. La unidad se rompe. ¿Qué tienes?

<details><summary>Respuesta</summary>

Lo que hubiera en tu última copia de seguridad. Las instantáneas estaban en la unidad.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Take…** | **Snapshots**, en la página de una máquina | Una de todos sus discos en el mismo instante | Operador de la máquina |
| **Restore…** | Menú de una instantánea. En una con memoria es **Restore only its disks…** (restaurar solo sus discos) | Volver atrás. La máquina tiene que estar apagada. Lo que vino después se pierde | Operador de la máquina |
| **Return to it, running…** (volver a ella, en marcha) | Menú de una instantánea con memoria | Volver con su memoria y sus ajustes de entonces: [capítulo 25](25-suspend-and-memory.md) | Operador de la máquina |
| **Delete…** (borrar) | Menú de una instantánea | Solo se borra el camino de vuelta | Operador de la máquina |
| **Show all** (mostrar todas) | El mismo panel | La lista muestra las 6 más nuevas | Quien ve la máquina |
| **Change…** | El mismo panel | La regla general, o **One of its own** (una propia) | Administrador de la máquina |
| **Automatic snapshots**, **Change…** | **Backups** | La regla de todas las máquinas | Administrador de todo |
| **Delete them…** | El mismo panel, cuando la unidad se llena | Las antiguas que nombra | Operador de la máquina |

| Campo | |
|---|---|
| **Name** (nombre) | Hasta 40 letras, cifras, puntos, guiones y guiones bajos |
| **Make one** | **Never** (nunca), o desde cada hora hasta cada semana. Por la API, cualquier número de horas hasta un año |
| **Keep the newest** (conservar las más nuevas), **One a day for** (una al día durante), **One a week for** (una a la semana durante), **One a month for** (una al mes durante), **One a year for** (una al año durante) | Hasta 1000 de cada una. Siempre se queda al menos una instantánea |

## Para saber más

- [Instantáneas](../../SNAPSHOTS.md): cómo se tomó cada decisión, y qué se midió. En inglés.
- [La API](../../API.md), para hacer una desde un script antes de cada actualización.
- Siguiente: [Copias de seguridad](30-backups.md).
