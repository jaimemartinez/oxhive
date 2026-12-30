<!-- made from 0b1a7c77, text fe12ff7a3fd6 -->
# La página

[English](../03-the-page.md)

Al final de este capítulo encontrarás cualquier cosa en la página de Oxhive sin tener que buscarla, también solo con el teclado, y
sabrás qué significan sus marcas. Necesitas tenerlo [instalado](01-install.md). Las imágenes muestran unas pocas máquinas, como verás en
la tuya cuando hayas [creado las primeras](02-first-machine.md).

La página está en inglés. Por eso los nombres de los botones aparecen aquí como los verás en ella, con su significado la primera vez, y
las fotos de la página también están en inglés.

## Cómo está organizada

![Arriba, la búsqueda, las tareas y tú. A la izquierda, el menú y las máquinas. En el centro, qué va mal, qué queda libre y todas las máquinas](img/03-parts.svg)

El menú es siempre el mismo. No cambia según lo que estés mirando, así que cada cosa está donde estaba ayer. Tiene tres grupos,
separados por un pequeño espacio:

- Lo que usan las máquinas: **Storage** (almacenamiento), **Networks** (redes) e **Images** (imágenes).
- Lo que las protege: **Backups** (copias de seguridad), **Availability** (disponibilidad) y **Alerts** (avisos).
- La propia instalación: **Nodes** (nodos) y **Users** (usuarios).

Encima está **Overview** (resumen), la primera página. Debajo están tus máquinas. Las páginas que se consultan juntas comparten una entrada
y son pestañas en la parte de arriba: en **Nodes** también encuentras la capacidad, la colocación, el clúster, los servicios, las
actualizaciones, los registros y el certificado.

Solo ves lo que tu usuario puede ver. Si este capítulo nombra algo que no tienes, no es un fallo: lo tiene alguien con más permisos.

## La primera página responde a una pregunta

¿Está todo bien?

![La primera página: ningún problema encontrado, dos consejos, cada uno con su botón, y después lo que queda libre en el nodo y las máquinas](../img/03-overview.png)

El título es la respuesta. Puede decir **1 problem** (1 problema), **2 things to look at** (2 cosas que mirar) o **No problems found** (no se
encontraron problemas). Nunca dice que todo está bien, porque nadie puede saberlo: dice que buscó y no encontró nada. Si no puede
preguntar al nodo, dice **Not known now** (ahora no se sabe), y lo que ves es cómo estaba antes.

Debajo del título, cada asunto tiene una línea que dice qué pasa, y un botón. El botón es la solución, o su primer paso. Los que solo son
consejos tienen **Not now** (ahora no), que los aparta en este navegador.

Después viene lo que queda libre: procesador, memoria y almacenamiento. Cada cifra es un enlace a la página que la explica. A continuación,
todas las máquinas.

### Las marcas

La forma lo dice igual que el color, y siempre hay al lado una palabra o un número.

| Marca | Significa |
|---|---|
| Disco verde | **Running** (en marcha) |
| Círculo vacío | **Stopped** (parada). No es un fallo. Junto a un consejo significa lo mismo: no hay nada roto |
| Dos barras | En pausa |
| Rombo rojo | Un problema: algo no funciona o se va a perder |
| Triángulo ámbar | Algo que conviene mirar cuando puedas |
| Círculo de trazos | No se sabe: el nodo no responde |
| Un anillo que gira | En camino |

El número junto a una entrada del menú dice cuántas cosas te necesitan ahí.

## La lista de máquinas

Haz clic en el nombre de una columna para ordenar por ella, y otra vez para invertir el orden. **Filter** (filtrar) busca en el nombre, el
número, las etiquetas, el estado y la dirección. Los botones de arriba dejan solo algunas: **On** (encendidas) las que están en marcha o en
pausa, **Off** (apagadas) las que están paradas, **With problems** (con problemas) y otros. Cada máquina está en uno de ellos, y solo en uno.

Todas las acciones de una máquina están en el botón de tres puntos de su fila, y también al hacer clic en la fila con el botón derecho. Una
máquina apagada tiene un botón para arrancarla, sin abrir nada.

Para actuar sobre varias a la vez, márcalas. Aparece una barra con **Start** (arrancar), **Shut down** (apagar), **Force stop…** (forzar la
parada) y **Tags…** (etiquetas). Si solo algunas pueden hacerlo, el botón dice cuántas.

Lo que no se puede hacer ahora no se esconde. Está en gris, y el motivo está escrito encima.

### La lista de la izquierda

Tiene las mismas máquinas, para pasar de una a otra. **Find a machine** (buscar una máquina) la filtra, y el botón de al lado elige cómo se
agrupan: por nodo, por etiqueta, por estado o de ninguna manera. En la primera página está plegada, porque las máquinas ya están en el
centro. Haz clic en su título para desplegarla, y Oxhive recuerda lo que elegiste.

## La búsqueda: una tecla para todo

