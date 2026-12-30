<!-- made from c74996c7, text a26c2272aa7a -->
# Reglas

[English](../73-rules.md)

Al final de este capítulo las máquinas estarán encendidas cuando se usan y apagadas cuando no, y se avisará a cada uno de lo que le importa, sin que nadie esté delante del teclado. Sabrás qué no hace nunca una regla, para que puedas dormir. Necesitas
algunas máquinas y, para los mensajes, [un destino de los avisos](70-every-day.md#primero-que-se-avise-a-alguien).

Hicimos este capítulo con la página de Oxhive, máquinas reales con Ubuntu, y un programa pequeño que recibía los mensajes. Una [prueba](../../../packaging/trial/reactions.py) hace más de la segunda parte: una copia de seguridad que falla, una máquina que se para sola, y un corte de luz del nodo a la mitad.

## La idea

Una **regla** es una frase: *estas máquinas están encendidas de lunes a viernes, de 8 a 20*. O: *cuando se apague una máquina de ventas, avisa a team*. Hay dos tipos, y la diferencia es lo que las dispara:

![Una regla actúa a una hora o cuando ocurre algo. Cada vez se mira si quien la creó todavía puede hacerlo. El segundo tipo también puede hacer instantáneas y enviar mensajes](img/73-two.svg)

Mira el centro del dibujo. Una regla funciona **con el permiso de quien la creó, y solo mientras lo tenga**. Cada vez, máquina por máquina. Si Ana deja la empresa y se desactiva su usuario, sus reglas no hacen nada, y la página lo dice. Si solo pierde un rol, dejan en paz las máquinas que ya no puede usar. Eso sorprende a quien viene de los scripts, que siguen durante años con la contraseña de alguien que se fue.

## A una hora: las máquinas de la oficina

Las máquinas de ventas se usan de 8 a 20. Por la noche solo ocupan memoria.

1. En **Overview** (resumen), abre la pestaña **Rules** (reglas), y pulsa **At an hour…** (a una hora).
2. En **Name** (nombre), escribe algo que reconozcas: `Office hours` (horario de oficina).
3. En **What** (qué), deja **On between two hours** (encendidas entre dos horas). Marca los días, y escribe **On at** (encender a las) y **Off at** (apagar a las).
4. En **Machines** (máquinas), elige **Those with a tag or of a project** (las que tienen una etiqueta o son de un proyecto), y `sales`. Una máquina que reciba mañana la etiqueta está entonces en la regla sin que nadie la toque.
5. Lee el recuadro gris, y pulsa **Make the rule** (crear la regla).

![La regla Office hours: de lunes a viernes, encender a las 08:00 y apagar a las 20:00, para la etiqueta sales, con sus próximas fechas y las dos máquinas que toca](../img/73-hours.png)

El recuadro gris es la razón para hacerlo aquí y no en un script. Tiene las **diez próximas fechas**, con palabras, y las máquinas que toca ahora. Si marcaste el día equivocado, lo ves ahí y no el lunes.

### Cuando una persona hace algo entre medias

Una regla actúa a sus horas, y no vigila entre medias:

![El martes la regla apaga la máquina a las 20, Luis la arranca a las 21, y sigue encendida hasta que la regla vuelve a actuar el miércoles a las 20](img/73-day.svg)

Así nadie se pelea con una regla. Quien necesita la máquina una noche la arranca, y ya está.

Si lo sabes antes, déjala fuera: en el menú de la regla, **Leave out** (dejar fuera) lleva escrita la próxima fecha. **Do it after all** (hacerlo después de todo) lo retira.

### Dos reglas que dicen lo contrario

Luis creó otra regla, "Always on at night" (siempre encendida de noche), que arranca demo-1 a las 20:00. En ese minuto la primera la apaga. El recuadro se lo dijo antes de crearla: que la regla Office hours dice otra cosa a esa hora, y que entonces ninguna de las dos hace nada:

```text
The rule Office hours says something else on Monday 28 December 2026 at 20:00. Then neither of them does anything.
```

No gana ninguna, a propósito. La máquina se queda como está, y las dos reglas lo dicen en **Last time** (la última vez).

### Un sistema que no se apaga

La regla se lo pide al sistema, como hace el botón **Shut down** (apagar). Algunos no hacen caso: esperan a que alguien guarde un documento. En **If a system does not shut down** (si un sistema no se apaga) eliges:

- **Leave it running after 10 minutes and tell me** (dejarlo en marcha después de 10 minutos y avisarme). Es la que viene puesta.
- **Cut its power** (cortarle la corriente), después de los minutos que digas, de 1 a 120.

Probamos las dos con dos máquinas que no tenían sistema, así que nada en ellas podía hacer caso. Después de diez minutos la primera seguía encendida, con "The guest did not shut down within 10 minutes, so it was left running" (el sistema no se apagó en 10 minutos, así que se dejó en marcha). La otra estaba apagada: "so its power was cut, as its rule says" (así que se le cortó la corriente, como dice su regla).

> **Cuidado.** Cortar la corriente es como tirar del enchufe: lo que el sistema todavía no había escrito se pierde. Elígelo para máquinas cuyos datos están en otro sitio, y nunca para una base de datos.

## Cuando ocurre algo: avisa a alguien

Ahora el segundo tipo. Ana quiere saber cuándo se apaga una máquina de ventas.

1. En **Rules**, pulsa **When something happens…** (cuando ocurra algo).
2. En **When** (cuándo), elige **One of its machines is shut down** (se apaga una de sus máquinas).
3. En **Of which machines** (de qué máquinas), elige **Those with a tag or of a project**, y `sales`.
4. En **Do this** (haz esto), elige **Send a message** (enviar un mensaje), y en **Who is told** (a quién se avisa), el destino: aquí, `team`.
5. Lee el recuadro. Dice la regla con palabras, las máquinas a las que espera, y cuántas veces habría actuado con las últimas 200 tareas. Si dice 60, no quieres esa regla.
6. Pulsa **Make the rule**.

![La regla: cuando se apague una máquina con la etiqueta sales, avisa a team. Ahora espera a dos máquinas, y no habría actuado con las últimas 200 tareas](../img/73-event.png)

**Cómo saber que salió bien.** En su menú, **Try it…** (probarla) envía un mensaje que dice que es una prueba, y no hace nada a ninguna máquina. Después esperamos. Cuando today-1 se apagó por su último día, 30 segundos más tarde el programa recibió que está apagada, con la hora:

```text
Tell us of what is off: today-1 (101) is shut down
Saturday 26 December 2026 at 02:00: today-1 (101) is shut down.
```

Y en **Rules** la misma regla decía "team was told" (se avisó a team) en **Last time**. Su menú tiene **The last times** (las últimas veces), con las diez últimas.

> **Conviene saber.** También apagamos demo-1 a mano, y no llegó ningún mensaje. Su sistema tardó más de un minuto, así que la tarea terminó con "The guest did not shut down within 60 s" (el sistema no se apagó en 60 s), y estuvo apagada un poco después. Para la regla, eso es **One of its machines does not shut down** (una de sus máquinas no se apaga), que es otro suceso. Si quieres saber de los dos, crea las dos reglas.

### Lo que puede hacer

| **Do this** | Qué hay que saber |
|---|---|
| **Send a message** | A un destino de los avisos. No se puede escribir una dirección en una regla: entonces cualquiera podría hacer que el nodo se conectara a lo que hay dentro de tu red |
| **Start** (arrancar), **Shut down** o **Restart a machine** (reiniciar una máquina) | Aquella a la que le ocurrió, u otra: cuando web-1 se pare sin que se pida, arranca web-2. Nunca se corta la corriente |
| **Take a snapshot of a machine** (hacer una instantánea de una máquina) | Hasta cinco de cada regla. Después la regla se pone en pausa ella misma, porque no borra ninguna. Creamos una que la hace cada vez que arranca demo-1, y estaba ahí un segundo después |

Si Luis crea una regla propia, no encuentra a nadie a quien avisar: "An administrator has to add somebody in Alerts, and let everybody use it" (un administrador tiene que añadir a alguien en Alerts, y dejar que lo usen todos). Debajo de las reglas, en **Who may be told by a rule** (a quién puede avisar una regla), marca los destinos que pueden usar los demás.

El mensaje no dice por qué falló algo salvo que marques **Say also why** (decir también por qué). El motivo puede nombrar carpetas y servidores, y el mensaje puede salir de la empresa.

### Por qué no se vuelve loca

Una regla que arranca lo que otra para podría seguir para siempre. No lo hace:

- Lo que hace una regla de este tipo nunca dispara otra regla.
- Cada regla actúa como mucho 3 veces en una hora con la misma máquina, y 20 en total. Después dice **Paused itself** (se puso en pausa), hay un aviso, y solo sigue cuando una persona pulsa **Go on with it** (seguir con ella).
- Pasados 10 minutos no se toca ninguna máquina. Ya no se quiere. Un mensaje sí sale, con la hora de lo que ocurrió.
- Si una persona encendió o apagó esa máquina después de lo que ocurrió, eso se queda.
- Que alguien no consiga iniciar sesión, o un cambio en usuarios o redes, solo puede enviar un mensaje. Cualquiera puede equivocarse al iniciar sesión, así que eso no debe tocar nunca una máquina.

## La página

![La pestaña Rules, con seis reglas: qué hace cada una, en qué máquinas, cuándo vuelve a actuar, qué hizo la última vez y con el permiso de quién](../img/73-rules.png)

**With the permission of** (con el permiso de) dice de quién es la regla. Las que dicen **Nobody** (nadie) son los finales de las máquinas del [catálogo](56-a-catalogue-of-machines.md): son de su proyecto, y aquí solo las ve un administrador de todo. De las demás, cada persona ve las suyas, y las que tocan máquinas que puede usar. En la página de una máquina, **Scheduled** (programado) tiene sus próximas horas.

## Todos los ajustes

| A una hora | Qué es |
|---|---|
| **On between two hours** | Arranca a una, apaga a la otra, con al menos 15 minutos encendida y 15 apagada. Si **Off at** es antes que **On at**, es del día siguiente. Si el nodo vuelve de un corte de luz entre medias, se arranca lo que debería estar encendido |
| **Every so often** (cada cierto tiempo) | Una cosa, algunos días de la semana, a una hora: como **Restart** (reiniciar) el domingo a las 04:00. Un reinicio no arranca una máquina apagada, y una que no hace caso sigue encendida |
| **Once** (una vez) | Un día, una hora |
| **Machines** | **The ones I choose** (las que yo elija), o **Those with a tag or of a project** |
| **Time zone** (zona horaria) | Por su nombre, como `Europe/Madrid`. Si tu navegador está en otra, la página muestra las dos horas |
| **If a system does not shut down** | Dejarlo, o cortarle la corriente |

| Cuando ocurre algo | Qué es |
|---|---|
| **When** | A qué espera: mira la tabla de abajo |
| **Of which machines** | **Any that I may see** (cualquiera que yo pueda ver), **The ones I choose**, o **Those with a tag or of a project** |
| **Do this** | Un mensaje, o algo que se hace a una máquina |
| **Who is told** | Uno de los destinos de los avisos |
| **Which machine** (qué máquina) | **The one that it happened to** (aquella a la que le ocurrió), u otra |
| **Say also why** | Pone el motivo en el mensaje, cuando algo falla o empieza un aviso |

| A qué puede esperar | Conviene saber |
|---|---|
| Una máquina arranca, se apaga, se reinicia, se crea, se borra, se copia, se mueve, se restaura, se importa o se exporta. Se hace una copia de seguridad o una instantánea suya. Cada una, cuando sale bien o cuando falla | El recuadro cuenta cuántas de las últimas 200 tareas la habrían disparado, salvo para las máquinas que se crean, se restauran o se importan |
| Una máquina se para sin que se pida, no tiene una copia de seguridad reciente y buena, o tiene una que parece un ataque. Una unidad se queda sin espacio, falla o se gasta. Un módulo falla una y otra vez, el nodo casi no tiene memoria, no hay datos para vigilarlo, no se puede escribir el registro de auditoría. Cada una, cuando empieza o cuando termina | Vienen de los avisos, que esperan antes de creérselo. Sin su servicio no se pueden elegir. Lo que es del nodo entero es solo para quien lo ve todo |
| El sistema para una máquina por su memoria | Solo cuando empieza |
| Alguien no consigue iniciar sesión. Cambian usuarios, roles, proyectos o tokens. Cambian las redes | Solo para un administrador de todo, y solo para enviar un mensaje |

| En el menú de una regla | Qué hace |
|---|---|
| **Change…** (cambiar) | Quien la cambia pasa a ser su dueño: desde entonces funciona con su permiso |
| **Leave out**, **Do it after all** | Solo la próxima vez |
| **The last times** | Para las que esperan algo: las diez últimas |
| **Try it…** | Para las que envían un mensaje |
| **Pause** (pausar), **Go on with it** | Lo que pasó mientras tanto no se hace |
| **Dismiss the notice** (descartar la nota) | Cuando algo no se hizo, y ya lo has visto |
| **Delete…** (borrar) | Las máquinas se quedan como están |

Para crear una regla tienes que estar en la página de ese nodo, y poder arrancar y parar alguna máquina. Las que eliges de una en una tienen que ser tuyas para arrancar y parar, o para hacerles instantáneas. Para un mensaje, basta con que las veas. Con una etiqueta, la regla solo llega a las que puedes usar. Un token no puede crear reglas: la regla seguiría después de que alguien quitara el token. Un nodo tiene hasta 200 reglas, sin contar los finales de las máquinas.

## Cuando algo no va bien

| Lo que ves | Qué es, y qué hacer |
|---|---|
| "It touches no machine now" (ahora no toca ninguna máquina) | Ninguna máquina tiene esa etiqueta, o no puedes encender ni apagar las que la tienen |
| "Another rule says something else on …" (otra regla dice otra cosa el …) | Es una regla que no puedes ver. Pregunta a un administrador, o elige otro minuto |
| La última vez dice "nothing to do; 1 left as it was" (nada que hacer; 1 se dejó como estaba) | La máquina ya estaba como debía, o la tocó algo que cuenta más: una persona, una regla más nueva, o su último día |
| "its time has ended" (su tiempo ha terminado) | Es una máquina del catálogo: pide [mantenerla más tiempo](56-a-catalogue-of-machines.md#el-último-día) |
| "whoever made the rule may not start or stop it any more" (quien creó la regla ya no puede arrancarla ni pararla) | Perdió el rol. Alguien que pueda abre **Change…** y la guarda. Ahora es suya |
| "The user ana, with whose permission it works, may not start or stop any machine now" (el usuario ana, con cuyo permiso funciona, no puede arrancar ni parar ahora ninguna máquina) | Lo mismo, en una regla a una hora para una etiqueta. También hay un aviso. Haz lo mismo |
| Una regla para una etiqueta dice "0 machines now" (0 máquinas ahora), y hay máquinas con esa etiqueta | Su dueño todavía puede usar otras máquinas, pero no esas. Hay un aviso cuando ha pasado su hora, si la regla llegaba antes a alguna de ellas. Haz lo mismo |
| Se la saltó | El nodo estaba apagado a esa hora. De un arranque o una parada con más de diez minutos de retraso solo se avisa. De una regla con dos horas, se hace lo que cuenta ahora |
| **Paused itself** | Actuó demasiadas veces. Mira **The last times** antes de dejarla seguir |
| Nunca ve una máquina | Está [protegida](62-high-availability.md): el clúster decide si está encendida. O es un contenedor: las reglas no los tocan |

**Cambian los relojes.** Lo que el reloj se salta en primavera se hace en el salto. Lo que ocurre dos veces en otoño se hace la primera. La lista de fechas lo dice.

**La máquina se mueve.** Sus horas [van con ella](61-moving-machines.md), si quien creó la regla tiene una cuenta de la empresa que el otro nodo conoce. Si no, se dice antes de moverla. Las reglas que esperan algo se quedan en su nodo.

## Pruébalo

**1.** Tienes una regla que apaga las máquinas de ventas a las 20:00. El jueves trabajan hasta medianoche. ¿Qué haces?

<details><summary>Respuesta</summary>

En el menú de la regla, el jueves, **Leave out** con la fecha de esa noche. El viernes funciona como siempre. Si solo hace falta una de ellas, basta con volver a arrancarla después de las 20:00.

</details>

**2.** Crea una regla que te avise cuando falle una copia de seguridad, de cualquier máquina. ¿Qué suceso es, y cómo la pruebas sin romper una copia?

<details><summary>Respuesta</summary>

**A backup of one of its machines fails** (falla una copia de seguridad de una de sus máquinas), con **Any that I may see**. Marca **Say also why** si los mensajes se quedan en la empresa. **Try it…** envía una prueba. El recuadro con las últimas 200 tareas también dice si habría actuado.

</details>

**3.** Alguien del equipo creó todas las reglas, y cambia de departamento. Mañana pierde su rol. ¿Qué pasa esta noche, y mañana por la noche?

<details><summary>Respuesta</summary>

Esta noche, todo como siempre. Mañana por la noche, nada. De las reglas sobre máquinas elegidas de una en una hay un aviso, cuando ha pasado su hora. De las que son a una hora para una etiqueta hay uno enseguida si esa persona no puede arrancar ni parar ahora ninguna máquina. Si todavía puede con otras, hay uno cuando ha pasado su hora, si la regla llegaba antes a alguna máquina. Las que esperan a que ocurra algo no dicen nada de las máquinas que ya no ven. Si se desactiva o se borra el usuario, hay un aviso por cada regla. Así que no esperes a los avisos. Antes de ese día, abre cada una con **Change…** y guárdala: desde entonces es tuya. **With the permission of** dice cuáles quedan.

</details>

## Para saber más

- [Acciones programadas](../../SCHEDULE.md) y [Reacciones](../../REACTIONS.md): todos los límites, y qué pasa si el nodo falla a la mitad. En inglés.
- [Automatizar](72-automation.md), para lo que no puede hacer una regla: varios pasos, o condiciones.
- Siguiente: [Cómo debería estar el nodo](74-how-the-node-should-be.md).
