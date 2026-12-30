<!-- made from ff141800, text f0779d56578a -->
# Personas y roles

[English](../50-people-and-roles.md)

Al final de este capítulo cada persona que trabaja con tus máquinas tiene su propio usuario, puede hacer lo que necesita su trabajo, y nada más. También sabrás decir por qué
alguien puede hacer algo. Necesitas [un Oxhive con una máquina](02-first-machine.md), y entrar en él como administrador.

## La idea

Un usuario para todos es cómodo el primer día. El día que falta una máquina, nadie sabe quién la borró. El día que alguien se va, cambias la contraseña de todos. Así que la primera
regla es corta: **un usuario para cada persona**.

Lo que puede hacer cada una se compone de tres partes. **Quién**: una persona, o un grupo de personas. **Un rol**: una lista de lo que se puede hacer. **Sobre qué**: qué máquinas,
qué red, qué ubicación.

![Marta recibe el rol viewer sobre web-1, y por el grupo shop el rol doors sobre las máquinas con la etiqueta shop](img/50-given.svg)

Todo lo que se da a una persona se suma, y nada quita. No hay ninguna regla que prohíba, así que no hay ningún orden que aprender. Para saber qué puede hacer Marta, junta sus
filas.

> **Conviene saber.** Lo que no se da, se deniega. Y una máquina que alguien no puede ver responde como una que no existe, así que nadie se entera de cuántas hay.

## Los tres roles que necesitas primero

| Rol | Qué puede hacer |
|---|---|
| **Viewer** (lector) | Mirar: las máquinas, sus gráficas y sus copias de seguridad. Y llegar a ellas por el [acceso remoto](45-remote-access.md), donde está activado |
| **Operator** (operador) | También usar la consola, arrancar y parar, hacer instantáneas y copias de seguridad, y leer los archivos que hay dentro de las copias |
| **Administrator** (administrador) | También cambiar y borrar |

Cada uno se puede dar sobre todo, o solo sobre algunas máquinas. La diferencia es grande. **Un administrador de algunas máquinas** es el dueño de esas, y no ve las demás.
**Un administrador de todo** decide además qué pueden hacer los otros. Ten dos de esos, no diez. Con uno solo, unas vacaciones son un problema.

## Un caso real: la gente de la tienda

La tienda tiene dos máquinas, web-1 y db-1. Ana administra la base de datos. Marta se ocupa de la página: tiene que ver su pantalla y reiniciarla, pero no cambiarla. Luis hace
pruebas, y [su proyecto](51-projects.md) es otro capítulo.

### 1. Un usuario con una máquina

1. En **Users** (usuarios), pulsa **New user…** (usuario nuevo). En **Name** (nombre) escribe `marta`, en minúsculas.
2. En **Password** (contraseña) escribe una de al menos 10 caracteres. Marta la cambiará después en **My account** (mi cuenta).
3. En **Role** (rol) elige **Viewer**. En **Applies to** (se aplica a) elige **Only these machines** (solo estas máquinas), y marca web-1. Pulsa **Create** (crear).

Entra como Marta en otro navegador, o en una ventana privada. Es la mejor manera de comprobar lo que has dado. Marta ve web-1, y db-1 no aparece. El botón **Start** (arrancar) está
desactivado, y dice por qué cuando el puntero está encima: "Your role does not include this" (tu rol no incluye esto).

Haz lo mismo con `ana`: **Administrator**, solo sobre db-1.

### 2. Un rol tuyo

Marta tiene que usar la pantalla y reiniciar la máquina. **Operator** le deja hacerlo, y también le deja leer los archivos que hay dentro de las copias de seguridad. La página de
una tienda tiene dentro los pedidos de sus clientes. Así que creamos un rol con exactamente lo que necesita.

1. En **Users**, abre **Roles and groups** (roles y grupos), y pulsa **New role…** (rol nuevo). En **Name** escribe `doors`.
2. Marca "See machines, containers and their backups" (ver las máquinas, los contenedores y sus copias), "Use the console, and read what containers write" (usar la consola y leer
   lo que escriben los contenedores) y "Start, stop and pause" (arrancar, parar y pausar).
3. Pulsa **Continue** (continuar). La página muestra lo que cambia. Aquí dice "Nobody gains or loses anything now." (ahora nadie gana ni pierde nada), porque nadie tiene todavía el
   rol. Pulsa **Save** (guardar).

