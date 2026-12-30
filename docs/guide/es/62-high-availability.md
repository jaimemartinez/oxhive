<!-- made from 446528ea, text a87733f7c700 -->
# Alta disponibilidad

[English](../62-high-availability.md)

Al final de este capítulo podrás hacer que una máquina arranque sola en otro nodo cuando se pierde el suyo, saber antes del fallo si
funcionaría, y decidir qué máquinas no deberían tenerla. Necesitas [varios nodos](60-several-nodes.md), y una [ubicación](22-network-drives.md) que compartan.

Aquí se probó con tres nodos en un solo ordenador: perder uno, perder dos, y traerlos de vuelta. No se probó con servidores separados, con una unidad de red, ni cortando la corriente de verdad.

## La idea: es un reinicio, no una segunda copia

Una máquina protegida funciona en un nodo, como cualquier otra. Si se pierde ese nodo, otro arranca la máquina desde sus discos. Para la máquina es como un corte de luz: lo que todavía no había
escrito se pierde, y sus programas vuelven a arrancar.

Así que sirve para un servidor que se rompe a las tres de la mañana. No ayuda con un programa que se cuelga, una actualización que sale mal, o un archivo borrado. Para eso hacen falta [avisos](70-every-day.md), [instantáneas](24-snapshots.md) y [copias de seguridad](30-backups.md).

### Por qué tres nodos

Un nodo que no responde puede estar apagado, o puede estar trabajando con la red cortada. Desde fuera se ven igual. Si otro nodo arrancara sus máquinas y fuera el segundo caso, dos máquinas escribirían en el mismo disco, y lo destruirían.

Lo que lo resuelve es una mayoría. Cada nodo que vota cuenta con cuántos puede hablar.

![East se queda aislado: north y south son dos de tres y arrancan sus máquinas, y east las termina él mismo](img/62-majority.svg)

- Con **tres** nodos que votan, se puede perder uno.
- Con **cinco**, se pueden perder dos.
- Con **dos**, ninguno. Si se pierde cualquiera, el otro no tiene mayoría, y las máquinas protegidas se paran. Es peor que no protegerlas.

El tercer nodo puede ser pequeño. Está ahí para votar, y no necesita tener máquinas. Y con dos nodos, el tercer voto no tiene por qué ser un nodo.

### Con dos nodos: un tercer voto

Algo que no es ninguno de los dos nodos tiene el voto que decide. Hay dos maneras, y basta con una:

| | La unidad que comparten los dos | Un testigo |
|---|---|---|
| Qué es | Un archivo en una [ubicación](22-network-drives.md) de NFS 4 que tienen los dos nodos | `oxhive-witness`, un programa muy pequeño en otro ordenador: una Raspberry Pi, un NAS que ejecute contenedores, un servidor virtual alquilado |
| Qué hay que comprar | Nada: los discos de las máquinas ya están ahí | Nada, si hay algún ordenador que esté siempre encendido |
| Cuándo elegirlo | Casi siempre | Si la unidad no es de NFS 4, o está dentro de uno de los dos nodos |

Cuando los dos nodos dejan de oírse, solo uno consigue ese voto. Ese sigue, y el otro termina sus máquinas protegidas, como en un clúster de tres. Si falla lo que tiene el tercer voto y los
nodos se oyen, no se para nada. Puede fallar **uno** de los tres, y no dos: si la unidad tiene el voto y está apagada, perder un nodo para las máquinas protegidas.