Pulsa `Ctrl` y `K`; en un Mac, `Cmd` y `K`. Escribe unas letras.

![Con "back web" escrito, la búsqueda deja una sola acción: hacer ahora una copia de seguridad de la máquina web](../img/03-search.png)

Encuentra máquinas, páginas y acciones, con sus nombres en inglés. "web" da la máquina y lo que se puede hacer ahora con ella, así que
`Ctrl+K`, "back web", `Enter` hace una copia de seguridad sin tocar el ratón. También conoce otros nombres: "smart" encuentra la salud de las
unidades, y "datastore" encuentra **Storage**.

Entre resultados iguales, va primero lo que usaste hace menos. Lo que haría perder algo está aparte, al final, bajo **With loss** (con
pérdida), y `Enter` nunca lo hace si no has bajado tú hasta ahí.

## Las tareas: qué está pasando y quién lo hizo

Lo que tarda no te detiene. Lo pides, sigue solo y puedes cerrar la página. El botón **Tasks** (tareas), arriba, te lo cuenta desde cualquier página. En el menú, **Tasks** dice cuántas hay en marcha, y nada cuando no hay ninguna.

![La página de tareas. Arriba, una descarga y una máquina que llega de otra plataforma, con por dónde van y lo que les queda, y una que espera su turno. Debajo, lo que terminó](../img/03-tasks.png)

- Mientras hay algo en curso, el botón dice qué es y por dónde va.
- Si algo falla, el botón lo dice hasta que lo mires.
- Dentro, cada línea tiene lo que se hizo, quién lo pidió y cuándo. Si falló, tiene el motivo, y **Try again** (volver a intentar) donde tiene sentido.
- El trabajo que se puede detener tiene **Cancel** (cancelar).

La página las tiene en dos partes. **Going on now** (en marcha ahora) dice de cada una qué es y de qué máquina, de dónde viene o adónde va, cuánto lleva, a qué velocidad y
lo que le queda. El tiempo que queda solo se dice cuando el ritmo se conoce y es estable: una cifra que salta no ayuda a nadie. Lo que espera su turno dice a qué espera, y va debajo. **Ended** (terminadas) es el resto.

Haz clic en una y se abre ella sola, con una dirección que puedes enviar a alguien: su motivo si falló y qué hacer, la máquina de la que trata o la que creó,
quién la pidió, cuándo empezó y cuánto tardó. Quien no puede ver una máquina no conoce su nombre por ahí.

**Show all** (mostrar todo), en el botón, abre esa página, con las alertas de ese tiempo entre lo que se hizo. **Last night** (anoche) deja de 18:00 a 9:00, y **Last 24 hours** (últimas 24 horas), un día entero. Oxhive recuerda ahí las últimas 200 acciones. Para saber quién hizo algo hace meses está
el [registro de auditoría](54-audit.md).

## La página de una máquina

Haz clic en una máquina. En el centro están su pantalla y cuánto usa. A la derecha está todo lo que tiene, cada parte con su botón: el
hardware, los discos, las instantáneas y las copias de seguridad.

El botón de arriba es lo que se suele hacer en su estado: **Shut down** si está encendida, **Start** si está apagada. Los demás están en los
tres puntos de al lado. Cuando está apagada, el lugar de la pantalla dice por qué: quién la apagó y cuándo, o que se paró sola.

[La primera máquina](02-first-machine.md) usa esta página paso a paso, y [Máquinas](10-machines.md) la explica entera.

## Con varios nodos

La página de un nodo puede mostrar otros, si ellos lo permiten. Entonces las máquinas se agrupan por nodo, y las páginas que tratan de un solo
nodo dicen de cuál, arriba, con el selector en el mismo lugar. Al cambiar de página se conserva el nodo. [Varios nodos](60-several-nodes.md)
explica cómo unirlos.

## En un teléfono

Es la misma página. El menú está detrás del botón de arriba a la izquierda, y las tablas dejan las columnas que más importan. La pantalla de
una máquina se maneja con el dedo, y tiene un teclado propio para las teclas que un teléfono no tiene.

## Tu cuenta

Haz clic en tu nombre, arriba a la derecha, y luego en **My account** (mi cuenta). Ahí cambias tu contraseña, activas el segundo factor, añades
llaves de acceso, creas tokens para los scripts y ves tus últimos inicios de sesión. Si alguno no es tuyo, cambia la contraseña: eso cierra todas
tus demás sesiones.

## Todas las teclas

| Teclas | Qué hacen |
|---|---|
| `Ctrl+K`, o `Cmd+K` | Buscar máquinas, páginas y acciones |
| `Alt+N` | Máquina nueva |
| `Alt+A` | Todas las tareas |
| Flechas, `Enter` | Moverse por la búsqueda y los menús, y elegir |
| `Home`, `End` (`Inicio`, `Fin`) | Primero y último de un menú |
| `Esc` | Cerrar lo que está abierto: un diálogo, un menú, la búsqueda, las tareas |
| `Tab` | Campo o botón siguiente. El primero de la página es **Skip to the page** (ir a la página), que salta el menú |