Para empezar por uno que ya casi sirve, usa **Copy as a new one…** (copiar como uno nuevo) en el menú de un rol. Los tres que vienen hechos no se pueden cambiar.

### 3. Un grupo, y una etiqueta

Podrías dar `doors` a Marta sobre web-1. Pero el mes que viene habrá otra persona y tres máquinas más, y tendrías que acordarte de todo. Un **grupo** junta a las personas que
tienen el mismo trabajo. Una **etiqueta** (tag) es una palabra que pones en las máquinas. Da el rol al grupo, sobre la etiqueta, y después solo añades personas a uno y máquinas a
la otra.

1. En los ajustes de web-1, en **Tags** (etiquetas), escribe `shop`.
2. En **Roles and groups**, pulsa **New group…** (grupo nuevo), y llámalo `shop`. En **Members** (miembros) marca marta.
3. Pulsa **Add a role** (añadir un rol). En **Role** elige `doors`. En **Over** (sobre) elige **Machines and containers with a tag** (máquinas y contenedores con una etiqueta), y
   en **Tag** (etiqueta) `shop`.
4. Pulsa **Continue**.

Antes de guardar, la página dice quién gana qué, y sobre qué máquinas. Léelo cada vez. Es el momento de ver que un cambio llega más lejos de lo que creías.

Pulsa **Save**. Marta no tiene que entrar otra vez: lo que se le da vale desde su siguiente petición. Lo que ya había empezado, sigue.

### 4. Pregunta por qué

Un mes después nadie se acuerda de todo esto. Pulsa **Who can do what?** (¿quién puede hacer qué?). En **Who** (quién) elige marta, y en **About** (sobre) web-1. Para cada cosa, la
página dice Yes (sí) o No. Con un Yes, dice quién lo dio: "Because of: doors over machines with the tag shop, by the group shop" (por: doors sobre las máquinas con la etiqueta
shop, por el grupo shop). Con un No, dice qué roles lo darían.

No es un segundo cálculo. La respuesta sale de la misma función que decide cada petición.

## Una etiqueta no basta

Ana puede cambiar db-1, así que puede escribir en ella cualquier etiqueta. Si una etiqueta diera acceso por sí sola, Ana estaría decidiendo quién entra. Una etiqueta también puede
llegar en una copia, o en una máquina de otro nodo. Por eso una etiqueta da acceso a una máquina solo cuando un administrador de todo la ha aceptado **para esa máquina**.

![La etiqueta de un administrador vale al momento, y la de otra persona no da nada hasta que se acepta](img/50-tag.svg)

Lo hicimos. Ana puso `shop` en db-1, y Marta no veía db-1. En **Roles and groups** estaba esto, que la etiqueta shop da acceso, pero que nadie la ha aceptado todavía para db-1:

```text
The tag shop gives access, but nobody has accepted it yet for db-1 (101).
```

Con **Give access…** (dar acceso) Marta la tuvo. Después Ana quitó la etiqueta, y Marta perdió la máquina en su siguiente petición. Cuando Ana la volvió a poner, Marta no la
recuperó: te espera otra vez a ti.

No tienes que aceptar una etiqueta que pones tú en la página, si eres administrador de todo. Y cuando das algo sobre una etiqueta por primera vez, vale para las máquinas que la
tienen en ese momento. Por eso la página las enumera antes de guardar.

## Las redes y el almacenamiento se dan aparte

Quien cambia una máquina podría ponerla en cualquier red, y sus discos en cualquier ubicación. Así que con un rol dado aquí, eso se da aparte: **User of networks and storage**
(usuario de redes y almacenamiento), sobre **A network** (una red) o sobre **A storage location** (una ubicación).

Dimos a Luis **Administrator** sobre db-1 en **Roles…**, e intentamos poner su tarjeta en la red `inside`. La respuesta fue que no puede usar esa red:

```text
You may not use the network inside
```

Con **User of networks and storage** sobre esa red, pudo.

Es fácil olvidar dos cosas:

- **NAT y los puentes** llegan a donde llega el nodo, también a la red de tu oficina. Para usarlos hacen falta todas las redes.
- Un administrador de algunas máquinas por el **Access…** (acceso) del propio usuario no necesita esto. Puede conectar sus máquinas a cualquier red y usar cualquier ubicación. Para
  que haya un límite, da el rol en **Roles…** o por un grupo.

## ¿Access o Roles?

Hay dos sitios, y lo que hay en ellos se suma:

