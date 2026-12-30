<!-- made from 7bb17db6, text 02ae337871bd -->
# Ejercicios

[English](../92-exercises.md)

Estos son más largos que los del final de cada capítulo, y cada uno une varios. Quien sabe hacer los seis, y decir por qué está ahí cada paso, puede cuidar de un Oxhive del que dependen otros.

Hazlos en nodos que se puedan borrar, con datos inventados. Cada ejercicio dice qué tienes, qué se pide, y cómo saber que está hecho. La respuesta está plegada: escribe antes la tuya, aunque sean solo tres líneas.

El script del cuarto se ejecutó tal como está aquí, con las dos maneras de hacerlo fallar. La prueba que hace los tres primeros y el quinto como dicen las respuestas está escrita, y no se ha hecho todavía.

![Seis ejercicios, de un nodo a tres y una hoja de papel, con los capítulos de cada uno](img/92-ladder.svg)

## 1. El archivo que no estaba en ninguna copia

**Qué tienes.** Un nodo, y una máquina `shop` con un Linux dentro. **Capítulos:** [Instantáneas](24-snapshots.md), [Copias de seguridad](30-backups.md), [Restaurar](31-restore.md).

Prepáralo. Dentro de `shop`, escribe un archivo de pedidos, y entre una línea y la siguiente haz lo que se dice:

1. Escribe `order 1`. Haz una instantánea, `before`.
2. Escribe `order 2`. Haz una copia de seguridad.
3. Escribe `order 3`. Después borra un segundo archivo, `invoices`, que estaba ahí desde el principio.

**Qué se pide.** Recupera `invoices` sin perder ningún pedido. Después borra la máquina entera, como si alguien se hubiera equivocado, y tráela de vuelta con todo lo que se pueda traer.

**Está hecho cuando** `shop` funciona con `invoices` y con todos los pedidos posibles, y puedes decir cuáles faltan y por qué.

<details><summary>Una pista</summary>

Antes de tocar nada, pregúntate qué quitaría cada camino de vuelta. Hay uno que no quita nada.

</details>

<details><summary>Respuesta</summary>

La instantánea tiene el pedido 1. La copia tiene el 1 y el 2. Solo la máquina tiene el 3. Así que no sirven ni el **Restore…** (restaurar) de la instantánea ni **Restore over the machine…** (restaurar sobre la máquina): cada uno trae el archivo y pierde pedidos.

1. En la copia, **Browse files** (ver los archivos), y descarga `invoices`. En la máquina no cambia nada.
2. Cópialo a la máquina, por ejemplo con `scp`. Ahora lo tiene todo.
3. Haz otra copia de seguridad **ahora**. Es el paso que se olvida, y el que hace fácil la segunda mitad.
4. Borra la máquina. Sus instantáneas se van con ella. Sus copias se quedan.
5. En la última copia, **Restore…**. Arráncala. Están los tres pedidos y las facturas.

Si te saltaste el paso 3, el pedido 3 se ha perdido para siempre. No es un fallo de la herramienta: nadie lo había copiado.

</details>

## 2. Una tienda, sus datos y tres personas

**Qué tienes.** Un nodo. **Capítulos:** [Redes de un nodo](41-networks-of-a-node.md), [El cortafuegos](43-firewall.md), [Personas y roles](50-people-and-roles.md).

Hay tres máquinas: `web`, con la página de la tienda en el puerto 443; `db`, con una base de datos en el puerto 5432; y `desk`, el ordenador de alguien de la oficina.

**Qué se pide.**

- `desk` abre la página de `web`. No puede llegar a `db` de ninguna manera, ni con una regla escrita por error.
- `web` pregunta a `db`. `db` no empieza ninguna conversación con `web`.
- Marta ve `web` y puede reiniciarla, y no puede cambiarla. No sabe que existe `db`.
- Ana administra `db` y nada más.

**Está hecho cuando** has visto cada *no* con tus propios ojos, y no solo cada *sí*.

<details><summary>Una pista</summary>

"Ni con una regla escrita por error" no se resuelve con una regla. Piensa a qué está enchufada cada máquina.

</details>

<details><summary>Respuesta</summary>

**Dos redes.** `office`, donde están `desk` y `web`, e `inside`, donde `web` tiene una segunda tarjeta y `db` la única que tiene. `desk` y `db` no comparten ninguna red, así que una regla entre ellas no haría nada.

