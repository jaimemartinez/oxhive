<!-- made from 43f570c5, text 31dd95264b71 -->
# Un catálogo de máquinas

[English](../56-a-catalogue-of-machines.md)

Al final de este capítulo alguien que no sabe nada de núcleos ni de redes pide una máquina, la recibe ya preparada, y no se queda para siempre. Sabrás cómo se escribe lo que se ofrece, quién dice que sí, y qué pasa el último día. Necesitas
una [plantilla](11-templates-and-cloud-init.md), y saber qué es [un proyecto](51-projects.md).

Hicimos este capítulo con la página de Oxhive y máquinas reales con Ubuntu, con dos personas: ana, que es administradora, y luis. Una cosa no se esperó: el último día de una máquina. Movimos su fecha en su archivo, y lo demás lo hizo Oxhive en su minuto.

## La idea

En [Proyectos](51-projects.md), Luis crea sus máquinas él mismo. Para eso tiene que saber qué son un disco de instalación, un disco y una red. La gente de ventas no lo sabe, ni tiene por qué. Necesita "un servidor web hasta la feria".

Una **ficha** (card) es esa frase. Ana escribe una vez lo que hay detrás: la plantilla, los tamaños, la red y el lugar de los discos. Quien pide solo elige un nombre, uno de los tamaños y un último día, y dice para qué es.

![Ana decide la plantilla, los tamaños, la red y el tiempo máximo. Luis elige un nombre, un tamaño y un último día, y recibe una máquina](img/56-card.svg)

El último día es la otra mitad de la idea. Una máquina que nadie apaga sigue usando memoria durante años. Aquí cada una nace con un final:

![Una máquina se puede usar hasta su último día a las 20:00, con un aviso 7 días y 1 día antes. Después está apagada y no borrada, hasta que tiene más tiempo](img/56-life.svg)

Se apaga, y **nunca se borra**. Con otro día se puede volver a arrancar, tal como estaba.

## Un caso real: máquinas para ventas

### 1. Lo que tiene que haber antes

- **Una plantilla.** Preparamos una máquina con Ubuntu, web-base, la apagamos, y la convertimos en plantilla. Sin ninguna, la página dice: "There is no template yet. Prepare a machine, shut it down and turn it into one from its menu" (todavía no hay ninguna plantilla; prepara una máquina, apágala y conviértela en una desde su menú).
- **Un proyecto.** En **Users** (usuarios), **Roles and groups** (roles y grupos), **New project…** (proyecto nuevo): la etiqueta `sales`, 3 en **Machines and containers** (máquinas y contenedores), 4 GiB de memoria y 20 GiB de disco. Una ficha es siempre para un proyecto, así que sus límites cuentan siempre.
- **Alguien que pueda pedir.** Dimos a Luis el rol **Operator** (operador), sobre **Machines and containers with a tag** (máquinas y contenedores con una etiqueta), `sales`. No hace falta nada más: ese rol deja pedir en ese proyecto, y también usar la máquina después.

### 2. Escribe la ficha

1. Abre **Overview** (resumen), y su pestaña **Catalogue** (catálogo). Pulsa **New card…** (ficha nueva).
2. En **Name** (nombre) y **What it is** (qué es), escribe lo que lee la persona. No "web-base v3", sino "Web server" (servidor web) y "Ubuntu, ready to put a web on it" (Ubuntu, listo para poner una web en él).
3. Elige la plantilla en **Template**, y escribe los tamaños. **Another size** (otro tamaño) añade uno, hasta seis. Nosotros hicimos dos: Small (pequeño) y Medium (mediano).
4. En **For at most** (como mucho), escribe el tiempo máximo en días. Mira **Time zone** (zona horaria): el final es a las 20:00 de esa zona.
5. Debajo de **Projects that see it** (proyectos que la ven), marca `sales`. Elige su red, dónde van sus discos, y si cada petición espera a alguien.
6. Pulsa **Add it** (añadirla).