| | **Access…** | **Roles…**, y los grupos |
|---|---|---|
| Qué se da | Uno de los tres roles que vienen hechos | Cualquier rol, también varios |
| Sobre | Todo, o algunas máquinas | Todo, algunas máquinas, una etiqueta, una red o una ubicación |
| Cuando cambia | La persona tiene que entrar otra vez | Vale desde la siguiente petición, sin entrar otra vez |
| Va bien para | Una casa, o una empresa de tres | Desde que dos personas tienen el mismo trabajo |

Si la persona tenía la página abierta cuando le diste un rol, los botones que estaban desactivados siguen así hasta que la carga otra vez, con F5. El servidor ya se lo permite.

Para alguien cuyo acceso viene solo de los grupos, elige en **Access…** el rol Viewer sobre **Only these machines**, y no marques ninguna. Eso solo no da nada.

El acceso a algunas máquinas termina con cada máquina. Si se borra la 101 y mañana otra toma el número 101, nadie que tuviera la primera ve la segunda: ni por **Access…**, ni por
un rol, un grupo o un token. Es lo mismo si restauras la 101 desde una copia de seguridad después de borrarla: da el acceso otra vez.

## Cuando alguien se va

Usa **Disable…** (desactivar) con el usuario, y no lo borres. Las sesiones terminan al momento, los tokens de la API se revocan, y los dispositivos del acceso remoto se cortan. El nombre
sigue ahí para leer en [el registro de auditoría](54-audit.md) quién era. Con una cuenta de la empresa, desactivarlo es además lo único que lo mantiene fuera con seguridad: uno
borrado se vuelve a crear si una regla todavía le da acceso.

Después mira tres cosas que Oxhive no sabe: las contraseñas dentro de las máquinas, sus claves SSH, y la contraseña de las copias de seguridad si la tenía.

Si borras un usuario y un día creas otro con el mismo nombre, el nuevo no recibe nada del antiguo.

## Todos los ajustes

### El menú de un usuario

| Entrada | Qué hace | Conviene saber |
|---|---|---|
| **Access…** | El rol y las máquinas del propio usuario | Desactivado si lo deciden los grupos de la empresa |
| **Roles…** | Los roles dados a esa persona, cada uno sobre algo | Hasta 100 |
| **What can they do, and why?** (¿qué puede hacer, y por qué?) | La respuesta para cada cosa | No cambia nada |
| **New password…** (contraseña nueva) | Pone otra | Sus sesiones terminan, sus tokens se revocan, y sus dispositivos pierden el acceso remoto |
| **Unlink company account…** (desvincular la cuenta de empresa) | Entra solo con su contraseña | Solo si hay una vinculada. Mira [Cuentas de empresa](52-company-accounts.md) |
| **Turn off second factor…** (desactivar el segundo factor), **Remove second factor and passkeys…** (quitar el segundo factor y las llaves de acceso) | Para quien perdió el teléfono | Hazlo solo si estás seguro de quién lo pide |
| **Disable…**, **Enable** (activar) | No puede entrar, y más tarde puede | Los tokens y los dispositivos no vuelven |
| **Delete…** (borrar) | Quita el usuario | Las máquinas se quedan |

Para tu propio usuario, la contraseña y el segundo factor están en **My account**, y no puedes desactivarte ni borrarte.

La tabla de usuarios dice también de dónde viene cada acceso (**Access from**, acceso desde), si hay un **Second factor** (segundo factor), y cuántos **API tokens** (tokens de la
API) tiene cada uno.

### Qué puede incluir un rol

Sobre máquinas y contenedores. La última columna dice desde qué rol de los que vienen hechos lo tienes:

| Permiso | Desde |
|---|---|
| See machines, containers and their backups (ver las máquinas, los contenedores y sus copias) | Viewer |
| Connect to machines from their own phone or laptop, over the VPN (conectarse a las máquinas desde su propio teléfono o portátil, por la VPN) | Viewer |
| Use the console, and read what containers write (usar la consola y leer lo que escriben los contenedores) | Operator |
| Open a terminal inside containers, without a password (abrir un terminal dentro de los contenedores, sin contraseña) | Operator |
| Start, stop and pause (arrancar, parar y pausar) | Operator |
| Make, restore and delete snapshots (hacer, restaurar y borrar instantáneas) | Operator |
| Back up, verify and look for signs of an attack (hacer copias de seguridad, comprobarlas y buscar señales de un ataque) | Operator |
| Read and download the files inside the backups (leer y descargar los archivos que hay dentro de las copias) | Operator |
| Change settings and disks (cambiar ajustes y discos) | Administrator |
| Delete machines and containers (borrar máquinas y contenedores) | Administrator |
| Delete backups, protect them and decide how long they stay (borrar copias de seguridad, protegerlas y decidir cuánto se quedan) | Administrator |
| Restore a backup over its machine, and undo it (restaurar una copia sobre su máquina, y deshacerlo) | Administrator |
| Copy a machine to the other site all the time, or stop (copiar una máquina al otro sitio todo el tiempo, o dejar de hacerlo) | Administrator |
| Start a machine that another site could be running (arrancar una máquina que otro sitio podría tener en marcha) | Administrator |