**Tres grupos y dos reglas.** `desks` puede llegar a `webs` por `tcp/443`. `webs` puede llegar a `data` por `tcp/5432`. No hay ninguna regla para el camino de vuelta, y no hace falta: las respuestas vuelven solas.

**Lo que dice *Why does this not arrive?*** (¿por qué no llega esto?)**:**

| De | a | por | Dice |
|---|---|---|---|
| `desk` | `web` | `tcp/443` | *Not stopped by Oxhive* (no lo para Oxhive) |
| `web` | `db` | `tcp/5432` | *Not stopped by Oxhive* |
| `desk` | `db` | `tcp/5432` | *It does not arrive* (no llega): *They share no network, and Oxhive does not take anything from one to another* (no comparten ninguna red, y Oxhive no lleva nada de una a otra) |
| `db` | `web` | `tcp/443` | *It does not arrive*: *No rule allows it and inbound traffic is denied by default* (ninguna regla lo permite, y lo que entra se niega si no se dice otra cosa) |
| `desk` | `web` | `tcp/22` | *It does not arrive*: *No rule allows it and inbound traffic is denied by default* |

**Dos usuarios.** `marta`, **Operator** (operador) solo sobre `web`. Reiniciar necesita ese rol, y no le deja cambiar la máquina. `ana`, **Administrator** (administrador) solo sobre `db`. Entra como cada una de esas personas: la otra máquina no está en la lista.

