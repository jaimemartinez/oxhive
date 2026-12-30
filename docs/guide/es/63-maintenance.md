<!-- made from 4b87f4bd, text 217977f224f9 -->
# Mantenimiento

[English](../63-maintenance.md)

Al final de este capítulo podrás apagar un nodo, repararlo o cambiar sus unidades, y devolverlo al trabajo, sin que lo noten las personas que usan las máquinas. Necesitas un
clúster con la [alta disponibilidad](62-high-availability.md) activada. Sin ella puedes hacer lo mismo a mano, y también se cuenta aquí.

Aquí se probó con tres nodos en un solo ordenador y dos máquinas, hasta el nodo vacío y el final de su mantenimiento. El nodo no se apagó de verdad. Los pasos se pidieron por
la API, y no pulsando en la página.

## La idea: primero vaciar, después tocar

Un nodo sin nada encima se puede apagar a cualquier hora. El mantenimiento lo vacía por ti, en un orden que no pierde la protección de las máquinas, y dice cuándo está listo.

![Plan, vaciar, listo, trabajar y terminar; mientras north se vacía, web va a south y db a east, de una en una](img/63-steps.svg)

Desde que empieza, nada nuevo arranca en ese nodo y nada llega a él. Lo que todavía no ha salido sigue en marcha y sigue protegido. El estado lo guardan todos los nodos
juntos, así que continúa aunque uno se reinicie a la mitad.

## Paso a paso: cambiar la memoria de north

`north` tiene `web` y `db`. Vas a abrirlo y a añadir memoria.

### 1. Pide el plan

En **Availability** (disponibilidad), elige **Empty for maintenance…** (vaciar para mantenimiento) en la línea de `north`. Todavía no se toca nada. Dice qué máquina va a dónde,
y cómo. Aquí, `web` a `south` y `db` a `east`, sin pararlas:

```text
move web (100) to south without stopping it
move db (101) to east without stopping it
```

También puede decir estas tres cosas, y no son lo mismo:

| Dice | Significado | Qué pasa |
|---|---|---|
| Lo que lo impide | Una máquina que no puede salir | No puedes empezar. Resuélvelo y vuelve a pedir el plan |
| Riesgos | Lo que quedaría en peligro, como perder la mayoría, o una máquina que tiene que parar para salir | Puedes empezar si marcas **I accept these risks** (acepto estos riesgos) |
| Advertencias | Qué máquinas no tendrían a dónde ir si mientras tanto fallara **otro** nodo | Puedes empezar. Elige una hora tranquila |

La primera vez que se probó aquí, no pudo empezar. El disco de `db` estaba en la carpeta de datos:

*north cannot be emptied: db (101) cannot leave north: south: it cannot be moved running (Disk 0 is in the data folder of this node, which no other node sees: move it to a storage location that other nodes also have, such as a network folder) nor started there …*

Dice que `north` no se puede vaciar, porque el disco 0 de `db` está en la carpeta de datos, que ningún otro nodo ve, y que hay que moverlo a una ubicación que también tengan los
otros nodos.

Su disco se movió a la ubicación `shared`, con la máquina en marcha, y el plan siguiente no tuvo obstáculos. Por eso se pide el plan unos días antes.

### 2. Empieza

Elige **Start maintenance** (empezar el mantenimiento). Las máquinas salen de una en una. La línea de `north` dice cuántas quedan ("left") y qué está haciendo, y al final que
nada funciona en él y que se puede apagar:

```text
2 left. Now: move web (100) to south without stopping it
1 left. Now: move db (101) to east without stopping it
nothing runs on it: it can be switched off
```

Con dos máquinas pequeñas, aquí tardó menos de 40 segundos. Con máquinas grandes, cuenta lo que tarda en [moverse cada una](61-moving-machines.md).

### 3. Espera a que diga que está vacío

![La disponibilidad con north vacío: se puede apagar, y web funciona en south](../img/63-maintenance.png)

Solo entonces, cuando diga **Empty: it can be switched off** (vacío: se puede apagar), apágalo: en **Nodes** (nodos), el menú de `north` tiene **Switch off the node…** (apagar el nodo). Su botón de encendido hace lo mismo, y también `systemctl poweroff`. Ábrelo, añade la memoria y
enciéndelo.