Algunas acciones, además, arrancan o paran una máquina: volver a una instantánea con su memoria, **Start from the backup…** (arrancar desde la copia), **Start it now** (arrancarla ahora) al restaurar, o un mantenimiento que apaga máquinas. También necesitan "Start, stop and pause". Sin ese permiso se rechazan, y el mensaje dice qué se puede hacer en su lugar. Las copias de una máquina en marcha se hacen, y se quedan apagadas.

Sobre una red, "Connect machines to a network" (conectar máquinas a una red). Sobre una ubicación, "Put disks in a storage location" (poner discos en una ubicación).
**User of networks and storage** tiene estos dos y nada más.

Sobre el nodo entero. Solo valen si el rol se da sobre **Everything** (todo):

| Permiso | Desde |
|---|---|
| See the node, its alerts, its costs and every machine (ver el nodo, sus avisos, sus costes y todas las máquinas) | Viewer |
| Accept and silence alerts, and put away advice (aceptar y silenciar avisos, y apartar consejos) | Operator |
| Make and verify second copies (hacer y comprobar segundas copias) | Operator |
| Restore backups as new machines, and test them (restaurar copias como máquinas nuevas, y probarlas) | Operator |
| Create machines and containers, and import machines (crear máquinas y contenedores, e importar máquinas). También vale sobre la etiqueta de [un proyecto](51-projects.md) | Administrator |
| Copy machines and containers (copiar máquinas y contenedores) | Administrator |
| Move machines to other nodes (mover máquinas a otros nodos) | Administrator |
| Decide what each machine gets of the node: its importance, its guarantees and its limits (decidir qué recibe cada máquina del nodo: su importancia, sus garantías y sus límites) | Administrator |
| Share folders of the node with machines (compartir carpetas del nodo con máquinas) | Administrator |
| Decide when backups and snapshots are made and how long they are kept (decidir cuándo se hacen las copias y las instantáneas, y cuánto se conservan) | Administrator |
| Upload, download and delete images (subir, descargar y borrar imágenes) | Administrator |
| Add and remove storage locations, and volumes of containers (añadir y quitar ubicaciones, y volúmenes de contenedores) | Administrator |
| Change networks and the firewall (cambiar las redes y el cortafuegos) | Administrator |
| High availability and maintenance (alta disponibilidad y mantenimiento) | Administrator |
| Read the logs of the node, its services and every machine (leer los registros del nodo, de sus servicios y de todas las máquinas) | Administrator |
| Read the audit log (leer el registro de auditoría) | Administrator |

Cuatro cosas no están en ninguna lista, porque ningún rol tuyo puede incluirlas. Hace falta un administrador de todo:

- **Decidir qué pueden hacer los demás.** Si se pudiera dar, quien lo tuviera podría darse el resto.
- **[Actualizar](71-updates.md)** Oxhive. Quien pone un paquete puede hacer cualquier cosa en el nodo.
- La lista de sitios de tu red desde los que se pueden descargar [imágenes](11-templates-and-cloud-init.md).
- Activar el [acceso remoto](45-remote-access.md), y ver los dispositivos de los demás.

### Tres permisos que pesan más de lo que parece

- **Abrir un terminal dentro de los contenedores.** Una máquina pregunta quién eres. El terminal de un contenedor te hace su administrador al momento.
- **Leer y descargar los archivos que hay dentro de las copias.** Es lo mismo que leer el disco de la máquina. Para hacer copias no hace falta.
- **Leer los registros.** Una línea puede nombrar cualquier máquina y a cualquier persona.

### Un token para un programa