Para elegirlo, abre **Cluster** en cualquiera de los nodos, con los dos encendidos. **Third vote** (tercer voto) dice qué pasa sin él, y ofrece la unidad con un botón. Para un testigo, instálalo en el otro ordenador como dice
[el documento del clúster](../../MEMBERS.md#the-witness) (en inglés), pídele un código, y pégalo en **Use a witness…** (usar un testigo).

> **Cuidado.** El tercer voto tiene que fallar aparte de los nodos. Una unidad que sirve uno de ellos, o un testigo dentro de una máquina suya, se pierde con ese nodo, y entonces no decide nadie.

En las pruebas, un nodo con la unidad en NFS perdió la corriente y su máquina funcionó en el otro después de 92 a 114 segundos. Casi todo eso es el servidor, que guarda el disco cerrado durante 90. El testigo puede estar lejos: hasta un cuarto de segundo entre ida y vuelta.

Si más adelante añades un tercer nodo, ocupa él solo el lugar de ese voto. Si vuelves a dos, el voto vuelve.

### Qué hace el nodo que se queda aislado

Una máquina protegida funciona en préstamo. Su nodo renueva el préstamo cada pocos segundos, y si no puede, termina la máquina **antes** de que otro pueda arrancarla.

![Un nodo pierde la red, termina su máquina entre los segundos 17 y 20, y otro puede arrancarla desde el segundo 22](img/00-node-lost.svg)

Los segundos se cuentan desde la última renovación, y no desde el fallo. El préstamo dura 20 segundos. El nodo termina la máquina en el segundo 17, y en el segundo 20 está muerta. Otro nodo puede arrancarla desde el segundo 22, nunca antes.

> **Cuidado.** Este es el precio: una máquina protegida se termina si su nodo pierde a los demás, aunque el propio nodo esté bien. Si el clúster entero pierde su mayoría, todas las máquinas protegidas se paran hasta que vuelva. Las máquinas que no están protegidas siguen.

### Qué máquinas proteger

![Tres preguntas: si basta con un minuto o dos apagada, si puede pararse cuando su nodo se queda aislado, y si sus discos están compartidos](img/62-protect-it.svg)

Una máquina que ya tiene su propia manera de sobrevivir, como dos servidores de directorio o una base de datos con una copia, puede estar mejor sin esto: pon cada una en un nodo distinto.

> **Cuidado.** Para que otro nodo pueda arrancar una máquina con TPM, las claves que hay en él se guardan junto a sus discos. Quien pueda leer la unidad compartida puede abrir entonces también lo que la máquina cifra con su TPM, como BitLocker. Antes esas claves estaban solo en su nodo.

## Paso a paso: tres nodos que protegen web

`north`, `south` y `east` están emparejados entre sí, con los mismos nombres que tendrán en el clúster. Cada uno tiene la ubicación `shared`.

### 1. Crea el clúster

En `north`, abre **Nodes** (nodos), después **Cluster** (clúster), y elige **How to make a cluster…** (cómo crear un clúster). Pide el nombre y la dirección, y da las órdenes listas para copiar. El primer nodo lo crea:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster init --name north --address 192.0.2.11:8700 --memory-mib 61440
```

```text
Cluster created. Start it with `oxhive-cluster serve`.
```

La dirección tiene que ser aquella en la que lo alcanzan los demás, y no se puede cambiar después. Luego se añade el servicio a `/etc/oxhive/oxhive.toml`, con `nano`:

```toml
[[modules]]
name = "cluster"
command = "oxhive-cluster"
args = ["--data", "/var/lib/oxhive/cluster", "serve"]
health_url = "http://127.0.0.1:8701/healthz"
```

Y se reinicia Oxhive con `systemctl restart oxhive`. Las máquinas siguen en marcha.

### 2. Añade los otros dos

En `north`, pide una invitación. Es una línea larga, y cada nodo necesita la suya:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster invite
```

Avisa de que funciona una sola vez, durante 10 minutos, y de que la trates como una contraseña:

```text
Works only once, for 10 min. Treat it like a password.
```

En `south`, únete. El `-` hace que pregunte la invitación, para que no se quede en el historial de la terminal:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster join - --name south --address 192.0.2.12:8700 --memory-mib 61440
```

Responde que el nodo está admitido y que votará cuando se ponga al día, y avisa de que con 2 que votan no se tolera ningún fallo:

```text
Node 10 admitted. Start it with `oxhive-cluster serve`: it will vote once caught up.
WARNING: 2 voters tolerate no failures. Add a third node, or choose a shared drive or a witness for the third vote.
```

Añade el servicio en `south` como en `north` y reinicia Oxhive. Después lo mismo en `east`.

**Cómo saber que salió bien.** **Cluster** dice *Has quorum, 3 nodes, tolerates 1 failure* (tiene quórum, 3 nodos, tolera 1 fallo). El quórum es esa mayoría.

![La página del clúster: tres nodos que votan, north es el líder, y tolera un fallo](../img/62-cluster.png)

### 3. Activa la alta disponibilidad

En **cada** nodo, abre **Availability** (disponibilidad), elige **How to turn it on…** (cómo activarla) y añade este servicio de la misma manera:

```toml
[[modules]]
name = "ha"
command = "oxhive-ha"
args = ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"]
health_url = "http://127.0.0.1:8095/healthz"
```

Para las máquinas todavía no cambia nada.

### 4. Elige las máquinas

En **Availability**, en la línea de `web`, elige **Start it elsewhere…** (arrancarla en otro sitio). La ventana dice si otro nodo podría arrancarla, y qué aceptas a cambio. La máquina tiene que estar en marcha.

**Order** (orden) dice cuáles arrancan primero cuando hay varias: los números más bajos. Da el más bajo a lo que necesitan las demás, como la base de datos.

### 5. Mira la respuesta antes de necesitarla

![La disponibilidad: web arrancaría en south y east, y db se quedaría apagada porque su disco está solo en north](../img/62-availability.png)

Esta página es la importante. Dice para cada máquina qué pasaría **si su nodo fallara ahora**, y por qué. Se pregunta a cada nodo si podría arrancar cada máquina, todo el tiempo. Aquí `db` se quedaría apagada: su disco está donde solo lo ve `north`. En la imagen, las que se quedarían apagadas están debajo de "Stay off if this node fails" (se quedan apagadas si falla este nodo), y las otras debajo de "Start elsewhere if their node fails" (arrancan en otro sitio si falla su nodo).

> **Conviene saber.** Abre esta página el día en que proteges una máquina, y después de cada cambio de sus discos. El día del fallo es un mal día para enterarse.

### 6. Pruébalo, un día tranquilo

Toma una máquina que no importe, protégela, y pierde su nodo. Hay dos maneras, y prueban cosas distintas:

- **Un fallo**: quita su cable de corriente, o mantén pulsado su botón de encendido hasta que se apague. Los demás se enteran porque deja de responder.
- **Un apagado en orden**: pulsa el botón una vez, o `systemctl poweroff`. El nodo apaga primero sus máquinas, y después otro las arranca.

Esto es lo que se vio aquí cuando se terminaron de golpe todos los procesos de `south`. Antes, funciona en south:

```text
web: it runs on south
```

Después, mientras la toma otro nodo, está a punto de arrancar en north, porque south dejó de responder:

```text
web: it is about to start on north: assigned to north: south stopped answering
```

Y con ella ya en `north`, la página da el siguiente consejo:

*1 of the 3 nodes that vote does not answer: south. If one more of them failed, no machine would start elsewhere and the protected ones would stop. Bring south back*

Dice que uno de los 3 nodos que votan no responde, south; que si fallara uno más ninguna máquina arrancaría en otro sitio y las protegidas se pararían; y que lo traigas de vuelta.

Cuánto tardó está en la parte siguiente.

## Cuánto tarda

![Una máquina arranca en otro nodo después de 20 a 23 segundos si muere su nodo, y de 9 en un mantenimiento previsto](img/62-times.svg)

De [HA.md](../../HA.md#with-real-machines) (en inglés). Tres nodos en un solo ordenador con Linux, con una carpeta compartida, en la última ejecución de sus trece casos. No son medias. Cuentan hasta que arranca la máquina; después su sistema tarda lo que tarda siempre.

En la prueba de este capítulo, con un nodo perdido, fueron 34 segundos. Ese ordenador estaba sobrecargado, y se hizo una vez.

Con los discos en una unidad NFS, cuenta con unos dos minutos si un nodo se queda sin corriente. Su servidor mantiene el disco bloqueado para el nodo que murió hasta que han pasado 90 segundos, y nadie más puede abrirlo antes. Fueron 103 segundos en [una prueba](../../STORAGE.md) (en inglés) y 131 en otra, medidas una vez cada una. Sin ese bloqueo, cuenta con medio minuto, y más si los nodos están muy ocupados.

Si el nodo solo se quedó sin red, él mismo devuelve el disco un rato después de que vuelva la red. Con un corte de 30 segundos, las máquinas estaban funcionando en otro nodo después de 59 a 67 segundos, en once pruebas.

Si se corta la luz de todo el lugar y vuelve, cada máquina arrancó sola después de 7 a 21 segundos en esa misma prueba. Si un nodo siguió apagado, su máquina estaba en otro después de 35 a 45.

### Cuando pierdes dos de tres

La prueba siguió: con `south` perdido, se terminó también `east`. En `north`, a `web` la terminó 17 segundos después su propio nodo. Una persona que intenta arrancarla recibe esto, que no hay quórum y ahora no se puede cambiar nada compartido:

```json
{"action":"start","state":"error","message":"there is no quorum: nothing shared can be changed now"}
```

Es lo que tiene que pasar: `north` no puede saber que los otros dos están apagados. Cuando volvieron los dos, `web` y `db` arrancaron otra vez solas, unos 35 segundos después de que el primero de ellos empezara a arrancar.

Si los dos nodos no van a volver, mira [Desastres](81-disasters.md).

## Saca un nodo del clúster

Un nodo cuenta en la mayoría hasta que se le saca, también cuando está apagado o quemado. Con tres nodos y uno perdido para siempre, el fallo siguiente para todas las máquinas protegidas. Así que saca al que no va a volver, y añade otro.

Esta parte no se probó para el capítulo. Se leyó en el programa.

1. En **Nodes**, **Cluster**, abre el menú del nodo y elige **Remove from the cluster…** (sacarlo del clúster). Pide tu contraseña, así que hazlo en la página de un nodo del propio clúster, y no desde otro que lo administre.
2. Lee lo que dice: cuántos nodos votan ahora y después, y cuántos fallos aguantan. Luego qué pasa con las máquinas protegidas, cuáles no podría arrancar ningún otro nodo, y en qué redes entre nodos se queda.
3. Confirma:
   - Si el nodo **no responde**, escribe su nombre y pulsa **Remove** (sacar). Sus máquinas protegidas arrancan en otro sitio cuando ha terminado su préstamo, y no antes.
   - Si **responde**, hazlo en su propia página. Primero se vacía, como para un [mantenimiento](63-maintenance.md), y el botón es **Empty it and leave** (vaciarlo y salir). Sigue aunque cierres la página. Hasta que el nodo esté fuera, terminar su mantenimiento lo cancela.

Es para siempre: para volver, ese ordenador se une como un nodo nuevo, con una invitación.

| Lo que se queda | Qué hacer |
|---|---|
| Sus máquinas que no están protegidas | Siguen en marcha allí. Si no responde, nadie las arranca en otro sitio |
| Sus discos, sus copias de seguridad y las copias de otros sitios | No se toca nada |
| Su emparejamiento con los demás | **Unpair…** (desemparejar), en [Varios nodos](60-several-nodes.md#quita-un-nodo) |
| Su lugar en las [redes entre nodos](42-networks-between-nodes.md) | Sácalo de ellas, si no va a volver |
| Su lugar en la lista | Ocupa uno de los 64 hasta que llega otro nodo con su nombre o su dirección |

Se niega si los nodos que quedarían y responden ahora no son una mayoría, y si es el único que vota. Con tres nodos y uno muerto, solo se puede sacar al muerto.

> **Cuidado.** Una máquina que se estaba moviendo, o que se acababa de proteger, cuando murió su nodo puede seguir en marcha allí. Ningún otro nodo la arranca, ni ahora ni después de sacar el nodo, hasta que alguien dice en **Availability** que ya no funciona allí. Ve antes a mirarlo: dos copias escribirían en el mismo disco.

Si ese nodo solo estaba aislado y vuelve, nadie le escucha. Su página dice que se le sacó, quién lo hizo, y cómo volver a entrar. Sus máquinas protegidas no arrancan allí.

Cuando se pierde para siempre la mayor parte de los nodos no se puede acordar nada, ni sacar a nadie. Es otro caso, con otra orden: [Dos de tres no vuelven](81-disasters.md#dos-de-tres-no-vuelven).

## Lo que no arranca en otro sitio

**Availability** dice esto desde el primer día, con el motivo.

| Situación | Por qué | Qué se puede hacer |
|---|---|---|
| No está protegida | Nadie lo pidió | El paso 4 |
| Un disco está en la carpeta de datos del nodo, o en LVM o ZFS | No lo ve ningún otro nodo | Muévelo a una ubicación compartida |
| Depende de una plantilla | La plantilla está solo en su nodo | Una copia hecha con **Full copy, independent** (copia completa, independiente) no depende de ella |
| Tiene un TPM y estaba encendida cuando pediste protegerla | Sus claves siguen solo en su nodo | Apágala y enciéndela una vez: desde entonces están junto a sus discos |
| Su nodo tiene Windows | Ahí no se pueden terminar las máquinas a tiempo | Linux en ese nodo |
| Ningún otro nodo tiene sitio, o todos están en mantenimiento | No cabría | Deja memoria libre: con tres nodos, un tercio |
| Es un contenedor | Los contenedores no arrancan en otro nodo | Guarda una [copia de seguridad](30-backups.md) suya en otro sitio, o usa una máquina |

Y hay casos en los que espera o desiste:

- Una máquina que apagas tú se queda apagada. Se respeta.
- Si la máquina falla y su nodo está bien, vuelve a arrancar ahí, después de 10 segundos, 20, 40, hasta 5 minutos. Después de tres fallos, en otro nodo.
- Después de cinco intentos desiste hasta que lo pida una persona. Si sus nodos mueren cada vez que llega, puede que la causa sea ella.
- A un nodo que acaba de volver no se le da nada durante 60 segundos. Si se va y vuelve una y otra vez, la espera se duplica cada vez, hasta 32 minutos, siempre que haya otro nodo que pueda recibir máquinas.
- Con una unidad NFS 4, el servidor mantiene bloqueado el disco de un nodo que murió durante unos 90 segundos. Se vuelve a intentar hasta que se abre. Si el nodo solo se quedó sin red, es antes. [Cuánto tarda](#cuánto-tarda) lo cuenta.
- Si mueves una máquina protegida justo después de un corte así, el traslado puede esperar hasta que el servidor se haya recuperado. **Availability** dice a qué espera. La máquina sigue en marcha, protegida, y el traslado empieza solo. A los 5 minutos se abandona. **Cancel its move** (cancelar su traslado) termina la espera.

## Lo que necesitan los nodos

- **Un disco que responda.** El acuerdo se escribe en el disco de cada nodo que vota. Cada escritura tiene que terminar en 0.4 segundos o menos. Desde 0.25 segundos durante un minuto hay un aviso. En algún punto entre 0.4 y 1 segundo, empiezan a terminarse máquinas que están bien. No lo pongas en la misma unidad que un trabajo pesado.
- **Algo de procesador libre.** No lo llenes de máquinas hasta el último núcleo.
- **Una red entre ellos que no falle.** Mejor con su propio cable, y no por el mismo conmutador que todo lo demás si puedes elegir.
- **Nunca suspendido.** Un nodo con máquinas protegidas no debe dormirse.
- **La misma versión de Oxhive en todos**, salvo durante una [actualización](71-updates.md).

La prueba de este capítulo se encontró con lo primero. Su disco estaba tan ocupado que ningún nodo podía recibir máquinas, y Oxhive lo dijo antes de cualquier fallo:

*there is a majority, but it does not save the changes in time. If a node failed now, its machines might not start elsewhere. Look at the disks of the nodes that vote*

Dice que hay una mayoría, pero que no guarda los cambios a tiempo; que si ahora fallara un nodo, sus máquinas podrían no arrancar en otro sitio; y que mires los discos de los nodos que votan.

Para seguir con la prueba, los datos del acuerdo se pusieron en memoria. Fue solo para la prueba. No lo hagas nunca en un nodo real: si se apaga, olvida lo que había acordado. Un nodo real necesita un disco lo bastante rápido.

## Todas las funciones y todos los ajustes

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Start it elsewhere…** | Protege una máquina que está en marcha | Administrador | `PUT /ha/machines/{id}` |
| **Order** | De menor a mayor. Arrancan dos a la vez en cada nodo | Administrador | `order` |
| **Keep it off instead…** (dejarla apagada en su lugar) | Quita la protección. Sigue en marcha | Administrador | `DELETE /ha/machines/{id}` |
| **Move…** (mover) | La mueve a otro nodo en marcha. No tiene protección mientras se mueve | Administrador | `POST /ha/machines/{id}/move` |
| **Cancel its move** | Solo mientras espera para empezar | Administrador | `DELETE /ha/machines/{id}/move` |
| **Availability**, las listas | Qué pasaría ahora, y por qué | Quien ve | `GET /ha` |
| **Cluster** | Los nodos, quién vota, y quién tiene cada máquina | Quien ve | `GET /cluster` |
| **Maintenance…** (mantenimiento), en Cluster | El nodo no recibe máquinas nuevas, y las que tiene se quedan. Para vaciarlo, usa el [capítulo siguiente](63-maintenance.md) | Administrador | `PUT /cluster/nodes/{id}/maintenance` |
| **Remove from the cluster…**, en Cluster | [Saca el nodo](#saca-un-nodo-del-clúster) para siempre, después de decir lo que haría | Administrador de todo, en la página de un nodo del clúster | `GET /cluster/nodes/{id}/removal`, `DELETE /cluster/nodes/{id}`. Para el nodo de la página, `POST /cluster/leave/plan` y `POST /cluster/leave` |

| Orden del clúster | Qué hace |
|---|---|
| `init --name --address --memory-mib` | Lo crea, en el primer nodo |
| `invite` | Una invitación para un nodo. Funciona una vez, durante 10 minutos. El servicio tiene que estar en marcha |
| `join - --name --address --memory-mib` | Se une con esa invitación |
| `memory AMOUNT` | Cambia la memoria que da este nodo, en MiB, o `automatic` para toda la que tiene. No se reinicia nada |
| `remove NAME` | Saca un nodo para siempre. Antes dice qué pasaría, y pide el nombre. A uno que responde y tiene máquinas protegidas hay que vaciarlo antes |
| `go-on-alone` | Los demás se han perdido para siempre: este nodo sigue como el único de su clúster. Con el servicio parado. Mira [Desastres](81-disasters.md#dos-de-tres-no-vuelven) |

En la lista de **Cluster**, un nodo es **Leader** (líder: escribe el acuerdo, y cualquier otro que vote puede ocupar su lugar), **Voter** (vota), o **Does not vote yet** (todavía no vota) mientras se pone al día. El máximo son 64 nodos. Los que se sacaron están abajo, en **Removed nodes** (nodos sacados), con el día y quién lo hizo.

Por nodo, la memoria que das con `--memory-mib` es la que se puede prometer a las máquinas. Si no dices nada, es toda la que tiene el nodo, también cuando cambia. Escribe menos, para que el sistema del nodo se quede con 4 GiB, o con una dieciseisava parte si es más: 61440 para un nodo de 64 GiB. [Cómo diseñarlo](82-design.md) hace la cuenta.

## Qué puede ir mal

| Lo que dice | Qué es | Qué hacer |
|---|---|---|
| *there is no quorum. Protected machines stop when their lease ends; the others and the hosts carry on* (no hay quórum; las máquinas protegidas se paran cuando termina su préstamo, y las demás y los nodos siguen) | Este nodo no alcanza una mayoría | Mira la red y los otros nodos. Cuando vuelven, sigue solo |
| *it receives no machines: it does not answer* (no recibe máquinas: no responde) | Ese nodo está apagado, o aislado | Tráelo de vuelta |
| *it receives no machines: it does not read what the cluster writes: look at its disk* (no recibe máquinas: no lee lo que escribe el clúster; mira su disco) | Su disco es demasiado lento | Mira qué más escribe ahí |
| *it runs on north. If that node failed, it could not start anywhere else* (funciona en north; si fallara ese nodo, no podría arrancar en ningún otro sitio) | Protegida, pero sola | Su motivo está en **Availability** |
| *web was not moved: What watches over it did not answer in time, so it goes on where it was, protected as before* (web no se movió: lo que la vigila no respondió a tiempo, así que sigue donde estaba, protegida como antes) | Su nodo estaba demasiado ocupado para quitarle la protección durante el traslado. La máquina no se paró | Vuelve a pedirlo en un momento. Si se repite, mira qué mantiene ocupado a ese nodo |
| *it runs on north. It is not known yet whether another node could start it if that one failed* (funciona en north; aún no se sabe si otro nodo podría arrancarla si ese fallara) | Se acaba de proteger, o un nodo aún no ha respondido | Espera medio minuto. Si sigue así, mira ese nodo en **Availability** |
| *Error: the node is not running: start `oxhive-cluster serve` first* (el nodo no está en marcha: arranca antes el servicio) | `invite`, antes de que funcione el servicio | Añade el servicio y reinicia Oxhive |
| *Error: the invite is not valid: copy all of it* (la invitación no es válida: cópiala entera) | Le falta una parte | Copia la línea entera |
| *High availability is not running on this node, or does not answer* (la alta disponibilidad no funciona en este nodo, o no responde) | Aquí falta el paso 3 | Hazlo en todos los nodos |

Todos se vieron en la prueba, algunos con otros nombres. Las órdenes se ejecutaron con otras carpetas, direcciones y tamaños, y no se pulsó en las páginas: se pidió lo mismo por la API.

## Pruébalo

**1.** Una empresa tiene dos servidores y no tiene dinero para un tercero. ¿Debería activar la alta disponibilidad?

<details><summary>Respuesta</summary>

Sí, si otra cosa tiene el tercer voto: la unidad que comparten los dos, o un testigo en cualquier ordenador pequeño. Con los dos servidores y nada más, no: si se pierde cualquiera, se paran las máquinas protegidas de los dos. Entonces empareja los dos, guarda buenas copias de seguridad de cada uno en el otro, y arranca a mano lo que se pierda.

</details>

**2.** `mail` está protegida. Un administrador desenchufa un minuto el cable de red de su nodo, y `mail` se reinicia en otro nodo. "¡Pero si el servidor funcionaba!" ¿Qué le explicas?

<details><summary>Respuesta</summary>

Que los demás no podían saberlo. Su nodo terminó `mail` en el segundo 17 para que otro pudiera arrancarla sin que dos escribieran en un mismo disco. Antes de tocar la red de un nodo, [vacíalo](63-maintenance.md): las máquinas salen sin pararse.

</details>

**3.** Tienes tres nodos con 64 GiB cada uno, y máquinas protegidas que suman 170. ¿Qué pasa si falla uno?

<details><summary>Respuesta</summary>

Los dos que quedan tienen 128 GiB en total, menos lo que necesitan para sí mismos. No cabe todo. Arrancan en su orden hasta que no hay sitio, y el resto se queda apagado, con el motivo en la página. Ten los números bajos en lo que importa, o protege menos, o añade memoria.

</details>

## Para saber más

- [Alta disponibilidad y mantenimiento](../../HA.md): las reglas, por qué bastan, y cómo se probó. En inglés.
- [Límites conocidos](../../LIMITS.md). En inglés.
- El capítulo siguiente, [Mantenimiento](63-maintenance.md), es lo que se hace cuando sabes que un nodo se va a parar.