> **Cuidado.** Mientras `north` está apagado hay dos nodos de tres. Si fallara uno más, las máquinas protegidas se pararían. No vacíes un segundo nodo, ni empieces otro
> trabajo, hasta que este haya vuelto. Con dos nodos y un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto) es lo mismo: el otro nodo sigue, y mientras tanto no aguanta ningún fallo.

### 4. Termínalo

Cuando el nodo esté encendido, mira primero que esté bien: sus unidades en **Storage** (almacenamiento), sus redes en **Networks** (redes), su versión en **Updates**
(actualizaciones). Después elige **End maintenance** (terminar el mantenimiento) en **Availability**.

**Cómo saber que salió bien.** Su línea dice **Working** (funciona), *it can receive machines* (puede recibir máquinas). Las máquinas se quedan donde fueron. Si las quieres de
vuelta, muévelas a mano: nada vuelve solo, porque cada movimiento es un riesgo que nadie pidió.

## Cuando una máquina no puede salir

Si una máquina podía moverse cuando pediste el plan y ahora no puede, **no** se apaga. Sigue en marcha, las demás salen, y la línea dice **Waiting for you** (esperándote). Tú
eliges:

- Esperar. Lo vuelve a intentar solo.
- **Shut it down…** (apagarla), y después **Shut down and start elsewhere** (apagarla y arrancarla en otro sitio). Está apagada unos segundos: 9 en la [prueba de la página
  técnica](../../HA.md#with-real-machines).
- **End maintenance**, y dejarlo para otro día.

Los contenedores no se mueven. El plan nombra los que están en marcha, y te pide que lo aceptes. No se paran: mientras haya uno en marcha, el nodo no dice que se puede apagar.
Apágalos tú, cuando sea buen momento para quien los usa.

## Sin alta disponibilidad

Con dos nodos emparejados no hay plan, pero no hace falta ir de una en una:

1. En **Nodes** (nodos), abre el menú del nodo y elige **Move its machines away…** (llevarse sus máquinas). Cada máquina dice ahí si puede irse y cuánto hay que copiar. Quita la marca a las que se queden.
2. Pulsa **Move** (mover). Van una detrás de otra, y las que están en marcha siguen en marcha. Si una falla, se queda donde estaba, con el motivo al lado. Si cierras la ventana, la que se está moviendo termina y las demás se quedan.
3. La página dice cuándo no queda ninguna, y qué contenedores siguen en marcha allí, porque los contenedores no se mueven.
4. En el mismo menú, **Switch off the node…** (apagar el nodo) dice qué sigue en marcha en él y qué no volvería a arrancar nadie, y lo apaga. Cuando el nodo haya vuelto, trae las máquinas con el menú del otro.

Una máquina que perdería algo en el otro nodo, como una persona que la tiene aquí, no se mueve desde ahí: eso se acepta en su propia página, con [**Migrate…**](61-moving-machines.md) (migrar).

Lo que esto no tiene: nadie impide que mientras tanto se arranque una máquina allí. Avisa a tus compañeros.

## Varios nodos, uno detrás de otro

Para hacer lo mismo en todos, como poner un kernel nuevo: uno, espera a que vuelva y diga **Working**, y entonces el siguiente. Deja para el final aquel donde tienes abierta la
página.

Un nodo que acaba de volver no recibe nada durante sus primeros 60 segundos, así que el plan del siguiente puede tener menos sitios. Espera un minuto y vuelve a pedirlo.

Con [discos replicados](../../REPLICATED.md) (en inglés), espera también hasta que todos digan **Complete** (completo) en **Storage** (almacenamiento). El plan no lo mira.

Una máquina en marcha nunca va a un nodo con un QEMU anterior. Si un nodo se actualizó y el siguiente no, lo dice: mira [QEMU en varios nodos](71-updates.md).

Para actualizar solo Oxhive no tienes que vaciar nada: mira [Actualizaciones](71-updates.md).

## Todas las funciones y todos los ajustes

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Empty for maintenance…** | Pide el plan. No toca nada | Administrador | `POST /ha/plan` |
| **Start maintenance** | Empieza, con el plan que viste. Si algo cambió desde entonces, se rechaza | Administrador | `POST /ha/maintenance`, con `plan` |
| **I accept these risks** | Hace falta si el plan tiene riesgos | Administrador | `accept_risk` |
| **Shut it down…** | Permite parar una máquina que no se puede mover y arrancarla en otro sitio | Administrador | `POST /ha/maintenance/{node}/restart`, con `machine` |
| **End maintenance** | En cualquier momento. Lo que se está moviendo termina, y lo que se movió se queda allí | Administrador | `DELETE /ha/maintenance/{node}` |
| **Maintenance…** (mantenimiento), en **Cluster** (clúster) | Solo que no llegue nada nuevo. No vacía el nodo | Administrador | `PUT /cluster/nodes/{id}/maintenance` |

| Estado del nodo | Significado |
|---|---|
| **Working** | *it can receive machines* |
| **Being emptied** (vaciándose) | Están saliendo máquinas |
| **Waiting for you** | Una no puede salir sin parar |
| **No machines left, but … still runs here** (no quedan máquinas, pero … sigue en marcha aquí) | Hay un contenedor en marcha |
| **Empty: it can be switched off** | Está listo |
| **Ending maintenance** (terminando el mantenimiento) | Está acabando lo que había empezado |

El plan se pide en el nodo que se va a vaciar. Desde la página de otro, elígelo arriba, en **Node** (nodo), si se deja [administrar](60-several-nodes.md) por ti como
administrador.

## Qué puede ir mal

| Qué se ve | Qué es | Qué hacer |
|---|---|---|
| *north cannot be emptied: …* (north no se puede vaciar) | Una máquina no tiene a dónde ir. Cada nodo dice por qué | Casi siempre es su disco: muévelo a una ubicación compartida |
| Se intenta una y otra vez con la misma máquina | Su movimiento falla, y se intenta en otro nodo, y después a los 10 segundos, 20, 40, hasta 5 minutos | **Tasks** (tareas) tiene el motivo. Mientras tanto está en marcha y protegida |
| Al empezar se rechaza el plan | Algo cambió desde que lo viste | Vuelve a pedirlo y léelo |
| Después de terminar, el nodo sigue diciendo que está en mantenimiento | Una orden llegó tarde | Termínalo otra vez |

El primero se vio en la prueba. Los demás se leyeron en las páginas técnicas.

## Pruébalo

**1.** Pide hoy el plan de cada uno de tus nodos, sin empezar. ¿Qué aprendes?

<details><summary>Respuesta</summary>

Qué máquinas te atan a un nodo. Cada una que no puede salir es una tarea para antes del día del fallo: un disco que mover, una instantánea que borrar, un contenedor en el que
pensar.

</details>

**2.** `north` está vacío y apagado. Te llama alguien del equipo: una máquina de `south` va lenta, y quiere reiniciar `south`. ¿Qué le dices?

<details><summary>Respuesta</summary>

Que no. Con `north` apagado, `south` es uno de los dos que forman la mayoría. Sin él, también se pararían las máquinas protegidas de `east`. Mirad la máquina lenta con [Encontrar un
fallo](80-find-a-fault.md), y esperad a `north`.

</details>

**3.** El nodo no vuelve: la placa está muerta. Estaba vacío. ¿Qué se ha perdido, y qué queda por hacer?

<details><summary>Respuesta</summary>

Ninguna máquina protegida: están en los otros dos. Se han perdido las copias de seguridad que solo estaban en ese nodo, y los contenedores y las máquinas apagadas que vivían en sus
propias unidades. Y un fallo más lo pararía ahora todo, así que lo urgente es un tercer nodo. [Desastres](81-disasters.md) dice cómo poner uno en su lugar.

</details>

## Para saber más

- [Mantenimiento](../../HA.md#maintenance), en la página técnica, con lo que pasa si algo falla a la mitad. En inglés.
- [Actualizaciones](71-updates.md), para cambiar la versión de todos los nodos.
- El capítulo siguiente, [Cada día](70-every-day.md).
