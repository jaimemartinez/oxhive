<!-- made from 0b1a7c77, text d52f29a5a60a -->
# Mover máquinas

[English](../61-moving-machines.md)

Al final de este capítulo podrás llevar una máquina de un nodo a otro sin apagarla, saber de antemano cuánto tiempo se parará, y
saber qué hacer si el movimiento se queda a medias. Necesitas dos [nodos emparejados](60-several-nodes.md).

Aquí se probó con máquinas pequeñas entre nodos de un solo ordenador que estaba muy ocupado. Los pasos se pidieron por la API, y no pulsando en la página. Las cifras vienen de las páginas técnicas, y se dice cómo se midieron.

## La idea: la máquina solo está en un sitio cada vez

Una máquina en marcha es sus discos y su memoria. Para moverla, se copia la memoria mientras la máquina sigue trabajando. Lo que cambia mientras tanto se vuelve a copiar, y otra vez, hasta que queda muy
poco. Entonces se para un instante, va lo que queda, y continúa en el otro nodo. Sus programas no se reinician, y su dirección es la misma.

![web funciona en north mientras se copia su memoria, se para un instante, y sigue en south](img/61-in-time.svg)

La regla es que nunca funciona en dos sitios. Hasta el último instante es del primer nodo, y cualquier fallo la deja ahí como estaba. Después, es del segundo.

### Sus discos: quedarse o viajar

![Si los dos nodos ven el disco solo viaja la memoria; si lo ve uno solo, también se copia el disco](img/61-stay-or-copy.svg)

Si los discos están en una [ubicación](21-locations.md) que tienen los dos nodos, como una [unidad de red](22-network-drives.md), se quedan. Si están en la carpeta de datos del nodo o en una unidad propia, se copian por la
red. Un disco con 200 GiB de datos tarda alrededor de media hora a 112 MiB por segundo, según el cálculo, y la máquina sigue mientras tanto.

## Paso a paso: mueve web de north a south

`web` está en marcha en `north`. Su disco está en la ubicación `shared`, que `south` también tiene.

1. Abre `web` y elige **Migrate…** (migrar).
2. En **Move to** (mover a), elige `south`. Los dos nodos lo comprueban y todavía no se cambia nada.

   ![La ventana para mover web a south: sus discos se quedan porque los dos nodos ven shared, y la pausa más larga es de 300 ms](../img/61-move.png)

3. Lee lo que dice: si se puede mover, si sus discos se quedan o se copian, y por qué.
4. Elige **Migrate**. La página de la máquina muestra lo que se está copiando. Puedes seguir usándola.

**Cómo saber que salió bien.** **Tasks** (tareas) tiene el resultado, con el tiempo que estuvo parada. Este es uno de los movimientos de la prueba, parada durante 974 ms:

```json
{"action":"migrate","state":"ok","message":"Now on south. The machine was stopped for 974 ms","took":6}
```

Ese ordenador tenía mucho más trabajo del que podía hacer. Los movimientos en marcha de la prueba pararon la máquina entre 1.0 y 2.4 segundos, aunque la pausa más larga era de 300 ms. La parte siguiente dice por qué puede ocurrir eso.

Si administras `south` desde aquí, la página sigue a la máquina a su nodo nuevo.

### Si hay que copiar los discos

La ventana lo dice, y da el motivo. Este es de una máquina con su disco en la carpeta de datos:

*Disk 0 is in the data folder of this node, which no other node sees: move it to a storage location that other nodes also have, such as a network folder*

Dice que el disco 0 está en la carpeta de datos de este nodo, que ningún otro ve, y que lo muevas a una ubicación que también tengan otros nodos, como una carpeta de red. Puedes seguir: solo es más lento. Cuando la máquina está en el otro nodo, se borran sus discos en este. Si la vas a mover a menudo, primero [mueve el disco](21-locations.md) a una ubicación que tengan los dos.

## Cuánto tiempo se para

