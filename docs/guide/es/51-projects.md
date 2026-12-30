<!-- made from 43f570c5, text 84d17a3020b7 -->
# Proyectos

[English](../51-projects.md)

Al final de este capítulo, una persona o un equipo crea y borra sus propias máquinas, sin pedírtelo cada vez y sin llenar el nodo. Sabrás qué cuenta, qué no, y qué te tienen que
seguir pidiendo. Necesitas [roles, grupos y etiquetas](50-people-and-roles.md).

## La idea

Luis hace pruebas. Cada semana necesita una máquina nueva durante dos días. Hay dos malas maneras. Si te pide cada una, los dos perdéis tiempo. Si le haces administrador de todo, puede
borrar la tienda.

Un **proyecto** es el camino de en medio. Es una [etiqueta](50-people-and-roles.md#una-etiqueta-no-basta) con límites: cuántas máquinas, núcleos, memoria y disco pueden tener, en
conjunto, las máquinas y los contenedores con esa etiqueta. Quien tiene sobre esa etiqueta un rol que crea máquinas puede crearlas ahí. No recibe el nodo, y no ve las demás máquinas.
Los contenedores también cuentan, pero [los crea un administrador](#lo-que-no-pueden-hacer).

![El proyecto lab tiene dos máquinas de dos. Se rechazan una tercera y quitar la etiqueta, y se acepta dar menos memoria a una](img/51-project.svg)

Una etiqueta sin límites no deja crear a nadie. Así nadie puede llenar el nodo porque se te olvidó algo.

## Un caso real: las pruebas de Luis

Tendrá como mucho dos máquinas, con 2 GiB de memoria y 3 GiB de disco entre las dos. Los números son pequeños a propósito, para llegar pronto a ellos.

### 1. El proyecto

1. En **Users** (usuarios), abre **Roles and groups** (roles y grupos). En **Projects** (proyectos), pulsa **New project…** (proyecto nuevo).
2. En **Tag** (etiqueta) escribe `lab`. En **Machines and containers** (máquinas y contenedores) escribe 2, en **Memory** (memoria) 2 y en **Disk** (disco) 3. Deja vacío
   **Processor** (procesador): vacío es sin límite. Deja **Snapshots** (instantáneas) como está: es solo para los contenedores.
3. Pulsa **Continue** (continuar), lee lo que cambia, y guarda.

### 2. El rol

Ninguno de los roles que vienen hechos es el adecuado aquí. **Administrator** (administrador) serviría, pero da más de lo que Luis necesita. Pulsa **New role…** (rol nuevo), llámalo
`makers`, y marca:

- "See machines, containers and their backups" (ver las máquinas, los contenedores y sus copias)
- "Start, stop and pause" (arrancar, parar y pausar)
- "Use the console, and read what containers write" (usar la consola y leer lo que escriben los contenedores)
- "Change settings and disks" (cambiar ajustes y discos)
- "Delete machines and containers" (borrar máquinas y contenedores)
- "Create machines and containers, and import machines" (crear máquinas y contenedores, e importar máquinas)

El último es el que cuenta para un proyecto. Dado sobre una etiqueta, solo deja crear máquinas, y solo en el proyecto de esa etiqueta.

### 3. Dáselo a Luis

1. En **Users**, en el menú de luis, pulsa **Roles…** y después **Add a role** (añadir un rol). Elige `makers`, sobre **Machines and containers with a tag** (máquinas y contenedores con una etiqueta), y la etiqueta
   `lab`.
2. Pulsa otra vez **Add a role**. Elige **User of networks and storage** (usuario de redes y almacenamiento), sobre **A storage location** (una ubicación), y la ubicación donde van sus
   discos: aquí, **Data folder** (carpeta de datos).
3. Si sus máquinas necesitan una red, añade uno más: **User of networks and storage** sobre esa red.
4. Pulsa **Continue**, léelo, y guarda.

El segundo paso se olvida con facilidad. Sin él, el proyecto está ahí y Luis no puede crear nada. La respuesta dice que no puede poner discos en la carpeta de datos:

```text
You may not put disks in the data folder
```

Para un equipo, da lo mismo a [un grupo](50-people-and-roles.md#3-un-grupo-y-una-etiqueta). Todas sus personas comparten las mismas dos máquinas, y cada una ve las de las demás.

### 4. Lo que ve Luis

Luis pulsa **New machine…** (máquina nueva). El formulario tiene una cosa más, **Project** (proyecto), y debajo lo que queda. Pone la etiqueta solo. En **My account** (mi cuenta) tiene los
mismos números, en **Projects**.

Crea test-1 y test-2, cada una con 512 MiB de memoria y 1 GiB de disco. Con la tercera, la respuesta es que no cabe en el proyecto, porque tendría 3 máquinas y contenedores, y su límite es 2:

```text
This does not fit in the project lab: it would have 3 machines and containers, and its limit is 2
```

Borra test-2, y vuelve a haber sitio. No ha tenido que pedírselo a nadie.

## Qué cuenta

Cuenta **lo que se le da a una máquina o a un contenedor**, y no lo que usa en este momento.

| | ¿Cuenta? |
|---|---|
| Una máquina apagada | Sí, entera. Si no, podría ser imposible volver a encenderla |
| Un cambio que espera al próximo arranque | Sí: lo mayor entre lo que tiene y lo que tendrá |
| Un disco | Su tamaño, aunque esté casi vacío. Si una instantánea puede devolver uno mayor, ese |
| Un contenedor | Sí, encendido o apagado, como una máquina más. Cuentan su parte del procesador, que puede ser medio núcleo, su memoria y su disco |
| Un [volumen](18-containers.md) de contenedores | Su tamaño cuenta como disco, por la etiqueta del volumen y no por la del contenedor |
| Instantáneas y copias de seguridad | No. Mira su espacio en [la página de almacenamiento](03-the-page.md). Cada instantánea de un contenedor es una copia entera de su disco, así que el proyecto dice cuántas puede guardar cada contenedor |
| Máquinas y contenedores con la misma etiqueta en otro nodo | No. Los límites son de un nodo. Mira [más abajo](#cuando-una-máquina-va-a-otro-nodo) |
| Una máquina, un contenedor o un volumen cuya etiqueta nadie ha aceptado | No. Y tampoco da nada a nadie |

Pedimos doce máquinas en el mismo momento, con sitio para una. Se creó una, y se rechazaron once. Cada petición espera a que se haya contado la anterior.

> **Conviene saber.** Un límite no reserva la memoria. En un nodo de 64 GiB se pueden crear tres proyectos de 32 GiB, y no cabrán todos cuando todo esté encendido. Suma tus límites antes de
> darlos.

## Por debajo de lo que hay

Puedes poner un límite que ya se ha pasado. Dejamos el proyecto de Luis en una máquina y 512 MiB cuando tenía dos, con 1 GiB. Nada se paró, y una máquina que estaba apagada se pudo
arrancar. En la tabla dice "past the limit" (pasado del límite).

Lo que se rechaza es **crecer**. Hacer más pequeña una máquina, y borrarla, siempre se puede. Así que esta es la manera de cerrar un proyecto poco a poco: baja sus límites, y deja que se
vacíe.

## Cuando una máquina va a otro nodo

Los límites, los usuarios y las etiquetas que aceptaste son de cada nodo. Cuando una máquina de un proyecto [se mueve](61-moving-machines.md), en ese momento deja de contar en el primer
nodo. En el segundo pasa esto:

- **Nunca se rechaza por un proyecto.** Ni cuando la mueves, ni cuando la arranca allí la [alta disponibilidad](62-high-availability.md). Un límite no deja apagada una máquina.
- **Allí no cuenta hasta que aceptas su etiqueta**, aunque la etiqueta llega con ella. Hasta entonces, quien tiene un rol sobre la etiqueta tampoco la ve. En **Roles and groups** de ese nodo,
  con **Give access…** (dar acceso), cambian las dos cosas.
- Si vuelve, es igual: la aceptas otra vez.

Lo probamos con dos nodos. En node-b, `lab` tenía un límite de una máquina, y tenía una. Movimos allí test-a, en marcha, y llegó. El proyecto seguía diciendo una máquina, y Luis no veía
test-a. Cuando aceptamos la etiqueta había dos máquinas de una: Luis podía pararla y arrancarla, y no crear otra.

> **Cuidado.** Si las máquinas de un proyecto pueden acabar en otro nodo, crea allí también el proyecto, con los mismos roles, y deja sitio en él. Después de que la alta disponibilidad haya
> movido una, mira **Roles and groups** allí.

## Lo que no pueden hacer

| Qué | Por qué | Qué hacer |
|---|---|---|
| Quitar la etiqueta | La máquina dejaría de contar: "The tag lab is the project of this machine: only whoever may change every machine takes it off" (la etiqueta lab es el proyecto de esta máquina: solo la quita quien puede cambiar todas las máquinas). De un contenedor dice "of this container" (de este contenedor) | Lo hace un administrador de todo, cuando la máquina pasa a ser de la empresa |
| Elegir el número de la máquina | Un número rechazado diría que hay una máquina que no ven | Lo elige Oxhive |
| Subir discos de instalación | Son del nodo | Súbelos tú. Pueden elegir cualquiera que ya esté ahí |
| Copiar una máquina, usar una plantilla, importar una, o restaurar una copia como máquina nueva | Hace falta el nodo entero | Lo hace un administrador, y pone la etiqueta |
| Usar NAT o un bridge (puente) | Llegan [a donde llega el nodo](50-people-and-roles.md#las-redes-y-el-almacenamiento-se-dan-aparte) | Dales una red de Oxhive |
| Crear contenedores | Hace falta el nodo entero, aunque cuenten en el proyecto | Lo crea un administrador, y pone la etiqueta. Después pueden usarlo |
| Cambiar sus propios límites | Hace falta un administrador de todo | Te lo piden |

> **Cuidado.** Los límites son de las máquinas, y no de la persona. Solo queda sin límite quien puede cambiar todas las máquinas. Ana, que solo es administradora de db-1, también estaría dentro
> de los límites si db-1 tuviera la etiqueta `lab`.

## Todos los ajustes

En **Users**, **Roles and groups**, en **Projects**:

| | Qué es | Conviene saber |
|---|---|---|
| **Tag** | La palabra que hace el proyecto | Hasta 32 caracteres. Puede ser una etiqueta que ya tenga máquinas: las aceptadas cuentan desde el primer momento |
| **Machines and containers** | Cuántos, en conjunto | Vacío, en cualquiera de ellos, es sin límite. Hay que poner al menos uno |
| **Processor** | Los núcleos de todos ellos | En la tabla es **Cores** (núcleos) |
| **Memory** | Los GiB de todos ellos | |
| **Disk** | Los GiB de todos sus discos, y de los volúmenes con esa etiqueta | |
| **Snapshots** | Cuántas puede guardar cada contenedor | De 0 a 1000. Son 8 si no lo cambias. No es de las máquinas. La tabla dice lo que ocupan, en **Snapshots of containers** (instantáneas de contenedores) |
| **Limits…** (límites) | Los cambia | La etiqueta no cambia: crea otro proyecto |
| **Remove the limits…** (quitar los límites) | Deja de ser un proyecto | Las máquinas y los contenedores se quedan, y quien los tiene los conserva, sin ningún límite. Nadie crea más ahí |

Cuando quitamos los límites, las dos máquinas de Luis seguían siendo suyas. La siguiente que pidió recibió "You only have access to some machines" (solo tienes acceso a algunas máquinas).

### Desde un programa

| Petición | Qué hace |
|---|---|
| `GET /projects` | Los proyectos de quien pregunta, con `limits`, `used`, y en `create` si puede crear ahí. `snapshots` es cuántas instantáneas puede guardar cada contenedor, y `snapshot_bytes` lo que ocupan todas |
| `PUT /projects/{tag}` | Pone `limits`, con sus cuatro números, y `snapshots`, que se queda como estaba si no lo envías. Solo desde el navegador, y un administrador de todo |
| `DELETE /projects/{tag}` | Los quita. Igual |

Esto es lo que recibe Luis. `null` es sin límite:

```json
[{"create": true, "limits": {"cores": null, "disk_gib": 3, "machines": 2, "memory_mib": 2048},
  "snapshot_bytes": 0, "snapshots": 8, "tag": "lab",
  "used": {"cores": 2, "disk_gib": 2, "machines": 2, "memory_mib": 1024}}]
```

Para crear desde un programa, `POST /vms` como siempre, con la etiqueta del proyecto en `tags` y sin `id`. Puede hacerlo quien tiene un rol sobre un proyecto, y tiene que enviar al menos una de
sus etiquetas.

## Qué puede ir mal

| Mensaje | Qué significa | Qué hacer |
|---|---|---|
| This does not fit in the project lab: it would have 2560 MiB of memory, and its limit is 2048 (no cabe en el proyecto lab: tendría 2560 MiB de memoria, y su límite es 2048) | Lo que habría en total | Hazla más pequeña, borra otra, o pide más |
| This does not fit in the limits of the project of this machine, or of this container (no cabe en los límites del proyecto de esta máquina, o de este contenedor) | Lo mismo, para quien no tiene nada sobre la etiqueta. Los números dirían lo que tienen máquinas que no ve | Un administrador de todo mira el proyecto |
| You may not put disks in the data folder (no puedes poner discos en la carpeta de datos) | Falta una ubicación | **User of networks and storage** sobre ella |
| You may not use NAT (no puedes usar NAT) | La tarjeta llega a donde llega el nodo | Dale una red de Oxhive, y que la elija en la tarjeta |
| Say the project of the machine by its tag. You can create machines in: lab (di el proyecto de la máquina con su etiqueta; puedes crear máquinas en: lab) | Un programa envió una máquina sin la etiqueta | Ponla en `tags` |
| The number of the machine is chosen here: do not send one (el número de la máquina se elige aquí: no envíes ninguno) | Un programa envió `id` | Quítalo |
| You only have access to some machines (solo tienes acceso a algunas máquinas) | Es algo de todo el nodo, o el proyecto ya no tiene límites | Mira si sigue en **Projects** |
| It has 8 snapshots, and its project lets each container have 8: delete one first (tiene 8 instantáneas, y su proyecto deja tener 8 a cada contenedor: borra una antes) | El contenedor tiene todas las que permite el proyecto | Borra una vieja, o pide un número mayor en **Snapshots** |
| Set at least one limit (pon al menos un límite) | Estaban todos vacíos | Un proyecto sin límites sería dar el nodo |
| That tag is already a project (esa etiqueta ya es un proyecto) | Pulsaste **New project…** con la etiqueta de uno que ya existe | Usa **Limits…** en su menú |
| That project no longer exists (ese proyecto ya no existe) | Se quitaron sus límites mientras la petición esperaba | Pregunta a un administrador |
| What the project of this machine has cannot be counted now: the log of the server says why (ahora no se puede contar lo que tiene el proyecto de esta máquina: el registro del servidor dice por qué) | No se puede leer un disco de alguna máquina, o falta un contenedor o un volumen, por ejemplo con su unidad. Sin saberlo, nada crece | Lee [los registros](80-find-a-fault.md). Si lo que falta no va a volver, un administrador pulsa **Forget them…** (olvidarlos) en **Roles and groups** |

## Pruébalo

**1.** Un proyecto tiene un límite de 8 GiB de memoria y tres máquinas de 2 GiB, todas apagadas. Alguien quiere otra de 4 GiB. ¿Cabe?

<details><summary>Respuesta</summary>

No. Apagadas o encendidas, las tres tienen 6 GiB, y con la nueva serían 10. Una de 2 GiB sí cabe.

</details>

**2.** Luis quiere dos máquinas con 4 GiB en lugar de 2, solo hasta el viernes. ¿Qué cambias, y qué pasa el viernes?

<details><summary>Respuesta</summary>

Sube **Memory** en **Limits…**. El viernes, vuelve a bajarla. Sus máquinas siguen con lo que tienen. No puede hacerlas crecer, ni crear otras, hasta que baje del límite.

</details>

**3.** Una prueba de Luis salió bien, y esa máquina es ahora de la tienda. ¿Cómo la sacas del proyecto?

<details><summary>Respuesta</summary>

Como administrador de todo, cambia en sus ajustes la etiqueta `lab` por `shop`. Ya no cuenta para Luis, y él pierde el acceso que le daba la etiqueta. Si tiene que seguir con ella, dale un
rol sobre esa máquina.

</details>

## Para saber más

- [Cómo cuentan los proyectos, y por qué así](../../ACCESS.md#projects). En inglés.
- [Personas y roles](50-people-and-roles.md), para los grupos y las etiquetas.
- [Redes de un nodo](41-networks-of-a-node.md), para dar a un equipo una red propia.
- [Auditoría](54-audit.md): quién creó qué, y cuándo.
