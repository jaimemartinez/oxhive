<!-- made from b10eca0a, text f5a6e943fe5b -->
# Otro sitio

[English](../33-another-site.md)

Al final de este capítulo una máquina de la tienda podrá seguir en la oficina, con unos minutos de trabajo perdidos como mucho, y lo habrás ensayado. Necesitas dos servidores con Oxhive, y la
[segunda copia](32-far-copies.md#en-otro-servidor-de-oxhive) de uno de ellos en el otro. Ten a mano su clave de recuperación.

## Una copia de seguridad no basta cuando no hay tiempo

Con una copia de anoche, la tienda pierde un día de pedidos. Y después de un incendio alguien tiene que restaurar mientras la tienda espera. Copiar una máquina a otro sitio todo el tiempo responde a las dos cosas: cada pocos minutos viaja un **punto**, que son
todos sus discos en un instante, y el otro servidor ya tiene lo que necesita para arrancarla.

![La tienda envía puntos de la máquina, y cada uno tarda en llegar. Si se pierde, la oficina sigue desde el último que llegó entero, y lo que vino después se pierde](img/33-points.svg)

Mira el final de la línea. **No es un espejo**. Lo que se hizo desde el último punto entero se pierde. Si tu negocio no puede perder ni un pedido, el programa que recibe los pedidos tiene que enviarlos él mismo a dos lugares.

Tampoco sustituye a las copias de seguridad. Solo se quedan los 12 últimos puntos de cada máquina: si alguien borra un archivo, o un programa los cifra todos, en una hora los puntos también tienen el daño. Para eso están las [copias de seguridad](30-backups.md).

## Las tres maneras de usarlo

![Ensayar y mover aquí no pierden nada. Tomar el relevo es para cuando ya no hay tienda: la máquina arranca desde su copia, y se pierden los últimos minutos](img/33-three-ways.svg)

- **Rehearse…** (ensayar), para saber que funciona. Cada mes.
- **Move here…** (mover aquí), para lo que se sabe de antemano: obras en el edificio, un corte de luz anunciado, un servidor nuevo.
- **Take over…** (tomar el relevo), para el día en que ya no hay tienda.

Hay un peligro, y no es perder datos. Es tener **la misma máquina en marcha en los dos lugares**: las mismas direcciones, y unos pedidos en una y otros en la otra, que nadie puede volver a juntar. Mucho de lo que
sigue, y de lo que la página se niega a hacer, está ahí para impedirlo.

## 1. En la tienda: copia la máquina todo el tiempo

1. En la página de la máquina, en sus copias, donde dice **Not copied to the other site all the time** (no se copia al otro sitio todo el tiempo), pulsa **Copy it…** (copiarla).
2. **At most behind** (como mucho, de retraso): cuántos minutos de trabajo puedes perder. De 2 minutos a una semana, y propone 15. Un número menor crea más tráfico.
3. **The other site can ask for it** (el otro sitio puede pedirla): márcalo si la oficina puede **mover** la máquina. Sin eso, la oficina solo puede tomar el relevo.
4. **Save** (guardar).

La página de la máquina dice ahora cuánto retraso lleva la copia. En **Backups** (copias de seguridad), **The other site** (el otro sitio) lo dice de todas: **1 machine, all less than a minute behind** (1 máquina, todas con menos de un minuto de retraso). Si alguna lleva más retraso que su límite, la página y un aviso lo dicen.

El primer punto tiene la máquina entera, así que tarda lo mismo que una [primera copia lejos](32-far-copies.md#una-línea-lenta). Los siguientes solo tienen lo que cambió. En nuestra prueba la máquina escribe un pedido cada cinco segundos, y cada punto era de 2 MiB y tardaba 1 segundo, con los dos servidores en el mismo ordenador.
Con una línea, mira lo que escribe la máquina en el tiempo que elegiste, y lo que envía tu línea en ese mismo tiempo. Si lo primero es más, la copia nunca llegará a tiempo.

## 2. En la oficina: abre las copias

Haz esto el primer día. El día del incendio, el papel con la clave puede estar en la tienda.

1. En **Backups**, en **From other servers** (de otros servidores), pulsa **Machines** (máquinas). Se abre **Machines of other sites** (máquinas de otros sitios).
2. Junto a `shop-site`, pulsa **Open…** (abrir). Escribe la clave de recuperación de la segunda copia, y **Open**.

Debajo están sus máquinas, cada una con la antigüedad de su última copia. Si allí se borró una máquina y otra ocupó su número, solo la nueva está en la lista. Las demás están en **Show older** (mostrar las anteriores). Desde ahora la oficina puede leer todo lo que hay en ellas: da la clave solo a una oficina de confianza.

Y desde ahora la tienda **pregunta a la oficina antes de arrancar** una de esas máquinas. Es parte de no tener dos.

## 3. En la oficina: haz un plan

Un plan se escribe un día tranquilo, para un día que no lo será.

1. Pulsa **New plan…** (plan nuevo) y dale un **Name** (nombre), como `the-shop`, la tienda.
2. En **Machines**, elige el paso de cada una. Las de **Step 1** (paso 1) arrancan juntas, y **Step 2** empieza cuando están en marcha. Primero lo que necesitan las demás: nombres, usuarios, bases de datos. Después los programas que las usan.
3. En **Networks** (redes), di qué red de la oficina es cada una de la tienda. Vacío es sin red. Una máquina con una red que el plan no tiene no arranca.
4. Si quieres, di cómo se llama aquí cada una, en **Name here** (nombre aquí) y **Number here** (número aquí). Vacíos, conserva los que tiene, o recibe otros si los tiene una máquina de la oficina.
5. **After each step wait** (después de cada paso, esperar): 20 segundos, si no dices otra cosa. Con **Wait also until the guests answer** (esperar también a que respondan los invitados), cada paso espera a sus sistemas, hasta 5 minutos. Necesitan el [agente invitado](10-machines.md).
6. **Save**.

Piensa ahora también en las direcciones. Si la máquina tiene una dirección fija de la tienda, en la red de la oficina no la encontrará nadie. O los dos sitios tienen la misma red, o la máquina recibe su dirección de cada uno, o alguien tiene que cambiar un nombre en el DNS. Apunta cuál de las tres.

## 4. En la oficina: ensáyalo

Hasta entonces el plan dice **Never rehearsed: nobody knows whether it works** (nunca ensayado: nadie sabe si funciona).

1. Pulsa **Rehearse…** y **Rehearse**.
2. Sus máquinas arrancan en la oficina desde sus últimas copias, **sin ninguna red**, y se borran al final.

El nuestro tardó 21 segundos, 20 de ellos la espera del paso. Mientras tanto la tienda siguió recibiendo pedidos. El plan dice después **Rehearsed on … : everything was up in …** (ensayado el …: todo estaba en marcha en …), y **What was done** (lo que se hizo) tiene el detalle de cada máquina.

![La página del otro sitio, con un plan que se ensayó, sus tres botones, y la antigüedad de la última copia de cada máquina](../img/33-plan.png)

En la imagen, "Its last copy is 3m 10s old" dice que su última copia es de hace 3 minutos y 10 segundos.

Un ensayo dice que las máquinas arrancan, y cuánto tardan. No dice que la gente pueda llegar a ellas, porque no tienen red. Para eso, muévelas un día de verdad.

## 5. Muévela, sin perder nada

Lo hicimos con la máquina que recibe los pedidos.

1. En la oficina, en el plan, pulsa **Move here…** y **Move them here** (moverlas aquí).
2. La página dice **Shutting down there** (apagándose allí). La tienda apaga la máquina, envía sus últimos cambios, y la entrega.
3. Solo entonces la arranca la oficina: **Running** (en marcha).

Si un invitado no se apaga en 3 minutos, o falla otra cosa, todas siguen en la tienda.

Estos son los pedidos de la máquina, leídos en la oficina. El plan terminó después de 35 segundos. Los pedidos se detuvieron más tiempo, 2 minutos y 22 segundos, porque la máquina tiene que apagarse en un lugar y arrancar su sistema en el otro, en un ordenador que ese día estaba muy ocupado:

```text
order 287 at 16:49:33
order 288 at 16:49:38
order 289 at 16:52:00
order 290 at 16:52:05
```

No falta ninguno. En la tienda la máquina sigue en la lista, apagada. Si alguien pulsa allí **Start** (arrancar), la respuesta dice que se entregó al otro sitio y puede estar en marcha allí, y que para volver a tenerla aquí hay que devolverla desde allí:

```text
The machine was handed over to the other site, and it may be running there. To have it here again, give it back from there
```

## 6. Toma el relevo, cuando ya no hay tienda

Matamos a la vez el servidor de la tienda y su máquina, como haría un incendio. El último pedido que recibió la tienda fue este:

```text
order 344 at 17:00:35
```

1. En la oficina, en el plan, pulsa **Take over…**. Dice qué antigüedad tiene la copia más antigua. Eso es lo que faltará.
   Decides con esa antigüedad, y sale de los relojes de los dos servidores. Los dos tienen que estar en hora: `timedatectl` dice `System clock synchronized: yes`.
   ![El diálogo para tomar el relevo, con la antigüedad de las copias, y sin marcar la casilla que dice que el otro servidor está apagado](../img/33-take-over.png)

2. La primera vez, pulsa **Take them over** (tomar su relevo) sin marcar la casilla. Si la tienda sigue ahí, corta la red de sus máquinas y lo dice, y la oficina las arranca. Si en un minuto no responde nadie, no arranca nada. El mensaje dice que el otro sitio no ha confirmado que soltó 1 de las máquinas, y que si sabes que su servidor está apagado, lo digas y vuelvas a tomar el relevo:

   ```text
   The other site has not confirmed that it let 1 of the machines go. If you know that its server is off, say so and take them again
   ```

3. Ahora averígualo. Llama a la tienda, o a alguien que esté cerca. Que la oficina no llegue a ella no significa que esté apagada: quizá solo está cortada la línea, y la tienda sigue recibiendo pedidos.
4. Si sabes que está apagado, **Take over…** otra vez, marcando **I know that the server of shop-site is off, or that those machines are not running there** (sé que el servidor de shop-site está apagado, o que esas máquinas no están en marcha allí).

> **Cuidado.** Esta casilla es el único punto donde un error da dos máquinas. No la marques porque lo supones.

La segunda vez el plan tardó 21 segundos. Esto es lo que tenía la máquina cuando volvió a estar en marcha:

```text
order 341 at 17:00:20
order 342 at 17:03:08
```

Faltan tres pedidos, los de los últimos 15 segundos en la tienda. Ahora hay otro pedido 342, que no es el que tiene un cliente en su tique. Así que cuando tomes el relevo, apunta la hora de la copia y busca lo que vino después: tiques, correo, el banco.

Cuando volvió el servidor de la tienda, no arrancó su máquina. Pregunta a la oficina antes de arrancar una máquina que puede estar en las dos, y dijo que el otro sitio tomó su relevo y puede estar en marcha allí, y que para volver a tenerla aquí hay que devolverla desde allí:

```text
The other site took this machine over, and it may be running there. To have it here again, give it back from there
```

Así que nadie tiene que correr a la tienda a apagarla.

## 7. Vuelve

Decide primero cuál de las dos máquinas es la buena, porque solo una sigue.

**Sin lo que se hizo en la oficina.** Para un traslado del que te arrepientes enseguida, o un relevo tomado por error. Lo que hizo la oficina se pierde.

1. En la oficina, apaga su máquina y bórrala.
2. En **Other sites** (otros sitios), en esa máquina, **Give it back…** (devolverla). Mientras la máquina siga en la oficina, esto se rechaza.
3. La tienda puede volver a arrancarla, como estaba allí. Si estaba en marcha cuando se tomó el relevo, arranca sola.

**Con lo que se hizo en la oficina.** Es lo habitual después de un incendio, y es el mismo trabajo en la dirección contraria:

1. En la tienda, deja que la oficina guarde copias allí, como en el paso 1 con los dos sitios cambiados. En la oficina, copia la máquina a ella todo el tiempo.
2. En la tienda, abre esas copias, haz un plan y ensáyalo. La primera copia es entera. La nuestra, de 1.8 GB, tardó 97 segundos entre dos servidores del mismo ordenador. Por una línea de verdad, cuenta horas.
3. Cuando la gente haya terminado por hoy, pulsa **Move here…** en la tienda.

Nuestro plan tardó 33 segundos, y no faltó ningún pedido. El último en la oficina y el primero en la tienda:

```text
order 370 at 17:05:31
order 371 at 17:07:59
```

Los dos minutos y medio que hay entre ellos son su sistema apagándose y arrancando, en un ordenador que estaba ocupado con otro trabajo.

La máquina antigua sigue en la tienda, apagada, con el número 100. Así que la que volvió a casa recibió otro número y otro nombre, `shop-restored101`. Puedes elegir los dos antes, en **Name here** y **Number here** del plan. Tienen que estar libres: si quieres su nombre antiguo, cambia antes el nombre de la máquina antigua, por ejemplo a `shop-old`. A una máquina que ya tiene un nombre como `shop-restored101` se le propone `shop` si aquí no lo tiene nadie.

Mira bien la que volvió a casa, y solo entonces borra la antigua. Mira también si las [copias automáticas](30-backups.md) toman la nueva.

La copia en la otra dirección se detiene sola: la oficina entregó la máquina, así que no envía nada más de ella. Deja todo como estaba antes del incendio:

1. En la oficina, borra su máquina, cuando la de la tienda esté bien.
2. En la tienda, en **Other sites**, borra el plan que la trajo a casa.
3. En la tienda, activa la copia de la máquina que volvió a casa, como en el paso 1.
4. En la oficina, borra el plan antiguo, que es para la máquina de antes, y haz uno nuevo. Ensáyalo: hasta entonces la tienda vuelve a no tener salida.

## Qué puede ir mal

**The copy of machine … in the other site is late** (la copia de la máquina … en el otro sitio lleva retraso), entre los avisos. La línea es más lenta que lo que escribe la máquina, o está cortada. **Change…** (cambiar) muestra el último intento y cuánto envió. Dale más minutos, o una línea más rápida.

**The other site does not answer. If it is gone, take the machines over instead.** (El otro sitio no responde. Si ya no existe, toma el relevo de las máquinas.) Pulsaste **Move here…** y la tienda no está.

**On its server nobody allowed the other site to ask for this machine.** (En su servidor nadie permitió que el otro sitio pida esta máquina.) Marca **The other site can ask for it** en la tienda.

**Its guest did not shut down in 3 minutes.** (Su invitado no se apagó en 3 minutos.) La máquina sigue en la tienda. Puede que una ventana esté esperando a alguien, o que el sistema no oiga el botón. El [agente invitado](10-machines.md) ayuda.

**The plan calls it … here, and machine … has that name.** (El plan la llama aquí …, y la máquina … tiene ese nombre.) No se tocó nada. **Change…** en el plan, o cambia el nombre de la máquina que lo tiene. Lo mismo se dice de un número. Tomar el relevo no se detiene por esto: la máquina recibe un nombre libre, y **What was done** dice cuál.

**It was deleted there** (se borró allí), **Its server does not have it** (su servidor no la tiene) o **It is not copied from there any more** (ya no se copia desde allí). La tienda no puede entregar esa máquina, y el plan dice cuál es en menos de un minuto. Sácala del plan, o toma su relevo desde su última copia si la quieres de vuelta. Si está allí pero no se copia, cópiala otra vez como en el paso 1.

**The plan does not say which network is … here.** (El plan no dice qué red es aquí ….) La máquina tiene una tarjeta de red nueva desde que se hizo el plan. **Change…** en el plan. Un ensayo cada mes encuentra estas cosas.

**The other site has not confirmed that it let … of the machines go.** (El otro sitio no ha confirmado que soltó … de las máquinas.) La tienda no respondió en un minuto, y no se arrancó nada. Ve a mirar si está apagada, o llama a alguien que pueda. Solo entonces marca la casilla.

**This machine can also be started in the other site, which cannot be asked now.** (Esta máquina también se puede arrancar en el otro sitio, al que ahora no se puede preguntar.) Estás en la tienda y no llega a la oficina. Si sabes que la máquina no está en marcha allí, **Start without asking…** (arrancar sin preguntar).

**The plan … was cut when this server stopped.** (El plan … se cortó cuando se paró este servidor.) Se reinició a la mitad la propia oficina. Sigue solo, salvo que haya pasado más de una hora o se haya parado cuatro veces. Entonces la página nombra lo que está apagado en los dos sitios, con **Go on with it…** (seguir con él) y **Give it back…**.

**High availability protects this machine, and its other nodes do not know about the other site: take that protection away first.** (La alta disponibilidad protege esta máquina, y sus otros nodos no saben nada del otro sitio: quita antes esa protección.) Una máquina todavía no puede tener las dos cosas.

**The copies of … are encrypted: give their recovery key first.** (Las copias de … están cifradas: da antes su clave de recuperación.) Alguien las cerró. **Open…** otra vez.

## Pruébalo

**1.** La copia de la máquina está puesta a 15 minutos. A las 11:00 se pierde la tienda. A las 11:20 tomas el relevo de la máquina. ¿Cuánto se pierde?

<details><summary>Respuesta</summary>

Lo que se hizo desde el último punto que llegó entero: 15 minutos como mucho si iba a tiempo, o sea, desde las 10:45. Los 20 minutos hasta que pulsaste el botón no pierden nada más, porque la tienda ya no recibía pedidos. Son tiempo sin servicio.

</details>

**2.** La oficina no llega a la tienda. ¿Puedes marcar que su servidor está apagado y tomar el relevo?

<details><summary>Respuesta</summary>

Todavía no. Desde la oficina, que esté cortada la línea se ve igual. Si la tienda está trabajando, sus clientes están allí haciendo pedidos, y habría dos máquinas. Llama. Si nadie puede decirlo, pide a alguien que vaya y apague el servidor, y entonces toma el relevo.

</details>

**3.** Ensaya un plan. Después busca en la tienda y en la oficina lo que dejó.

<details><summary>Respuesta</summary>

Nada. En la tienda la máquina no lo notó. En la oficina, las máquinas del ensayo se borran al final, y lo que queda es una línea en **What was done**, con lo que tardó cada una.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Copy it…**, **Change…** | Página de la máquina, en sus copias | Enviar sus puntos todo el tiempo. No con alta disponibilidad. Si la máquina se mueve a otro nodo, ponlo allí otra vez | Administrador de la máquina |
| **Stop copying it…** (dejar de copiarla) | En **Change…** | Lo que hay allí se queda, y envejece | El mismo |
| **The other site** | **Backups** | Cuánto retraso llevan | Quien ve las máquinas |
| **Start without asking…** | Página de la máquina, parada | Cuando no se puede preguntar al otro sitio. Solo si sabes que no está en marcha allí | Administrador de la máquina |
| **Start here anyway…** (arrancar aquí de todos modos) | Página de la máquina, cuando está en el otro sitio | Lo mismo, y el mismo peligro | El mismo |
| **Open…** | **Backups**, **From other servers**, **Machines** | Dar la clave, para que sus máquinas puedan arrancar aquí | Administrador de todo, en el navegador |
| **Close…** (cerrar) | El mismo lugar | Olvidar la clave. Las copias se quedan | El mismo |
| **New plan…**, y **Change…**, **Delete…** (borrar) en su menú | El mismo lugar | Qué máquinas, en qué orden, con qué redes, y cómo se llaman aquí | El mismo |
| **Rehearse…** | En el plan | Arrancarlas sin red, medir, borrarlas. Mientras tanto necesitan memoria aquí | El mismo |
| **Move here…** | En el plan | Sin perder nada. La tienda tiene que responder | El mismo |
| **Take over…** | En el plan | Desde las últimas copias | El mismo |
| **Cancel** (cancelar) | Mientras se ejecuta un plan | Las máquinas que se pidieron siguen allí | El mismo |
| **Go on with it…** | Cuando se cortó un plan | Terminarlo | El mismo |
| **Give it back…** | En una máquina que se tomó y no está aquí | El otro sitio puede volver a arrancarla | El mismo |
| **What was done** | Debajo | Las diez últimas ejecuciones, máquina a máquina | El mismo |

Los campos:

| Campo | |
|---|---|
| **At most behind** | Minutos, de 2 a 10 080, que es una semana. 15 por defecto |
| **The other site can ask for it** | Permite que se mueva. Desactivado por defecto |
| **Recovery key or passphrase** (clave de recuperación o frase de contraseña) | La de la segunda copia del otro servidor |
| **Name** | Del plan. Letras, cifras, puntos, guiones y guiones bajos, hasta 40 |
| **Machines** | **Not in this plan** (no está en este plan), o de **Step 1** a **Step 8** |
| **Name here** | Letras, cifras, puntos, guiones y guiones bajos, hasta 63. Vacío conserva el que tiene, si está libre |
| **Number here** | De 100 a 999999. Vacío conserva el que tiene, si está libre |
| **Networks** | Para cada una de allí, una de aquí, o sin red |
| **After each step wait** | Segundos, hasta una hora. 20 por defecto |
| **Wait also until the guests answer** | Hasta 5 minutos. Desactivado por defecto |
| **I know that the server of … is off, or that those machines are not running there** | Solo al tomar el relevo |

## Para saber más

- [Seguir en otro sitio](../../PROTECTION.md#going-on-in-another-site): lo que escribe cada servidor antes de hacer nada, para que un corte a la mitad no deje dos. En inglés.
- [Alta disponibilidad](62-high-availability.md): la misma idea entre nodos de un mismo lugar, sin esperar a nadie.
- Siguiente: [Después de un ataque](34-after-an-attack.md).