![Mediana y peor pausa: de 77 y 106 ms con una red rápida a 186 y 245 con 112 MiB por segundo](img/61-pause.svg)

De [MIGRATION.md](../../MIGRATION.md#how-long-it-is) (en inglés), con 6 u 8 movimientos de cada tipo entre nodos de un solo ordenador, discos que se quedan, y la carpeta compartida en memoria. No se ha medido con servidores y unidades reales.

Una persona que escribe o una página que se carga no notan eso. Lo que depende de la red y de la máquina es **Longest pause** (la pausa más larga): solo se para si se espera que tarde menos que eso, 300 ms si no lo cambias. Es lo que se espera, y no una garantía: si el nodo está sobrecargado, o un disco se cuelga justo en ese
momento, tarda más. Pasados 15 segundos sigue donde estaba.

Una máquina ocupada puede cambiar su memoria más deprisa de lo que la red la copia. Entonces eliges:

- **Slow it down for a while to finish** (frenarla un rato para terminar): su procesador va más despacio hasta que la copia la alcanza. La página dice cuánto.
- **Never slow it down: it stays here** (no frenarla nunca: se queda aquí): no se toca, y si no hay un buen momento se abandona el movimiento.

En los dos casos, después de 3 minutos sin acercarse al final, la máquina se queda.

No hace falta que esperes a eso. Cuando la pausa que elegiste no llega, la página de la máquina dice cuánto tiempo se pararía ahora, y **Move now…** (mover ya) te deja aceptar una más larga, de hasta 10 segundos. Lo que ya se copió no se vuelve a copiar. Ese tiempo se calcula tirando por alto: con un límite de velocidad suele ser mucho menos, porque la última parte se envía sin él.

## Lo que tiene que ser igual en los dos nodos

| Qué | Por qué |
|---|---|
| Un procesador del mismo fabricante que pueda dar lo que tiene la máquina | Un programa en marcha no acepta que desaparezcan instrucciones. Las máquinas con [lo mejor que tienen todos los nodos](10-machines.md#clase-de-procesador) pueden ir a todos. Las que tienen **All that this node has** (todo lo que tiene este nodo) necesitan exactamente el mismo procesador |
| La versión de QEMU, o una posterior | El otro tiene que entender la memoria del primero, y uno anterior no entiende la de uno posterior. De 10.0.13 a 11.1 tampoco, por ahora: [Actualizaciones](71-updates.md) dice qué hacer. Con **All that this node has**, exactamente la misma |
| La versión de Oxhive | Los dos nodos tienen que entenderse |
| Los nombres de sus redes | Se conecta a la red del mismo nombre |
| Su disco de instalación, si tiene uno puesto | Se compara por nombre y tamaño. O saca el disco |

Y esto no viaja:

- **Las instantáneas** no van si hay que copiar los discos. Bórralas antes. Si los discos se quedan, van con ellos.
- **Las copias de seguridad** se quedan en el nodo que las hizo.
- **Las conexiones por NAT** se cortan, porque la dirección con la que salían era la del primer nodo.
- Una plantilla, o cualquier máquina a la que estén enlazadas otras, no se puede mover mientras dependan de ella.
- En un nodo con Windows, solo se pueden mover las máquinas apagadas.

Una máquina con un TPM se mueve con él, apagada o en marcha.

Si tus nodos son a su vez máquinas virtuales, como en un laboratorio, mueve allí solo máquinas apagadas, o que te puedas permitir reiniciar. En nuestras pruebas unas pocas se colgaron justo después de moverse en marcha, también con QEMU solo. Directamente en el ordenador no pasó. Lo dice la ventana del traslado, y también **Nodes**.

## Si se queda a medias

Casi siempre no hay nada que hacer. Si el servidor se reinicia, o se corta la red, los dos nodos se preguntan qué pasó y lo terminan. La página dice *It goes on trying by itself. If the other node is not coming back, an administrator can decide.* (Sigue intentándolo solo. Si el otro nodo no va a volver, puede decidir un administrador.)

Solo si se pierde un nodo en el momento mismo de la entrega puede que nadie sepa quién tiene la máquina. Entonces no arranca en ningún sitio, y decide una persona con dos botones. En el nodo del que sale, están en la página de la máquina, debajo de **Migration not settled** (migración sin resolver). En el nodo que la recibe, que todavía no la tiene en su lista, están en **Nodes** (nodos), al lado de *Machine 100, web, from north* (máquina 100, web, de north): **Start it here…** (arrancarla aquí) y **Give it back…** (devolverla). Antes de pulsar uno:

1. Mira el otro nodo, en su propia pantalla si no llegas a él. ¿Está ahí la máquina? ¿Está en marcha?
2. Si está ahí, pulsa **Delete this copy…** (borrar esta copia). Con un disco compartido el botón es **Forget it here…** (olvidarla aquí) o **Give it back…**, porque el disco no se toca. Si no está ahí, o ese nodo está apagado para siempre, pulsa **Keep it here…** (quedársela aquí) o **Start it here…**.

> **Cuidado.** Si te la quedas aquí mientras funciona allí, hay dos máquinas con los mismos datos, y con un disco compartido lo destruyen. Si no lo sabes, no decidas todavía: dejarla apagada no pierde nada.

## Todas las funciones y todos los ajustes

| En la página | Qué hace | Valores | En la API |
|---|---|---|---|
| **Move to** | El nodo que la recibe | Emparejado, con una dirección | `node`, su huella |
| **Its disks** (sus discos) | **Leave them where they are** (dejarlos donde están) o **Copy them to the other node** (copiarlos al otro nodo) | Se quedan si los ven los dos | `disks` |
| **Storage for its disks** (almacenamiento para sus discos) | Ubicación del otro nodo para la copia | Vacío: su carpeta de datos | `location` |
| **Longest pause** | Solo se para si se espera menos | 300 ms | `pause_ms` |
| **If its memory changes faster than it is copied** (si su memoria cambia más deprisa de lo que se copia) | Frenarla, o nunca | Frenarla | `never_slow` |
| **Speed limit** (límite de velocidad) | Para que la copia deje sitio a otros en la red | Ninguno. En MiB por segundo | `limit_mib` |
| No está en la página | Cuánto puede pasar sin acercarse | 180 segundos | `patience_secs` |

| Acción | Ruta | Quién |
|---|---|---|
| Comprobar, sin cambiar nada | `POST /vms/{id}/migrate/check` | Administrador |
| **Migrate…** | `POST /vms/{id}/migrate` | Administrador |
| **Cancel migration** (cancelar la migración) | `POST /vms/{id}/migrate/cancel` | Administrador |
| **Move now…** (mover ya), con una pausa más larga | `POST /vms/{id}/migrate/pause` | Administrador |
| Decidir una que no está resuelta | `POST /moves/{id}/decide` | Administrador |

La comprobación responde con todos los motivos a la vez. Esta es la máquina con una instantánea:

```json
{"live":false,"note":null,"pause_ms":300,"reasons":["It has snapshots, which would be lost: before. Delete them first"], …}
```

## Qué puede ir mal

| Lo que dice | Qué hacer |
|---|---|
| *It has snapshots, which would be lost: …. Delete them first* (tiene instantáneas, que se perderían; bórralas antes) | Bórralas, o pon los discos donde los vean los dos nodos |
| *Disk 0 is in the data folder of this node, which no other node sees…* | No es un error: se copiará el disco |
| *Cannot connect to south at 192.0.2.12:8445: nothing listens at that address and port* (no se puede conectar con south: nada escucha en esa dirección y ese puerto) | El otro nodo está apagado o cerrado: mira [Varios nodos](60-several-nodes.md#qué-puede-ir-mal) |
| *There is no paired node with an address to move it to.* (No hay ningún nodo emparejado con una dirección al que moverla.) | Empareja uno, con su dirección |
| *Its processor lacks something that the machine has had since it started: …* (a su procesador le falta algo que la máquina tiene desde que arrancó) | Se encendió con más de lo que tiene el otro nodo. Elige **The best that all the nodes have** en *Edit*, y apágala y enciéndela cuando te venga bien |
| *Its processor is of AMD and the machine runs on one of Intel: …* (su procesador es de AMD y la máquina está en uno de Intel) | No se puede con ninguna plataforma. Muévela apagada |
| *… so it cannot come back while it runs until this node has QEMU … too* (no puede volver en marcha hasta que este nodo tenga también ese QEMU) | No es un error. El otro nodo ya se actualizó: actualiza también este |
| *Waiting for location shared: it does not finish what was asked of it. Its server may still be recovering* (esperando a la ubicación shared: no termina lo que se le pidió; puede que su servidor se esté recuperando todavía) | Nada. Después de un corte, el servidor de una ubicación compartida puede tardar unos minutos en volver a hacerlo todo. La máquina sigue en marcha, y el traslado sigue solo. A los 3 minutos se abandona. **Cancel** (cancelar) termina la espera |
| Se abandona después de unos minutos | La máquina cambia más deprisa de lo que copia la red. Prueba a una hora tranquila, quita el límite de velocidad, o acepta una pausa más larga con **Move now…** |
| *The machine writes to its disks without rest, and their copy does not come to its end while it runs. It would have to be stopped for 430 ms, and 300 ms are allowed…* (la máquina escribe en sus discos sin descanso y su copia no termina mientras está en marcha: tendría que pararse 430 ms y se permiten 300) | El otro nodo está lejos, y siempre hay algo de camino. Muévela otra vez y acepta con **Move now…** la pausa que dice, o hazlo cuando escriba menos |

Las tres primeras se vieron en la prueba. Aquí no se probó un corte en mitad de un movimiento; cómo se probó el programa para eso está en la [página técnica](../../MIGRATION.md) (en inglés).

## Pruébalo

**1.** Mueve una máquina que no importe, con un `ping` a ella desde otro ordenador. ¿Cuántas respuestas se pierden?

<details><summary>Respuesta</summary>

`ping` pregunta una vez por segundo, así que con una pausa de menos de un segundo pierdes una o ninguna. Para ver la pausa misma, pregunta más a menudo: `ping -i 0.05` pregunta veinte veces por segundo, y cada respuesta perdida son unos 50 ms.

</details>

**2.** `files` tiene 3 TiB en la carpeta de datos de `north`. Tienes que vaciar `north` mañana, con una red de 112 MiB por segundo. ¿Qué haces hoy?

<details><summary>Respuesta</summary>

Cuenta: 3 TiB a esa velocidad son unas ocho horas. Empieza hoy el movimiento, con un límite de velocidad si la red tiene otros usuarios de día. O mueve ahora su disco a una ubicación que vean los dos nodos: también tarda horas, pero una vez, y desde entonces cada movimiento tarda segundos.

</details>

**3.** El movimiento terminó bien, y en el primer nodo la máquina ya no aparece. La semana que viene quieres restaurar una copia de seguridad del mes pasado. ¿Dónde está?

<details><summary>Respuesta</summary>

En el primer nodo. Las copias de seguridad se quedan en el repositorio donde se hicieron. El nodo nuevo empieza las suyas, desde la primera copia completa.

</details>

## Para saber más

- [Mover una máquina entre nodos](../../MIGRATION.md): cada paso, cada estado, y por qué nunca funciona dos veces. En inglés.
- [Máquinas copiadas a otro sitio](33-another-site.md), cuando el otro nodo está lejos.
- El capítulo siguiente, [Alta disponibilidad](62-high-availability.md), trata de un nodo que se pierde sin avisar.