Si le diste a Marta **Viewer** (quien ve), no puede reiniciarla. Si no te gustó que un operador también lea los archivos de dentro de las copias, tenías razón, y [un rol propio](50-people-and-roles.md#2-un-rol-tuyo) lo resuelve.

</details>

## 3. Los lunes todo va lento

**Qué tienes.** Un nodo con dos máquinas, `shop` y `reports`, cada una con tantos núcleos como el nodo. **Capítulos:** [Prioridades, garantías y límites](13-priorities-and-limits.md), [Cada día](70-every-day.md), [Encontrar un fallo](80-find-a-fault.md).

Prepáralo. En las dos, ejecuta algo que tome todo el procesador, tantas veces como núcleos tiene la máquina. Esto es uno:

```sh
sh -c 'while :; do :; done' &
```

**Qué se pide.** Di, con una cifra y sin entrar en las máquinas, que `shop` va lenta por el procesador. Después haz que vaya bien, sin parar `reports`, y demuéstralo con la misma cifra.

**Está hecho cuando** la cifra de `shop` ha bajado mientras las dos seguían trabajando, y puedes decir qué paga `reports` por ello.

<details><summary>Respuesta</summary>

La cifra es **Waiting for the processor** (esperando al procesador), en **Priority, guarantees and limits** (prioridad, garantías y límites) de la página de `shop`. Con las dos trabajando es alta: durante una gran parte del tiempo quería el procesador y no lo tenía.

Hay dos maneras, y no son lo mismo:

- **Importance** (importancia). `shop` **Critical** (crítica), o `reports` **Background** (de fondo). `reports` sigue usando el nodo entero cuando `shop` duerme. Es lo que quieres aquí.
- **Un límite** a `reports`. También funciona, y `reports` nunca lo pasa, ni siquiera de noche con el nodo vacío. Es para una máquina que nunca debe tomar más que su parte.

Después del cambio la cifra de `shop` baja, y la de `reports` sube. Nada se ha hecho más rápido: decidiste quién espera. Si las dos tienen que ir bien, lo que falta es procesador, y [Cómo diseñarlo](82-design.md#procesador) dice cómo contarlo.

Cuando termines, acaba con esos procesos desde dentro: `pkill -f 'while :'`.

</details>

## 4. El viernes, solo

**Qué tienes.** Un nodo con algunas máquinas encendidas, y los archivos `oxhive.token`, `oxhive.curl` y `ox.sh` de [Automatizar](72-automation.md). **Capítulos:** ese, y [Copias de seguridad](30-backups.md).

**Qué se pide.** Un script que, para cada máquina que está encendida, haga una instantánea con la fecha en su nombre y una copia de seguridad. Si falla una máquina, sigue con las demás, y al final dice que algo falló.

**Está hecho cuando** lo has hecho fallar de dos maneras y lo ha dicho en las dos: con una máquina que no se puede copiar, y con **un nodo que no responde**.

<details><summary>Una pista</summary>

Para Oxhive y ejecuta tu script. Si termina sin una queja, habría hecho lo mismo el viernes que importa.

</details>

<details><summary>Respuesta</summary>

```sh
#!/bin/bash
# Before the weekend: a snapshot and a backup of every machine that is on. One that fails does not stop the others.
set -o pipefail
. ./ox.sh
ids=$(ox GET /vms | jq -r '.[] | select(.status == "running") | .id') || { echo "the machines could not be read" >&2; exit 2; }
name=friday-$(date +%F) bad=0
for id in $ids; do
  ox_do POST "/vms/$id/snapshots" "{\"name\": \"$name\"}" || bad=1
  ox_do POST "/vms/$id/backups" || bad=1
done
exit $bad
```

La línea de `ids` es el ejercicio. Si la lista se pide dentro del `for`, un nodo que no responde da una lista vacía, el bucle no tiene nada que hacer, y el script dice que todo salió bien. `pipefail` está porque sin él solo cuenta `jq`, y `jq` está contento con nada.

La segunda vez en el mismo día las instantáneas fallan, porque ya existen, y las copias se hacen. Está bien que lo diga.

¿Quién quita esas instantáneas? Nadie. O el script borra la del viernes pasado, o usas [la regla del nodo](24-snapshots.md#que-se-hagan-solas), que también limpia. Y su token necesita el rol de operador, y no más.

</details>

## 5. El día del electricista

**Qué tienes.** Tres nodos en un clúster, `north`, `south` y `east`, con una ubicación que ven todos. `web` está [protegida](62-high-availability.md) y funciona en `north`. A su lado, `tests` no está protegida. **Capítulos:** [Mover máquinas](61-moving-machines.md), [Alta disponibilidad](62-high-availability.md), [Mantenimiento](63-maintenance.md), [Desastres](81-disasters.md).

**Qué se pide.** Escribe antes qué va a pasar en cada paso, y cuánto tiempo no responderá `web`. Después hazlo, y compara.

1. Viene alguien a cambiar el enchufe de `north`. Tiene que estar apagado una hora, y no debe notarlo nadie.
2. Vuelve `north`. En ese momento, se va la corriente del nodo donde está `web`, sin avisar.
3. Antes de que lo repares, falla también otro nodo.
4. Vuelve la corriente a los dos.

**Está hecho cuando** lo que escribiste es lo que pasó, o sabes por qué no.

<details><summary>Una pista</summary>

En el paso 3 queda un nodo, y está bien. Pregúntate qué sabe de los otros dos.

</details>

<details><summary>Respuesta</summary>

| Paso | `web` | `tests` |
|---|---|---|
| 1. [Empty for maintenance…](63-maintenance.md) (vaciar para mantenimiento) en `north`, y espera a **Empty: it can be switched off** (vacío: se puede apagar) | Se mueve en marcha. Se para un instante | También se mueve, si su disco está en la ubicación compartida |
| 2. El nodo de `web` pierde la corriente | Está parada unos dos minutos si su disco está en una unidad NFS, porque el servidor lo mantiene bloqueado 90 segundos para el nodo que murió. Sin ese bloqueo es medio minuto. Después arranca en otro, como después de un corte de luz | Si estaba en ese nodo, está parada hasta que vuelve el nodo |
| 3. Queda uno de tres | Está parada. El nodo la termina él solo en menos de 20 segundos, porque uno no es una mayoría | Si estaba en el nodo que queda, sigue |
| 4. Vuelven dos o más | Arranca sola, una vez, en un nodo | Arranca con su nodo si se le dijo |

El paso 3 es el que sorprende. El nodo que queda no sabe si los otros están muertos o solo aislados, y si estuvieran vivos, habría dos `web` en un disco. La máquina que no protege nadie sigue, porque nadie más la arrancaría.

También dice cuánto vale un tercer nodo: con él tenías un fallo gratis, y no dos. Y si esos dos nodos no volvieran nunca, ahí empieza [Desastres](81-disasters.md).

</details>

## 6. En papel: la oficina de una contable

**Qué tienes.** Una hoja de papel, y una hora. **Capítulos:** [Un plan de copias de seguridad](35-a-plan-of-backups.md), [Cómo diseñarlo](82-design.md), [Proteger el nodo](55-hardening.md).

Vera tiene una oficina con 12 personas. Trabajan de ocho a seis con un programa de contabilidad, en un Windows de 16 GiB y 4 núcleos, con una base de datos de 200 GiB en un Linux de 24 GiB y 4 núcleos. También hay un servidor de archivos pequeño de 8 GiB con 1 TiB, y un servidor de correo de 8 GiB. Dice: "Si la contabilidad se para una mañana, puedo soportarlo una vez al año. Si perdemos las facturas de un día, no puedo. No tengo a nadie para los ordenadores: mi sobrino viene los sábados". La luz se va unas dos veces al año.

**Qué se pide.** La forma, la memoria de cada nodo, a dónde van las copias y cada cuánto, y las tres cosas que le dirías por escrito antes de que firme.

<details><summary>Respuesta</summary>

**Forma: dos nodos, emparejados, sin clúster.** Una mañana parada se puede soportar, y allí nadie entendería un clúster a las tres de la mañana. Dos nodos *con* alta disponibilidad y sin un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto) serían peor que sin ella: si se pierde uno, el otro para lo que protege.

**Memoria.** 16 + 24 + 8 + 8 = 56 GiB. En un día malo un nodo tiene que poder con las cuatro, con 4 GiB para él: 60. Eso son 64 GiB **en cada uno**. Los días normales, la contabilidad en uno, y los archivos y el correo en el otro.

**Copias de seguridad.** La contabilidad y la base de datos, cada hora mientras trabajan, porque lo que no se puede perder es un día, y una hora es barata: solo se escribe lo que cambió. Los archivos y el correo, cada día. El primer repositorio en otra unidad, nunca en la de las máquinas, y la segunda copia en otro edificio o en S3, con [una clave que no puede borrar](32-far-copies.md#lo-que-puede-hacer-la-clave). Protegidas 30 días. La clave de recuperación en papel, en dos lugares, y que no estén los dos en la oficina.

**Cada hora es también para la base de datos**, así que su sistema tiene que dejar quietos sus archivos: el [agente invitado](10-machines.md#el-agente-invitado), o una copia hecha por la propia base de datos.

**Una batería** para los dos nodos, que les pida apagarse en orden. Dos cortes al año son dos ocasiones de aprender qué no había escrito todavía una unidad.

**Por escrito:**

1. Si muere un nodo, alguien tiene que arrancar las máquinas en el otro, siguiendo una hoja. Se tarda lo que tarde esa persona en llegar, y se pierde hasta una hora de trabajo.
2. Oxhive está en una fase temprana, y él mismo dice que no se use en producción. Hasta que eso cambie, este diseño es un ejercicio y no una oferta. Si firma con otra plataforma, las sumas son las mismas.
3. El ensayo de una restauración es una vez cada tres meses, un sábado, con el sobrino haciéndolo y sin que ayude nadie.

Si elegiste tres nodos, pregúntate quién estará allí cuando falle. Si elegiste uno, pregunta cuánto se tarda en comprar un servidor en agosto.

</details>

## ¿Has llegado?

No necesitas saberlo de memoria. Necesitas saber dónde mirar, y qué no hacer con prisas. Marca lo que has **hecho**, no leído:

| | Capítulo |
|---|---|
| Restauré una máquina desde la copia que está fuera del edificio | [32](32-far-copies.md) |
| Sé dónde está la clave de recuperación, y alguien más también | [30](30-backups.md) |
| Corté a propósito la corriente de un nodo | [62](62-high-availability.md) |
| Vi llegar un aviso a mi teléfono | [70](70-every-day.md) |
| Entré como otra persona, y vi solo lo que debería ver | [50](50-people-and-roles.md) |
| Moví una máquina mientras alguien la usaba | [61](61-moving-machines.md) |
| Actualicé un nodo, y volví atrás | [71](71-updates.md) |
| Encontré un fallo por el orden de las capas, y no reiniciando cosas | [80](80-find-a-fault.md) |
| He escrito en papel lo que mi diseño no cubre | [82](82-design.md) |

## Para saber más

- [Límites conocidos](../../LIMITS.md), una vez más. Después de estos ejercicios lo leerás con otros ojos. En inglés.
- [El plan](../../PLAN.md) dice qué se probó, y con qué. Si pruebas algo que no está ahí, cuéntalo. En inglés.
- [El principio de la guía](README.md).