Dentro de la pantalla de una máquina las teclas son para la máquina, así que estas no hacen nada ahí. [La pantalla y el
teclado](14-screen-and-keyboard.md) dice cómo salir de ella.

## Todas las páginas

| Entrada | Pestañas | Para |
|---|---|---|
| **Overview** | Overview, Catalogue (catálogo), Rules (reglas) | Saber si algo va mal, y ver todas las máquinas. [Pedir una máquina](56-a-catalogue-of-machines.md) de una lista, y [lo que se hace solo](73-rules.md), a una hora o cuando pasa algo |
| **Storage** | Storage, Drives (unidades) | [Dónde están los discos](21-locations.md) y la [salud de las unidades](23-health-of-the-drives.md) |
| **Networks** | Networks, Map (mapa) | [Quién llega a quién](40-network-ideas.md), y [qué pasa por cada cable](46-map-of-the-networks.md) |
| **Images** | Installation discs (discos de instalación), Container images (imágenes de contenedor), Disk images (imágenes de disco) | Discos desde los que instalar, imágenes de contenedores y [discos de otras plataformas](16-import.md) |
| **Backups** | Backups, Other sites (otros sitios) | [Copias](30-backups.md), restaurar, y [otro sitio](33-another-site.md) |
| **Availability** | | [Qué le pasa a una máquina si se pierde su nodo](62-high-availability.md) |
| **Alerts** | | Qué va mal, y [a quién se avisa](70-every-day.md) |
| **Tasks** | | Lo que Oxhive está haciendo y lo que hizo |
| **Nodes** | Nodes, Capacity (capacidad), Placement (colocación), Cluster (clúster), Services (servicios), Devices (dispositivos), How it should be (cómo debería estar), UPS (SAI), Updates (actualizaciones), Logs (registros), Certificate (certificado) | [Cada nodo](60-several-nodes.md), sus [dispositivos](26-devices.md), lo que queda libre, [qué máquinas van juntas o separadas](../../BALANCE.md), [cómo debería estar su sistema](74-how-the-node-should-be.md), su [batería](70-every-day.md#cuando-se-va-la-corriente-un-sai), su versión y sus mensajes |
| **Users** | Users, Roles and groups (roles y grupos), Company account (cuenta de empresa), Directory (directorio), Remote access (acceso remoto), Audit (auditoría) | [Las personas](50-people-and-roles.md), y lo que hizo cada una |
| **My account** | | Tu contraseña, segundo factor, llaves de acceso y tokens |

## Cuando algo no va bien

| Dice | Qué significa y qué hacer |
|---|---|
| **Not known now**, y "This is how it was at …" (así estaba a las …) | El navegador no llega al nodo. Lo que ves es antiguo. La página lo intenta sola; **Try now** (intentar ahora) no espera |
| "The server is taking long to answer. What is shown may be a little old." (el servidor tarda en responder; lo que se muestra puede ser algo antiguo) | Responde, pero tarde. Mira su procesador y sus unidades |
| "There is no node where you can create a machine now" (ahora no hay ningún nodo donde puedas crear una máquina) | Tu usuario no puede crear máquinas, o no responden los nodos donde sí puede |
| "No match" (nada coincide) a la izquierda, o "No machine matches" (ninguna máquina coincide) | Todavía hay un filtro escrito. Bórralo |
| **Off** (apagado) junto a **Alerts** | El servicio que vigila no está en marcha. Su página dice cómo activarlo |
| "There are no machines that you can use yet. An administrator can give you access to them." (todavía no hay máquinas que puedas usar; un administrador puede darte acceso) | Tienes un usuario y ningún permiso. Pídelos |
| La página te pide que vuelvas a iniciar sesión | La sesión terminó, o se reinició el servicio. Eso no afecta a las máquinas |

## Pruébalo

**1.** Sin el ratón, abre la salud de las unidades.

<details><summary>Respuesta</summary>

`Ctrl+K`, escribe "smart" o "drives", `Enter`.

</details>

**2.** Ves un botón en gris y no sabes por qué. ¿Dónde está el motivo?

<details><summary>Respuesta</summary>

En un menú, escrito justo encima. Si el botón está fuera de un menú, deja el puntero sobre él, o llega a él con `Tab`.

</details>

**3.** Una máquina estaba apagada esta mañana y nadie sabe por qué. ¿Dónde miras primero?

<details><summary>Respuesta</summary>

En su propia página, en el lugar de la pantalla. Dice quién lo pidió y cuándo, o que se paró sola. Si fue hace mucho, en el [registro de
auditoría](54-audit.md).

</details>

## Para saber más

- [Máquinas](10-machines.md), la parte siguiente.
- [La interfaz web](../../INTERFACE.md): por qué la página es como es. Para quien quiera cambiarla. Está en inglés.
