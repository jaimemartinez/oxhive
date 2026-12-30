<!-- made from 417a6a8e, text f62de4804c0e -->
# Un contenedor o una máquina

[English](../19-container-or-machine.md)

Al final de este capítulo sabrás elegir entre un contenedor y una máquina para cada cosa que quieras ejecutar, y decir por qué. Necesitas
saber qué es cada uno: [Las ideas](00-ideas.md), y mejor si ya has creado uno de cada: [La primera máquina](02-first-machine.md) y
[Contenedores](18-containers.md).

## La diferencia que decide

Una máquina trae su propio **kernel**, la parte del sistema que habla con el hardware y mantiene separados los programas. Un contenedor no tiene:
sus programas le piden todo al kernel del nodo.

![Una máquina tiene un kernel propio y un ordenador virtual antes del nodo. Un contenedor le pide al kernel del nodo por una lista de llamadas](img/19-what-is-in-the-way.svg)

De ahí sale casi todo lo demás:

- Un contenedor no tiene un segundo sistema que arrancar ni que mantener en memoria. Arranca antes y ocupa menos.
- Solo puede ejecutar programas para Linux, y solo con el kernel que tenga el nodo.
- Quien encuentra un fallo del kernel y está dentro de un contenedor está a un paso del nodo. Desde una máquina, primero tiene que romper el
  kernel de ella, o el ordenador virtual, y después el nodo.
- Una máquina en marcha se puede llevar a otro nodo, porque todo lo que es está en su memoria y en su disco. Parte de lo que es un contenedor vive
  en el kernel de su nodo.

## Cuatro preguntas

![Cuatro preguntas llevan a una máquina si necesita su propio kernel, no es de confianza o debe ir a otro nodo, y si no, a un contenedor](img/19-decide.svg)

Hazlas en este orden, y para en el primer sí.

1. **¿Necesita Windows, o su propio kernel?** Windows, BSD, una VPN que carga un módulo, o un programa que crea contenedores por su cuenta: una
   máquina.
2. **¿Es de alguien en quien no confías?** Un programa que no elegiste, un cliente que tiene la contraseña de administrador, estudiantes que
   practican: una máquina. Un contenedor mantiene separadas las cosas que son tuyas. No está hecho para resistir a quien ataca desde dentro.
3. **¿Tiene que ir a otro nodo cuando falle este?** Los contenedores no se mueven entre nodos, y la alta disponibilidad no se ocupa de ellos. Si nadie
   puede esperar a que se restaure una copia de seguridad, una máquina.
4. **¿Es un programa con una imagen, o un Linux pequeño?** Un contenedor.

Si aún dudas, una máquina. Puede hacer todo lo que hace un contenedor, y cuesta algo más de memoria.

## Uno al lado del otro

| | Contenedor | Máquina |
|---|---|---|
| Sistemas | Programas de Linux; valen por igual Debian, Alpine y otros | Cualquiera |
| Empieza con | Una imagen descargada | Un instalador o una [plantilla](11-templates-and-cloud-init.md) |
| Memoria | La que usan sus programas, hasta su límite | La que usan sus programas y su propio sistema |
| Cambiar procesador y memoria en marcha | Sí | Sí, con [límites](12-change-while-running.md) |
| Pantalla | No. Terminal y salida | Pantalla, teclado y terminal |
| Carpetas del nodo | No. Volúmenes | [Sí](17-folders-of-the-node.md) |
| Redes y cortafuegos | NAT con puertos publicados, y las redes con sus reglas | Lo mismo |
| Instantánea | De su disco, sin los volúmenes, y vuelve parado | [De sus discos](24-snapshots.md) |
| Copias de seguridad | El mismo repositorio y las mismas automáticas. Sin sus secretos | El mismo repositorio, con reglas propias si quieres |
| Pruebas automáticas de las copias, señales de un ataque | No | [Sí](34-after-an-attack.md) |
| Moverse a otro nodo | No | [Sí, en marcha](61-moving-machines.md) |
| Alta disponibilidad | No | [Sí](62-high-availability.md) |
| [Proyectos](51-projects.md) | Cuenta en ellos. Lo crea un administrador | Las crea la gente del proyecto |

## Cinco casos

**Una web y su base de datos, para una oficina pequeña.** Dos contenedores, como en [el capítulo anterior](18-containers.md). Sus autores publican
imágenes, son de Linux y, si el nodo se rompe, la oficina puede esperar a que se restaure una copia. Si no pudiera esperar, la respuesta cambiaría.

**El programa de contabilidad, que solo funciona en Windows.** Una máquina. Ya lo dice la primera pregunta.

**La base de datos que necesita toda la empresa.** Una máquina. La pregunta no es si cabe en un contenedor, porque cabe. Es qué pasa la noche en que
falla el nodo: con [alta disponibilidad](62-high-availability.md), una máquina arranca en otro sitio sin ti.