![La ficha Web server, con su plantilla, dos tamaños, 30 días como mucho, y el proyecto sales, cuyas peticiones esperan a que alguien las apruebe](../img/56-new-card.png)

Hicimos una segunda ficha, "Demo of a day" (demostración de un día), para 3 días como mucho, y en **Each request** (cada petición) elegimos **Is made at once if it fits in the limits** (se crea enseguida si cabe en los límites). Así hay algo por lo que nadie tiene que esperar.

### 3. Luis pide

Esto es todo lo que ve Luis en **Catalogue**:

![El catálogo como lo ve luis: dos fichas, Demo of a day y Web server, cada una con sus tamaños y el botón Ask for one](../img/56-catalogue.png)

Pulsa **Ask for one…** (pedir una) en Web server:

![La petición: un nombre, un tamaño, el último día, para qué es y una clave SSH pública, con lo que costaría en un mes y lo que pasa el último día](../img/56-ask.png)

- **Until** (hasta) va desde mañana hasta el tiempo máximo de la ficha.
- **What it is for** (para qué es) lo lee quien decide. A "A demo for the sales team" (una demostración para el equipo de ventas) se responde antes que a "test" (prueba).
- **Public SSH key** (clave SSH pública) está solo si la plantilla [se configura sola en el primer arranque](11-templates-and-cloud-init.md). Es como entrará Luis.
- **El coste** está si el nodo tiene [precios](70-every-day.md#capacidad). Sin ellos dice "Its cost is not known" (no se sabe su coste), y nunca cero.

Después de **Ask for it** (pedirla), su petición está en la lista como **Waiting** (en espera), con quién puede aprobarla: "For admin or ana" (para admin o ana).

### 4. Ana decide

Ana tiene una línea en **Overview**: "1 request waiting for you" (1 petición te espera). En **Catalogue**, en el menú de esa petición, pulsa **Approve…** (aprobar):

![Aprobar demo-1: quién pide y por qué, el tamaño y el coste, las máquinas que ya tiene, y el último día, que puede ser uno anterior](../img/56-approve.png)

Puede dar menos días de los que él pidió. **Refuse…** (rechazar) pide un motivo, y Luis lo lee junto a su petición.

**Cómo saber que ha ido bien.** La petición dice **Ready** (lista) y "Approved by ana" (aprobada por ana). Luis tiene la máquina en su lista, con la etiqueta `sales`. Está apagada: la arranca cuando la necesita.

## El último día

La página de la máquina lo dice desde el principio, debajo de **Scheduled** (programado): "It is kept until Monday 25 January 2027 at 20:00. Then it is shut down, and not deleted" (se mantiene hasta el lunes 25 de enero de 2027 a las 20:00; después se apaga, y no se borra). Hay un aviso siete días antes y otro el día antes. Con menos de una semana, el primero llega en cuanto se crea la máquina. Van a [quien recibe los avisos](70-every-day.md#primero-que-se-avise-a-alguien), y no a Luis: él lo ve en su página.

Esto es lo que vimos cuando llegó la hora de today-1, que estaba en marcha:

| Cuándo | Qué pasó |
|---|---|
| 20:00 | Se pidió a su sistema que se apagara. Cinco segundos después estaba apagada |
| Después | Su página: "Its time ended on Friday 25 December 2026 at 20:00, so it does not start until it has more. It is not deleted" (su tiempo terminó el viernes 25 de diciembre de 2026 a las 20:00, así que no arranca hasta que tenga más; no se borra) |
| Luis pulsa **Start** (arrancar) | "The time of this machine has ended. Ask to keep it longer, and then it can be started" (el tiempo de esta máquina ha terminado; pide mantenerla más tiempo, y entonces se podrá arrancar) |

![Las peticiones de luis con sus estados, y debajo las máquinas con un último día. El tiempo de today-1 ha terminado, y cada una tiene Keep it longer](../img/56-ended.png)

Luis pulsó **Keep it longer…** (mantenerla más tiempo), eligió otro día y escribió "The demo was put off" (la demostración se aplazó). Esa ficha no necesita a nadie, así que contó enseguida, y pudo arrancar la máquina. Con una ficha que espera a alguien, esto también espera. Se puede pedir antes del final, y es mejor.

> **Conviene saber.** Si su sistema no se apaga en diez minutos, la máquina se deja encendida, y lo dice un aviso. No se le corta la corriente: podría estar escribiendo algo.

## Quién puede hacer qué

| | Quién |
|---|---|
| Escribir, cambiar y quitar fichas | Un administrador de todo |
| Pedir, y pedir que una se mantenga más tiempo | Quien tiene "Ask for machines of the catalogue in a project, and to keep them longer" (pedir máquinas del catálogo en un proyecto, y mantenerlas más tiempo) sobre la etiqueta. Lo tiene **Operator**. Para mantener una más tiempo también tiene que poder arrancarla y pararla |
| Aprobar y rechazar | Quien tiene "Approve or refuse what others ask for in a project" (aprobar o rechazar lo que piden otros en un proyecto) sobre la etiqueta. Lo tiene **Administrator** (administrador) |

- **Nadie aprueba lo suyo.** Pueda hacer lo que pueda.
- Quien podría crear él mismo esa máquina en el proyecto no espera a nadie.
- Lo hace en la página de ese nodo uno de sus usuarios. Un token no puede pedir ni aprobar.

Así quien dirige ventas puede decidir sobre las máquinas de ventas sin ser administrador de nada más. [Crea un rol](50-people-and-roles.md) con solo ese permiso y "See machines, containers and their backups" (ver máquinas, contenedores y sus copias de seguridad), sobre la etiqueta `sales`.

## Todos los ajustes

De una ficha:

| | Qué es | Conviene saber |
|---|---|---|
| **Name**, **What it is** | Lo que lee la gente | Hasta 60 y 200 caracteres |
| **Template** | Lo que se copia | La máquina es una copia enlazada: se crea en un momento, y [la plantilla tiene que quedarse](11-templates-and-cloud-init.md) |
| **Sizes** (tamaños) | De 1 a 6: un nombre, núcleos y memoria | Los discos son los de la plantilla |
| **For at most** | Días, contados desde el día en que se pide | Hasta 3660 |
| **Time zone** | Dónde se miran las 20:00 | Por su nombre, como `Europe/Madrid` |
| **Network** (red) | Para cada proyecto | También existe **Without a network** (sin red). La máquina tiene una tarjeta de red, con todas las [protecciones](43-firewall.md) |
| **Disks in** (discos en) | Para cada proyecto, [dónde van](21-locations.md) | |
| **Each request** | Espera a alguien, o se crea enseguida | |

De una petición, lo que significa su estado:

| Dice | Porque |
|---|---|
| **Waiting** | Alguien tiene que decidir. Todavía no ocupa sitio en el proyecto. Quien la pidió puede pulsar aún **Take it back** (retirarla) |
| **Being made** (creándose), **Ready** | Alguien dijo que sí, o nadie tenía que decirlo |
| **It has more time** (tiene más tiempo) | Lo mismo, para una que ya estaba |
| **Refused** (rechazada) | Con el motivo |
| **Lapsed** (caducada) | Nadie decidió en 7 días, o la ficha cambió, o quien la pidió ya no puede pedir ahí. Vuelve a pedirla |
| **Not made** (no creada) | Con el motivo. No se vuelve a intentar sola |

## Cuando algo no va bien

| Dice | Qué significa, y qué hacer |
|---|---|
| "This does not fit in the project sales: it would have 4 machines and containers, and its limit is 3" (esto no cabe en el proyecto sales: tendría 4 máquinas y contenedores, y su límite es 3) | No hay sitio. Si lo lee Luis, su petición no se anotó: vuelve a pedir cuando lo haya. Si lo lee Ana al aprobar, la petición sigue esperando. Borra una máquina, o da más al proyecto, y vuelve a aprobarla |
| "The card of the catalogue was changed or taken away after it was asked for. It has to be asked for again" (la ficha del catálogo se cambió o se quitó después de pedirla; hay que volver a pedirla) | Nadie recibe algo distinto de lo que vio. Di a Luis que la pida otra vez |
| "The card “Web server” gives nothing now: its template was changed" (la ficha no da nada ahora: su plantilla se cambió) | Ana cambió los ajustes de la plantilla, o sus discos. Su nombre, su nota y sus etiquetas no cuentan. Tiene que mirar la ficha y volver a guardarla: **Change…** (cambiar), **Save** (guardar) |
| "That template has a fixed network address, and every machine made from it would have the same" (esa plantilla tiene una dirección de red fija, y todas las máquinas hechas con ella tendrían la misma) | La ficha no se guarda. Prepara la plantilla para que [pida su dirección](11-templates-and-cloud-init.md) |
| "Nobody can approve it: tell an administrator" (nadie puede aprobarla: díselo a un administrador) | El único que podría decidir es quien la pidió, o nadie tiene ese permiso |
| "You already have 20 requests waiting" (ya tienes 20 peticiones en espera) | Espera una respuesta, o retira una |
| Se quitó la ficha de una máquina | La máquina se queda, con su último día. Se puede mantener hasta 90 días más, y alguien tiene que aprobarlo |
| Luis no ve la ficha | La ficha no es para un proyecto suyo, o no tiene el permiso sobre esa etiqueta |
| La máquina no terminó en su día | Un administrador de todo lo mira en **Rules** (reglas): puede que alguien haya puesto en pausa su final. O está [protegida](62-high-availability.md): entonces su final se dice, y no se hace |

> **Cuidado.** Lo que cambia *dentro* de los discos de una plantilla no se nota. Si actualizas el sistema de web-base, las siguientes máquinas lo tienen, y la ficha sigue sin decírtelo.

## Lo que no hace

- No borra lo que ha terminado. Una vez al mes un aviso dice que la máquina sigue ahí, y lo que cuestan sus discos si había un precio. La borras tú.
- No escribe a cada persona. Luis encuentra la respuesta en la página.
- El último día no va con una máquina a [otro nodo](61-moving-machines.md). Se dice antes de moverla, y allí sigue sin un final.
- Una ficha da una máquina. No hay ninguna que dé un contenedor, ni varias máquinas.

## Pruébalo

**1.** Quieres que ventas tenga una máquina de demostración cada día sin preguntarte, y nunca más de tres a la vez. ¿Qué creas?

<details><summary>Respuesta</summary>

Una ficha con **Is made at once if it fits in the limits**, para 1 día como mucho, y un proyecto con un límite de 3 máquinas. El límite es tu decisión, tomada una vez. La cuarta petición dice que no cabe.

Pero las máquinas que terminaron están apagadas, y no borradas, así que siguen contando. Tiene que hacerlo alguien que pueda borrarlas, o el cuarto día no hay sitio. **Operator** no puede borrar.

</details>

**2.** Luis deja la empresa el viernes, y borras su usuario. ¿Qué pasa con demo-1, que tenía hasta enero?

<details><summary>Respuesta</summary>

Sigue, y termina en su día. El final es del proyecto, y no de Luis. Sus peticiones que estaban en espera caducan: no hay nadie para usarlas. Da la máquina a otra persona con un rol sobre ella, o bórrala.

</details>

**3.** Una petición dice **Ready**, y Luis te cuenta que la máquina no funciona. ¿Qué miras primero?

<details><summary>Respuesta</summary>

Si está encendida. Está creada, y no arrancada. Después, cómo entra: si no escribió su clave SSH pública, solo tiene la pantalla de la máquina.

</details>

## Para saber más

- [Pedir máquinas](../../SELF-SERVICE.md): qué se anota, y cuándo. En inglés.
- [Reglas](73-rules.md): el final de una máquina es una, y ahí un administrador de todo las ve todas.
- [Consejos y costes](../../ADVICE.md): los precios, y cómo se cuenta el coste. En inglés.
- La parte siguiente trata de [varios nodos](60-several-nodes.md). Con uno solo, ve a [Cada día](70-every-day.md).