Un script no usa la contraseña de nadie. Usa un **token**, que cada persona crea en **My account**, **New token…** (token nuevo): un nombre, un rol, las máquinas, y cuándo caduca.
Nunca tiene más que su dueño, y se encoge si el dueño pierde algo. Se muestra una vez. Un token no puede decidir qué pueden hacer los demás. [Automatizar](72-automation.md) los
usa.

### Desde un programa

Todo esto se hace solo desde el navegador, y lo hace un administrador de todo: ningún token llega a ello. Estas son las rutas que usa la página, para quien lee el código: `GET` y
`POST /users`, `PUT` y `DELETE /users/{name}`, `GET /access`, `PUT` y `DELETE /access/roles/{name}` y `/access/groups/{name}`, `PUT /access/people/{name}`, `POST /access/tags`,
`/access/preview` y `/access/explain`. `GET /me` se puede preguntar con cualquier token: dice quién es y qué puede hacer.

## Qué puede ir mal

| Mensaje | Qué significa | Qué hacer |
|---|---|---|
| Your role does not allow this: it needs “Start, stop and pause” (tu rol no permite esto: necesita arrancar, parar y pausar) | El nombre del permiso que falta | Da un rol que lo tenga, si es parte de su trabajo |
| Machine 101 does not exist (la máquina 101 no existe) | No existe, o esta persona no puede verla. La respuesta es la misma a propósito | Pregunta en **Who can do what?** |
| You only have access to some machines (solo tienes acceso a algunas máquinas) | Es algo de todo el nodo | Hace falta un rol sobre **Everything** |
| You may not use the network inside (no puedes usar la red inside) | No se ha dado la red | **User of networks and storage** sobre ella |
| You may not put disks in the data folder (no puedes poner discos en la carpeta de datos) | Lo mismo, con una ubicación | Lo mismo, sobre esa ubicación |
| This cannot be done with a token (esto no se puede hacer con un token) | Solo se hace en el navegador | Entra con el usuario |
| At least one enabled administrator of everything, with a password here, must remain (tiene que quedar al menos un administrador de todo activado, con una contraseña de aquí) | Ibas a dejar a todos fuera | Crea antes otro administrador |
| This role is still given to group shop (este rol todavía lo tiene el grupo shop) | Un rol que tiene alguien no se borra | Quítaselo antes |
| The role doors gives nothing over a network (el rol doors no da nada sobre una red) | El rol no tiene nada que valga ahí | Elige otro rol, u otro **Over** |
| Something changed since you looked at what this does: look again (algo ha cambiado desde que miraste lo que hace esto: mira otra vez) | Otro administrador guardó algo mientras tanto | Pulsa otra vez **Continue**, y vuelve a leerlo |
| The file with the groups and roles (access.json) cannot be read, so they give nothing now. (no se puede leer el archivo con los grupos y los roles, así que ahora no dan nada) | El archivo está dañado. Lo que cada usuario tiene en **Access…** sigue valiendo | Recupéralo de una copia, y reinicia |

## Pruébalo

**1.** Una empresa que repara ordenadores tiene que reiniciar una máquina por ti, durante una semana. ¿Qué le das?

<details><summary>Respuesta</summary>

Un usuario para esa persona, no para la empresa, con un rol tuyo que tenga "See machines, containers and their backups" y "Start, stop and pause", sobre esa máquina. Si tiene que
ver lo que dice la pantalla, también la consola. Pasada la semana, desactívalo.

</details>

**2.** Marta dice que no ve una máquina nueva, web-2. Tiene la etiqueta `shop`. ¿Qué miras?

<details><summary>Respuesta</summary>

**Roles and groups**. Si la etiqueta la puso otra persona, hay una línea que dice que nadie la ha aceptado para web-2. Si no hay ninguna línea así, pregunta en **Who can do what?**
por marta y web-2.

</details>

**3.** Quieres que Ana dé acceso a otros, solo para la base de datos. ¿Puede?

<details><summary>Respuesta</summary>

No. Decidir qué pueden hacer los demás es solo para administradores de todo. Puede pedírtelo, y con un grupo sobre una etiqueta para ti es una sola marca. Lo que sí puede hacer
sola es quitar la etiqueta de su máquina, y con ella el acceso.

</details>

## Para saber más

- [Cómo se decide, y por qué así](../../ACCESS.md).
- [Proyectos](51-projects.md), para que un equipo cree sus propias máquinas.
- [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md), y cómo exigirlo: un buen rol no sirve de nada si alguien roba la contraseña.
- [Auditoría](54-audit.md), para leer después quién hizo qué.