**Algo de Internet que quieres probar.** Una máquina, en una red desde la que no llegue a nada tuyo. Haz antes una instantánea, y bórralo todo después.

**Diez servicios pequeños: nombres, un calendario, notas.** Contenedores. Diez máquinas mantendrían diez sistemas en memoria, y tendrías que actualizar los
diez.

### Los dos a la vez

Pueden estar en la misma red, y una regla puede hablar de los dos. Un diseño habitual tiene la web en un contenedor y la base de datos en una máquina que se
mueve a otro nodo si el suyo falla. La web se vuelve a crear desde su imagen en minutos. Los datos son lo que no se puede volver a crear.

> **Cuidado.** Para que esto sirva cuando algo falle, la red tiene que llegar a los dos nodos ([Redes entre nodos](42-networks-between-nodes.md)), y
> alguien tiene que volver a crear el contenedor en el otro nodo.

### Contenedores dentro de una máquina

Si ya usas Docker o Kubernetes, ponlos en una máquina Linux y no en el nodo: Docker cambia el cortafuegos del nodo, y eso corta la salida de los
contenedores de Oxhive. Dentro de una máquina hacen lo de siempre, y la máquina se mueve y se copia como cualquier otra. A cambio, Oxhive ve una máquina y no
lo que hay dentro: el uso, los avisos y las reglas son de la máquina.

## Si elegiste mal

No hay un botón que convierta uno en otro. Lo que se lleva de un lado a otro son los datos:

1. Crea el otro, al lado del primero.
2. Saca los datos con la orden propia del programa, como el volcado de una base de datos. No copies los archivos de una base de datos que está en marcha.
3. Ponlos en el nuevo, y pruébalo con el antiguo todavía ahí.
4. Cambia por dónde se llega a él: la regla, el puerto publicado o el nombre.
5. Apaga el antiguo, déjalo unos días, y bórralo.

## Qué puede ir mal

| Qué pasa | Por qué | Qué hacer |
|---|---|---|
| Un programa de un contenedor dice `Operation not permitted` (operación no permitida) | Le pide al kernel algo que no está en la lista, como montar un disco o cargar un módulo | Usa una máquina. La lista no se abre para un contenedor |
| Quiere un dispositivo del nodo, como una tarjeta gráfica, y no aparece ninguno | Los contenedores no reciben los dispositivos del nodo | Pon ese programa en una máquina y [dale el dispositivo](26-devices.md) |
| El diálogo que vacía un nodo nombra contenedores que se quedan | No se mueven | Apágalos antes de apagar el nodo: [Mantenimiento](63-maintenance.md) |
| El nodo falló, sus máquinas arrancaron en otro, y los contenedores no | La alta disponibilidad no se ocupa de ellos | Restaura sus copias en otro nodo: [Restaurar](31-restore.md) |
| `free` dentro de un contenedor muestra mucha más memoria de la que tiene | Muestra la del nodo | Mira **Use** (uso) en su página |

## Pruébalo

**1.** Una escuela quiere dar a cada estudiante un Linux donde sea administrador. ¿Contenedor o máquina?

<details>
<summary>Respuesta</summary>

Una máquina. Un contenedor de sistema daría a cada uno un Linux, y ocuparía menos. Pero antes va la segunda pregunta: los administradores de dentro son
personas que no elegiste, y están ahí para probar cosas. Diez máquinas iguales salen de [una plantilla](11-templates-and-cloud-init.md).

</details>

**2.** Una aplicación se publica como imagen, y la tienda cierra si se para una hora. Hay tres nodos. ¿Qué haces?

<details>
<summary>Respuesta</summary>

La tercera pregunta dice máquina: una máquina Linux con alta disponibilidad, y la imagen funcionando dentro, por ejemplo con Docker. Conservas la imagen, y
la máquina es lo que arranca en otro nodo.

</details>

**3.** Toma tres cosas que ejecutas hoy, y hazte las cuatro preguntas con cada una. ¿Cuál no estaba donde la pondrían las preguntas?

<details>
<summary>Respuesta</summary>

Esta es tuya. Si encuentras una, mira qué pregunta decide. Las dos primeras tratan de lo que se puede hacer y de lo que es seguro, y merecen un cambio. Si
solo es la cuarta, el cambio ahorra memoria, y no hay prisa.

</details>

## Para saber más

- [Contenedores](../../CONTAINERS.md): qué los separa del nodo, y sus límites conocidos. En inglés, como todas las páginas técnicas.
- [Alta disponibilidad](../../HA.md) y [límites conocidos](../../LIMITS.md).
- Capítulo siguiente: [Las ideas del almacenamiento](20-storage-ideas.md).
