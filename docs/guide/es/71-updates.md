<!-- made from 4b87f4bd, text d87543530d89 -->
# Actualizaciones

[English](../71-updates.md)

Al final de este capítulo podrás cambiar la versión de Oxhive con las máquinas en marcha, actualizar el Linux de un nodo sin sorpresas, y volver atrás si
algo no funciona. Necesitas un [nodo instalado](01-install.md).

El cambio de versión a mano, y el camino de vuelta, se probaron en Debian 13. El resto del capítulo no se probó aquí: viene de las páginas técnicas, que dicen cómo se comprobó.

## La idea: tres cosas que se actualizan por separado

Un nodo tiene tres capas que cambian a su propio ritmo, y lo que se para no es lo mismo.

![Si es solo Oxhive no se para ninguna máquina; si hay que reiniciar el nodo, vacíalo; QEMU espera hasta que se apaga cada máquina](img/71-what-stops.svg)

- **Oxhive.** Las máquinas son procesos separados de él. Puede reiniciarse, y no lo notan. La página desaparece unos segundos, y después todos los que la tenían abierta tienen que volver a iniciar sesión. Los scripts que usan un token de la API siguen.
- **QEMU**, el programa que ejecuta cada máquina. Una máquina encendida sigue con la versión con la que arrancó. Toma la nueva la próxima vez que arranca después de apagarse.
- **El Linux del nodo.** La mayor parte cambia sin parar nada. Un kernel nuevo necesita que se reinicie el nodo, y entonces sus máquinas se paran o [salen antes](63-maintenance.md).

> **Cuidado.** Las máquinas protegidas por la [alta disponibilidad](62-high-availability.md) necesitan que Oxhive vuelva en menos de unos 15 segundos. En las pruebas de las páginas técnicas una actualización tardó menos, y nadie lo notó. Si no quieres ningún riesgo, vacía antes el nodo.

## Antes de cualquier actualización

1. Lee lo que cambia en la versión nueva.
2. Mira que la última copia de seguridad de cada máquina sea buena, y que sabes dónde está la clave de recuperación.
3. Mira que ahora no vaya nada mal: *No problems found* (no se han encontrado problemas). Si no, después no sabrás qué lo rompió.
4. Con varios nodos, empieza por el que menos importa, y espera un día.
5. Con [discos replicados](../../REPLICATED.md) (en inglés), espera entre un nodo y el siguiente hasta que todos digan **Complete** (completo) en **Storage** (almacenamiento). El nodo que faltaba todavía está recibiendo lo que se perdió, y si se va también el siguiente, las máquinas pueden pararse.

## Paso a paso: actualiza Oxhive con la página

**Nodes** (nodos), **Updates** (actualizaciones) es la manera con más cuidado: comprueba quién hizo el paquete, guarda la versión anterior, cambia los servicios de uno en uno y vuelve atrás solo si alguno no está bien.

![Las máquinas funcionan todo el tiempo; primero cambian los servicios con root, después los módulos, el gestor de máquinas y el supervisor](img/71-one-by-one.svg)

