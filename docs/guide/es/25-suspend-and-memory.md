<!-- made from 92bd9a1e, text dee55faf2b14 -->
# Suspender, e instantáneas con memoria

[English](../25-suspend-and-memory.md)

Al final de este capítulo podrás apagar una máquina sin cerrar nada de lo que hay dentro, y volver a un instante con sus programas todavía en marcha. Necesitas conocer la
[vida de una máquina](10-machines.md#la-vida-de-una-máquina) y saber qué es una [instantánea](24-snapshots.md).

Las medidas vienen de un Debian 13 con PostgreSQL 17, 2 procesadores y 1 GiB de memoria, en un servidor virtual, y donde se dice, de un Windows Server 2025. Windows 11, y un disco cifrado con BitLocker, no se han medido. Los botones se pulsaron en una máquina sin un sistema dentro. Los mismos botones en ese Debian,
y lo que abajo está marcado como no probado, están en un ensayo que está escrito y todavía no se ha ejecutado.

## La idea: la memoria también se guarda

Cuando se apaga una máquina, lo que solo estaba en su memoria desaparece: los programas abiertos, las conexiones, lo que se escribió y no se guardó. Una instantánea normal tampoco lo tiene. Aquí hay dos maneras de conservarlo.

![Al suspender, la memoria se guarda en un archivo que se usa una vez. A una instantánea con memoria se puede volver cuantas veces quieras](img/25-in-time.svg)

| | Pausar | Suspender | Instantánea con memoria |
|---|---|---|---|
| Para qué sirve | Detenerla un momento | Usar su memoria para otra cosa, o reiniciar el nodo | Volver atrás después de un error |
| La máquina | Sus procesadores se detienen | Se apaga | Sigue en marcha |
| Su memoria | Sigue en uso en el nodo | En un archivo en la unidad | En un archivo, junto con una instantánea de sus discos |
| Si se apaga el nodo | Se pierde | Se conserva | Se conserva |
| Cuántas veces puedes usarla | | Una: después el archivo desaparece | Las que quieras, hasta que la borres |

> **Cuidado.** La memoria de un sistema tiene dentro sus contraseñas y sus claves. El archivo solo lo puede leer la cuenta de Oxhive en el nodo, como los discos. No dejes más instantáneas con memoria de las que necesitas.

## Suspende una máquina

Ana quiere reiniciar el nodo, y `web` tiene una tarea que lleva trabajando desde la mañana.

1. En la página de `web`, abre **More actions** (más acciones, los tres puntos) y elige **Suspend…** (suspender).
2. Lee lo que dice del reloj. Si el [agente invitado](10-machines.md#el-agente-invitado) responde, su reloj se pone en hora cuando continúa. Si no, irá atrasado.
3. Pulsa **Suspend**. Con 1 GiB de memoria, aquí tardó de 2 a 5 segundos.
4. La página dice **Suspended** (suspendida), desde cuándo, y cuánto ocupa su memoria. Ahora puedes reiniciar el nodo.
5. Cuando el nodo haya vuelto, pulsa **Resume** (reanudar). La base de datos respondió entre 1.3 y 2.4 segundos después.

**Cómo saber que salió bien.** Los programas son los mismos, y no han vuelto a arrancar. En nuestra prueba la máquina estuvo suspendida 1, 5 y 45 segundos, y una vez se reinició Oxhive mientras tanto. Un programa que
escribía un número tras otro en la base de datos no perdió su conexión, ni un solo número.

Un Windows Server 2025 con 3 GiB continuó de la misma manera: el mismo arranque de Windows, los mismos programas con lo que tenían solo en memoria, y la red de vuelta. Estuvo suspendido 30 segundos y 10 minutos, la segunda vez con Oxhive matado y arrancado otra vez
mientras tanto. Su memoria se escribió en unos 6 segundos, en una unidad que estaban usando otros. A un programa que escribía líneas numeradas no le falta ninguna: tiene un hueco tan largo como el tiempo apagado. Su reloj perdió ese tiempo y, como tiene el agente invitado, después se puso en hora.

Las conexiones con otros ordenadores son otro asunto. Quien estaba al otro lado dejó de esperar. Un navegador vuelve a preguntar solo; un terminal abierto por SSH puede que haya que abrirlo otra vez.

Si se va la luz del nodo mientras la máquina está suspendida, o mientras se lee su memoria, después sigue suspendida. En el instante siguiente a eso, su memoria se pierde y arranca desde sus discos. Se cortó veinte veces la corriente de un servidor virtual para verlo,
y lo que la máquina había guardado estaba siempre ahí.

Una máquina con [arranque automático](10-machines.md) que está suspendida continúa donde estaba cuando arranca el nodo.

### Mientras está suspendida

Su memoria solo encaja con sus discos tal como están. Por eso se rechaza todo lo que los cambiaría: un disco nuevo, restaurar sobre ella una instantánea o una copia de seguridad, moverla a otro nodo. Sus ajustes sí puedes cambiarlos. Esperan hasta que arranque desde cero.

### Si no quieres esa memoria

**Forget its memory…** (olvidar su memoria), y después **Forget** (olvidar). La máquina queda apagada, y arranca desde sus discos como después de un corte de luz: lo que sus programas no habían guardado se pierde.

## Vuelve atrás con todo en marcha

Esta vez Ana va a cambiar la configuración de `web`, y quiere poder volver a este mismo instante.

1. En **Snapshots** (instantáneas), pulsa **Take…** (hacer). Escribe un nombre, como `before-upgrade`.
2. Marca **With its memory, to return to it running** (con su memoria, para volver a ella en marcha). Solo está ahí mientras la máquina está en marcha.
3. Pulsa **Take**. La máquina sigue mientras se escribe su memoria, y se detiene al final. Aquí se detuvo de 104 a 149 milésimas de segundo, y el Windows de antes, 292.
4. En la lista, la instantánea dice cuánta memoria tiene.
5. El cambio salió mal. En el menú de la instantánea, elige **Return to it, running…** (volver a ella, en marcha), lee lo que se pierde, y pulsa **Return** (volver).

La máquina continúa desde ese instante, con su memoria, sus discos y sus ajustes de entonces. Aquí estuvo apagada de 1.0 a 1.7 segundos, y el Windows, 5.3. Antes de eso se comprueba su memoria, con la máquina todavía en marcha: si el archivo está dañado, no se cambia nada.

> **Cuidado.** Todo lo que vino después se pierde, también en los discos. Una tienda que recibió pedidos después de la instantánea pierde esos pedidos.

**Restore only its disks…** (restaurar solo sus discos), en el mismo menú, es la vuelta atrás de una instantánea normal. Necesita la máquina apagada, y la máquina arranca como después de un corte de luz.

### Lo que cuesta

Ocupa más o menos lo mismo que la memoria de la máquina, y hasta el doble si la máquina la cambia mucho mientras tanto. El espacio libre se mira antes de empezar.

Cuánto se detiene la máquina depende de la unidad. Con 2 GiB, la [página técnica](../../SNAPSHOTS.md#snapshots-with-memory) midió menos de medio segundo con la unidad casi libre, y de 1 a 8 segundos en una que otros tenían ocupada. La tarea, en **Activity** (actividad), dice
cuánto fue para la tuya. Para una regla automática cada pocas horas, las que se hacen son las instantáneas sin memoria del [capítulo 24](24-snapshots.md#que-se-hagan-solas).

## Cuándo se rechaza

Se dice antes de tocar nada, con el motivo.

| Lo que tiene la máquina | Qué ocurre | Qué hacer |
|---|---|---|
| Un [dispositivo del nodo](26-devices.md) | No se puede suspender, ni guardar su memoria, ni volver a una. Nadie puede dejar un dispositivo de verdad como estaba | Quita antes el dispositivo. Las instantáneas de los discos funcionan |
| Una [carpeta del nodo](17-folders-of-the-node.md) | Lo mismo: lo que sirve la carpeta guarda una parte que no está en la memoria de la máquina | Quita sus carpetas, apágala y arráncala |
| [Alta disponibilidad](62-high-availability.md) | No se puede suspender, ni volver a una memoria: estaría solo en este nodo. La instantánea con memoria sí se puede hacer | Quítale antes la protección |
| Poco espacio libre | *Its memory does not fit: it may need … GiB and there are … GiB free in the data folder* (su memoria no cabe: puede necesitar … GiB y hay … GiB libres en la carpeta de datos) | [Haz sitio](21-locations.md#haz-sitio) |
| Una [exportación](27-take-a-machine-away.md) sin terminar | Espera | Descarga el archivo, o cancela la exportación |

Una máquina suspendida tampoco se puede exportar ni proteger. Sí se puede hacer una copia de seguridad de ella: tiene los discos como después de un corte de luz, y no la memoria.

**Un disco cifrado no lo impide.** Si el sistema de dentro cifra su disco, su clave está en la memoria, y por tanto en el archivo. Quien pueda leer ese archivo puede abrir ese disco.

## Todas las funciones

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Suspend…** | Escribe la memoria y la apaga | Operador, **Start, stop and pause** (arrancar, parar y pausar) | `POST /vms/{id}/power/suspend` |
| **Resume** | Continúa donde estaba | El mismo | `POST /vms/{id}/power/start` |
| **Forget its memory…** | Queda apagada, y arranca desde sus discos | El mismo | `DELETE /vms/{id}/memory` |
| **Start from its disks…** (arrancar desde sus discos) | En lugar de la anterior, cuando la memoria no sirve. Olvida y arranca | El mismo | Las dos anteriores |
| Lo que dice de su memoria | Si se puede suspender, o continuar, y por qué no | Quien ve la máquina | `GET /vms/{id}/memory` |
| **Take…**, con **With its memory, to return to it running** | Una instantánea de los discos y la memoria | Operador, **Make, restore and delete snapshots** (hacer, restaurar y borrar instantáneas) | `POST /vms/{id}/snapshots`, con `name` y `"memory": true` |
| **Return to it, running…** | Vuelve a ese instante, en marcha | Operador, el mismo permiso y **Start, stop and pause** (arrancar, parar y pausar) | `POST /vms/{id}/snapshots/{name}/rollback?memory=true` |
| **Restore only its disks…** | Vuelve atrás solo con los discos, con la máquina apagada | Operador, **Make, restore and delete snapshots** (hacer, restaurar y borrar instantáneas) | La misma sin `?memory=true` |
| **Delete…** (borrar), en el menú de la instantánea | Desaparecen la instantánea y su memoria | El mismo | `DELETE /vms/{id}/snapshots/{name}` |

Al volver, vuelven los ajustes de entonces. Si desde entonces alguien le quitó algo a la máquina, como una tarjeta en una red o un puerto publicado, solo puede volver a esa memoria una persona que hoy podría dárselo. Los discos los puede seguir restaurando cualquiera.

## Qué puede ir mal

**It is suspended, and it cannot go on where it was: ….** (Está suspendida, y no puede continuar donde estaba: ….) La memoria necesita el mismo QEMU o uno posterior, y un procesador que pueda dar lo que tenía la máquina. Una máquina con **All that this node has** necesita exactamente los mismos, así que basta con una actualización de QEMU. La página dice qué habría que volver a poner, si eso ayudara. Si no, **Start from its disks…**. Para evitarlo,
reanuda o apaga las máquinas suspendidas antes de [actualizar](71-updates.md) el nodo.

**It went on again on …, and its clock lost … meanwhile. No guest agent has put it right: check the time in its system.** (Continuó el …, y mientras tanto su reloj perdió …. Ningún agente invitado lo ha puesto en hora: comprueba la hora en su sistema.) Sin el agente, el reloj de la máquina sigue desde el instante en que se detuvo. Hasta que su sistema pregunte la hora, pueden fallar los inicios de sesión, los certificados y las bases de datos. Instala el
agente. Una máquina sin él no se probó para este capítulo.

**This machine is suspended: start it to go on where it was, or forget its memory first.** (Esta máquina está suspendida: arráncala para continuar donde estaba, u olvida antes su memoria.) Pediste algo que cambiaría sus discos.

**It cannot return to the memory of …: It has other disks than then.** (No puede volver a la memoria de …: tiene otros discos que entonces.) Se añadió o se quitó un disco después de la instantánea. Puede que **Restore only its disks…** también se niegue, porque la instantánea no está en todos ellos.

**It was interrupted while it returned to snapshot …. Start it to finish.** (Se interrumpió mientras volvía a la instantánea …. Arráncala para terminar.) El nodo se paró a la mitad. Lo que había que hacer está anotado, así que al arrancarla se termina. Un corte de luz en ese momento todavía no se ha probado.

## Pruébalo

**1.** Suspendes una máquina el viernes y la reanudas el lunes. ¿Qué cosas de dentro estarán mal durante un rato?

<details><summary>Respuesta</summary>

Sus conexiones, que el otro lado cerró. Y su reloj, si no tiene agente invitado: cree que es viernes hasta que su sistema pregunta la hora.

</details>

**2.** Una máquina con 32 GiB de memoria está en marcha en un nodo con 40 GiB libres en la carpeta de datos. ¿Se puede suspender? ¿Puedes hacerle una instantánea con memoria?

<details><summary>Respuesta</summary>

Se puede suspender: necesita sus 32 GiB y uno más. La instantánea se rechaza, porque puede necesitar hasta el doble de su memoria. Hazla sin memoria, o haz sitio.

</details>

**3.** Quieres probar una versión nueva de un programa, y hay gente trabajando con la máquina. ¿Eliges una instantánea con memoria o una normal?

<details><summary>Respuesta</summary>

Para la vuelta atrás es casi lo mismo: en las dos se pierde el trabajo hecho después de la instantánea. Con memoria vuelves en segundos y nada arranca otra vez. Sin ella ocupa menos sitio, y el programa arranca de nuevo, que es a menudo lo que quieres después de una actualización. Elige la memoria cuando lo que importa es lo que
está en marcha, como una tarea larga, o un fallo que quieres mirar más de una vez.

</details>

## Para saber más

- [Instantáneas](../../SNAPSHOTS.md), la página técnica: qué ocurre si se va la luz en cada paso, y todas las medidas. En inglés.
- Siguiente: [Dispositivos del nodo](26-devices.md).