Para eso el nodo tiene que confiar en una clave, y **con Oxhive todavía no viene ninguna**. Hasta que la haya, la página no acepta ningún paquete, y se hace [a mano](#a-mano-sin-la-página):

*This node trusts no key yet, so it cannot know who made a package, and it takes none. The key comes with the package of whoever publishes Oxhive; a key of your own goes in /etc/oxhive/update-keys.*

Dice que este nodo todavía no confía en ninguna clave, así que no puede saber quién hizo un paquete y no acepta ninguno; que la clave viene con el paquete de quien publica Oxhive, y que una propia va en esa carpeta.

Si [compilas Oxhive tú mismo](../../../packaging/README.md), puedes firmar tus paquetes con una clave propia. Se hace con [minisign](https://jedisct1.github.io/minisign/). Su parte pública va en todos los nodos, en un archivo `.pub` de `/etc/oxhive/update-keys`. La parte secreta se queda en el ordenador donde compilas, y nunca en un nodo.

1. **Choose a new version…** (elegir una versión nueva), y elige dos archivos a la vez: el paquete y su firma, `.minisig`. Todavía no se instala nada. El nodo comprueba quién lo firmó, que es más nuevo, que es para este ordenador y que hay sitio.
2. **Update this node…** (actualizar este nodo). La página muestra cada paso. Cuando se reinicia el propio Oxhive, te pide que vuelvas a iniciar sesión, y después sigue mostrándolos. También puedes cerrarla.
3. Termina con *Version … is working* (la versión … funciona), o con *Version … did not work, and … is back* (la versión … no funcionó, y ha vuelto …), y el motivo.

Si algo falla, se vuelven a poner los archivos de la versión anterior. Si se va la luz a la mitad, en el siguiente arranque queda entera una versión, nunca la mitad de cada una.

**Return to …** (volver a …) vuelve atrás más tarde. Antes dice qué máquinas tienen un ajuste que la versión anterior no conoce. Algunas versiones cambian el formato de los datos y no tienen vuelta atrás. La página lo dice antes de que empieces, y entonces el botón es **Update without a way back** (actualizar sin vuelta atrás).

### Varios nodos seguidos

**Update several nodes…** (actualizar varios nodos) hace lo mismo en cada nodo que administras desde aquí, y en este el último. Con **Empty each node first** (vaciar antes cada nodo), donde hay alta disponibilidad, sus máquinas salen antes. Se para en el primer problema: los que van después no se tocan. Entre nodos espera solo hasta que los discos replicados están en **Complete** (completo), y lo dice junto al nodo.

Un nodo cuya versión es `0.1.0+20261225.203127` o menor no puede recibir el paquete de otro nodo. Actualízalo una vez en su propia página. Desde entonces, **Update several nodes…** también sirve para él.

Esto solo se ha comprobado con nodos imitados, y no con reales.

## A mano, sin la página

Necesitas el paquete de la versión nueva, un archivo que termina en `.deb`, y el de la versión que tienes, que es tu camino de vuelta. Aquí nadie comprueba la firma por ti, así que tráelos solo de la página de la descarga.

**1.** Apunta la versión que tienes:

```sh
dpkg-query -W oxhive
```

Es un número como `0.1.0+20261225.154233`: la versión del programa, y el día y la hora de su último cambio, en UTC. Una más nueva es siempre mayor.

**2.** Lleva el paquete al nodo, desde tu ordenador, [por SSH](01-install.md#una-terminal-en-el-nodo):

```sh
scp oxhive_NEW_amd64.deb root@192.0.2.10:
```

**3.** Instálalo, en el nodo. El `./` tiene que estar.

```sh
apt install ./oxhive_NEW_amd64.deb
```

Cambian los programas, y después se reinician todos los servicios a la vez. La página deja de responder unos segundos. Las máquinas siguen. Si `apt` dice *oxhive is already the newest version* (oxhive ya es la versión más nueva), es la misma que tienes, y no hace nada.

**4.** Compruébalo:

```sh
dpkg-query -W oxhive
oxhive status
```

Todos los servicios tienen que estar `running` (en marcha). Después inicia sesión en la página, que vuelve a pedir tu contraseña: *No problems found*, y las máquinas están encendidas.

Si el servicio estaba parado antes, sigue parado después. Tus archivos de `/etc/oxhive` no se cambian sin preguntar.

### Vuelve atrás

Instala el paquete de antes, con el número que apuntaste. `apt` dice que Oxhive se va a *DOWNGRADED* (bajar de versión). En un script con `-y`, se niega a hacerlo sin `--allow-downgrades`:

```sh
apt install --allow-downgrades ./oxhive_0.1.0+20261225.154233_amd64.deb
```

En la prueba había una máquina encendida, a la ida y a la vuelta, y su proceso fue el mismo todo el tiempo. No tenía ningún sistema dentro.

Funciona si la versión antigua puede leer los datos de la nueva. Cada paquete dice qué formato de datos escribe, pero por este camino nadie lo comprueba. Por eso lees antes lo que cambia. Si la antigua no arranca, su mensaje nombra el archivo que no entiende: vuelve a instalar la nueva, y no se pierde nada.

## El Linux del nodo

El nodo instala solo las correcciones de Debian, una vez al día: las de seguridad, y las revisiones de la misma versión que
Debian hace cada pocos meses, que traen las de QEMU. Nunca cambia a otra versión de Debian, nunca reinicia el nodo, y no toca las máquinas que
están encendidas. [How it should be](74-how-the-node-should-be.md) (cómo debería estar) dice si lo sigue haciendo. Lo que hizo está en `/var/log/unattended-upgrades`.

Para hacerlo ahora, o a mano:

```sh
apt update
apt upgrade
```

Después pregunta si quiere que lo reinicien. Este archivo existe si lo quiere:

```sh
cat /var/run/reboot-required
```

Si existe, no lo reinicies enseguida. Con varios nodos, [vacíalo](63-maintenance.md), reinícialo, espera a que esté bien, y sigue con el siguiente. Con un solo nodo, elige una hora, avisa a la gente, y reinícialo en orden con `systemctl reboot`: sus máquinas se apagan, y vuelven las que arrancan con el nodo.

**QEMU en varios nodos.** Una máquina encendida se mueve a un nodo con la misma versión de QEMU o con una posterior, nunca a una anterior. Así que actualiza los nodos uno a uno: vacía uno, actualízalo, lleva máquinas a él, y sigue con el siguiente. Antes de que una máquina vaya a uno ya actualizado, la página dice que no puede volver hasta que se actualice también este. Una máquina con **All that this node has** (todo lo que tiene este nodo) como [clase de procesador](10-machines.md#clase-de-procesador) necesita exactamente la misma versión, así que apágala para esto. Hoy hay una excepción: una máquina que funciona con el QEMU 10.0.13 de Debian 13 no puede ir al 11.1, por un fallo conocido de QEMU, y la página lo dice antes. Apágala una vez, y arráncala en el nodo actualizado. Las revisiones de una misma versión de Debian no la cambian: en Debian 13 es siempre la 10.0. Otra versión de Debian sí. Las máquinas toman la versión nueva cuando se apagan y se arrancan. No basta con reiniciar desde dentro, porque su proceso es el mismo.

## Cada cuánto

- **La seguridad del Linux del nodo**: en días.
- **Oxhive**: cuando haya algo que necesites, y al menos cada pocos meses. Un salto de muchas versiones es más difícil de examinar si algo falla.
- **El sistema de dentro de cada máquina** no lo toca nada de esto. Se actualiza desde dentro, como cualquier ordenador. Haz antes una [instantánea](24-snapshots.md).

## Todas las funciones y todos los ajustes

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Updates** | La versión, la que está lista, y la última actualización paso a paso | Administrador | `GET /updates` |
| **Choose a new version…** | Sube el paquete y su firma, y los comprueba | Administrador | `PUT /updates/package` |
| **Discard** (descartar) | Quita el que se subió | Administrador | `DELETE /updates/package` |
| **Update this node…** | Cambia la versión | Administrador | `POST /updates/start` |
| **Return to …** | La versión anterior | Administrador | `POST /updates/back` |
| **Update several nodes…** | Uno detrás de otro | Administrador, solo en su propia página | `POST /updates/nodes` |
| **Stop after this node** (parar después de este nodo) | No sigue con el siguiente | El mismo | `DELETE /updates/nodes` |

| Manera | Comprueba la firma | Vuelve atrás solo | Los servicios de uno en uno | Necesita una clave |
|---|---|---|---|---|
| `apt install` | No | No | No, todos a la vez | No |
| La página | Sí | Sí | Sí | Sí |

## Qué puede ir mal

| Lo que dice | Qué es | Qué hacer |
|---|---|---|
| *Session expired* (la sesión ha caducado), después de una actualización | Oxhive se reinició, y eso termina todas las sesiones | Vuelve a iniciar sesión. Es la misma contraseña |
| *This node is not updated from here* (este nodo no se actualiza desde aquí) | El servicio que cambia la versión no está en marcha | `systemctl enable --now oxhive-update`, o usa `apt` |
| *This node trusts no key yet…* | Lo de arriba | Usa `apt`, o una clave propia |
| *Both files are needed: the one that ends in .deb and the one that ends in .minisig* (hacen falta los dos archivos: el que termina en .deb y el que termina en .minisig) | Solo se eligió uno | Elige los dos a la vez |
| *Version … did not work, and … is back* | Volvió atrás solo | No hay nada roto. Lee el motivo, y cuéntalo |
| *The update did not go well and needs a person* (la actualización no salió bien y necesita a una persona) | Tampoco pudo volver atrás | Las máquinas siguen. **Open logs** (abrir los registros), o instala a mano una versión con `apt` |
| Una máquina espera, con el motivo de que esta versión no entiende sus ajustes | Volviste atrás, y esa máquina tiene algo más nuevo | Vuelve a instalar la versión más nueva. La máquina está como estaba |
| El servidor no arranca, y nombra un archivo | La versión antigua no entiende los datos de la nueva | Vuelve a instalar la nueva |

*This node is not updated from here* es lo que respondió aquí `GET /updates`, en un nodo sin ese servicio:

```json
{"message":"the service that updates the node (oxhive-update) is not running","running":"0.1.0","state":"absent"}
```

## Pruébalo

**1.** Es viernes a las seis. La versión nueva tiene algo que quieres. ¿La instalas?

<details><summary>Respuesta</summary>

Seguramente iría bien, y las máquinas no se pararían. Pero si no va bien, no hay nadie hasta el lunes. El martes por la mañana está la misma actualización y hay más gente. La excepción es una corrección de seguridad urgente.

</details>

**2.** Actualizaste QEMU con `apt` hace dos semanas y quieres que lo use `web`. `web` no se puede parar de día. ¿Qué haces?

<details><summary>Respuesta</summary>

Apágala y arráncala, una noche: es menos de un minuto. Reiniciarla desde dentro no lo hace. Y moverla en marcha a otro nodo tampoco sirve, porque los dos extremos necesitan la misma versión.

</details>

**3.** Después de una actualización, una máquina está apagada. ¿Fue la actualización?

<details><summary>Respuesta</summary>

Quizá no: una actualización no toca las máquinas, y una puede pararse sola en ese momento. Mira la hora en **Tasks** (tareas) y en su registro antes de decidir. [Encontrar un fallo](80-find-a-fault.md) tiene el camino.

</details>

## Para saber más

- [Actualizar sin parar las máquinas](../../UPDATES.md): cada paso, los cortes de luz, el formato de los datos, y lo que todavía no está demostrado. En inglés.
- [El paquete](../../../packaging/README.md): qué instala y dónde. En inglés.
- El capítulo siguiente, [Automatizar](72-automation.md).
