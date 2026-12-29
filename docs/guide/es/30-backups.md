<!-- made from 425bb2d7, text a80c1d0fbbb2 -->
# Copias de seguridad

[English](../30-backups.md)

Al final de este capítulo tus máquinas se copiarán cada día sin ti, a otra unidad, cifradas si quieres, y
sabrás que las copias son buenas. Necesitas un nodo con una máquina: [La primera máquina](02-first-machine.md).
La diferencia entre una instantánea y una copia de seguridad está en [Las ideas](00-ideas.md).

Lee [Restaurar](31-restore.md) justo después de este. Hasta que no hayas restaurado una máquina una vez, no sabes si puedes.

## Qué es aquí una copia de seguridad

Una copia de seguridad es una copia de todos los discos de una máquina en un instante, con sus ajustes. Solo con ella puedes volver a tener la máquina,
en este nodo o en otro.

### Cada una está completa

![Dos copias tienen la lista de sus trozos. El repositorio guarda cada trozo una vez, y al borrar una copia solo se borra lo que no usa ninguna otra](img/30-pieces.svg)

El lugar donde se guardan las copias de seguridad se llama **repositorio** (repository). Es una carpeta. Oxhive corta los discos en trozos de hasta 1 MiB, y cada
trozo distinto se guarda una vez, por muchas copias que lo tengan. El espacio vacío no se guarda.

De ahí salen tres cosas:

- La primera copia de una máquina es grande. Las siguientes solo ocupan el espacio de lo que cambió.
- Puedes borrar cualquier copia, también la primera, y las demás siguen completas. No hay una cadena que se rompa.
- Diez máquinas hechas desde el mismo sistema comparten los trozos de ese sistema.

Tiene un precio. Si la unidad daña un trozo, quedan dañadas todas las copias que lo usan. Por eso las copias se vuelven a leer, y por eso importa una
[segunda copia](32-far-copies.md) en otra unidad.

### Se copia en marcha

![La máquina sigue en marcha. La copia de seguridad es una copia de un instante, y se vuelve a leer antes de darla por buena](img/30-one-instant.svg)

No tienes que apagar nada. En el instante de la copia, Oxhive empieza a apartar el contenido antiguo de lo que la máquina
sobrescribe. La copia lee los discos tal como estaban en ese instante, aunque tarde una hora.

Lo que solo estaba en la memoria de la máquina no está en sus discos, así que no está en la copia. Hay dos casos:

| | Qué tiene la copia | Qué dice la página |
|---|---|---|
| La máquina tiene el agente invitado, y responde | El sistema escribió lo que tenía pendiente y esperó un momento. Sus archivos están en orden | Nada, es el caso bueno |
| No tiene agente, o no responde | Lo que habría en el disco si se hubiera ido la luz | **Consistent as after a power cut** (coherente como después de un corte de luz) |

El **agente invitado** (guest agent) es un pequeño programa dentro de la máquina, llamado `qemu-guest-agent`. Los sistemas modernos arrancan bien después de un corte de luz, y
el segundo caso también funciona. De todos modos, instala el agente en lo que importa: [Máquinas](10-machines.md) dice cómo. La máquina
de este capítulo no lo tenía, así que sus copias son del segundo caso.

Una base de datos puede necesitar más que eso. También vale la pena tener su propio volcado, hecho cada noche dentro de la máquina antes de la copia: se puede leer
en cualquier ordenador, con cualquier versión.

### Solo es buena cuando se ha vuelto a leer

Después de escribir una copia, Oxhive vuelve a leer los trozos nuevos y los compara. Solo entonces está **Verified** (verificada), y solo las verificadas cuentan cuando se borran las
antiguas. Los trozos que comparte con una copia anterior se leyeron cuando se hizo aquella.

La que haces a mano se lee enseguida. Las automáticas se hacen primero todas, y después se leen de una en una, para que ninguna máquina espere a la lectura de
otra. Mientras tanto dicen **Not checked yet** (todavía sin comprobar), y la que se está leyendo dice **Being checked** (comprobándose).

## La primera, a mano

![La página de las copias. Las primeras filas dicen cómo se hacen. Debajo, cinco copias de dos máquinas, una de ellas hecha a mano y protegida](../img/30-page.png)

Los ejemplos de este capítulo son de una tienda pequeña: la máquina 100, `shop`, con un disco de 4 GiB para su sistema y otro de 2 GiB con sus
pedidos, sus facturas y sus fotografías. Cada cinco segundos llega un pedido nuevo, así que después podremos ver exactamente qué tiene una copia. Las imágenes
son de la tienda unos años más tarde, con discos más grandes.

1. Abre la máquina y, en **Backups** (copias de seguridad), pulsa **Back up now** (hacer una copia ahora). La misma acción está en su menú en todas las listas.
2. Una línea muestra cuánto se ha leído. Puedes seguir trabajando, también dentro de la máquina. **Cancel** (cancelar) la detiene, y no queda ninguna copia.
3. Cuando termina, la copia está en la lista con su fecha y **Verified**.

Ahora púlsalo otra vez. Estas son las cifras de la tienda, de la página **Backups**:

| | Datos | Espacio añadido | Tiempo |
|---|---|---|---|
| Primera, en marcha | 1.8 GiB | 772 MiB | 45 s |
| Segunda, unos segundos después, en marcha | 1.8 GiB | 2 MiB | 1.5 s |
| Tercera, con la máquina apagada | 1.8 GiB | 2.6 MiB | 30 s |

**Data** (datos) es lo que tienen los discos, sin la parte vacía. **Space added** (espacio añadido) es lo que necesitó esta copia y no estaba en el repositorio. La
segunda fue rápida porque QEMU anota lo que cambia mientras una máquina está en marcha, y solo se leyó eso. Esas notas están en la memoria: después de que una
máquina haya estado apagada se lee todo una vez, aunque casi no se guarde nada.

Los tiempos son de un servidor ocupado con una compilación lenta de Oxhive. Los tuyos serán otros.

> **Cuidado.** En este momento la copia está probablemente en la misma unidad que la máquina. La página lo dice. Si esa unidad se rompe, pierdes las dos. Sigue
> hasta [otra unidad](#en-otra-unidad) antes de confiar en ella.

## Cada día, sin ti

Abre **Backups** y, en **Automatic** (automáticas), pulsa **Change…** (cambiar).

1. **Back up** (hacer una copia) dice cada cuánto: cada 6 horas, cada 12, cada día, cada semana. El diálogo propone cada día.
2. **Begin** (empezar) dice a qué horas: a cualquier hora, desde una hora, o solo entre dos horas. [Más abajo](#a-qué-horas) está explicado.
3. Los cinco números dicen cuántas se quedan. [Otra sección](#cuáles-se-quedan) ayuda a elegirlos.
4. La página dice cuánto trabajo podrías perder con esas horas, y qué haría la regla con las copias que hay ahora, antes de que la guardes.
5. **Save** (guardar).

![El diálogo de las copias automáticas, cada día entre las 22:00 y las 06:00. Se podrían perder hasta 32 horas de trabajo. Debajo, se irían 30 copias de 40, y dice por qué se quedan las demás](../img/30-rule-dialog.png)

En la imagen, "last of its day" es la última de su día, y "last of its week", la última de su semana.

Es para todas las máquinas y contenedores del nodo, también los que crees mañana. Las máquinas se copian una detrás de otra, para no pedirlo todo a las unidades
a la vez. Si una falla, se vuelve a intentar una hora después. Las hechas a mano también cuentan.

Una máquina apagada también se copia. Si no cambió nada, apenas ocupa espacio.

### A qué horas

| **Begin** | Qué ocurre |
|---|---|
| **At any hour** (a cualquier hora) | Una máquina se copia cuando su última copia buena es tan antigua como dijiste. La primera ronda empieza en menos de un minuto |
| **From an hour on** (desde una hora) | Esa hora es el primer turno de cada día, y los demás se cuentan desde ella. Cada 6 horas desde las 22:00 es a las 22:00, 04:00, 10:00 y 16:00 |
| **Only between two hours** (solo entre dos horas) | Lo mismo, pero ninguna empieza fuera. La que ha empezado sigue hasta que termina, también después de la última hora |

Las horas son las del reloj del nodo, y el diálogo dice su zona horaria y cuándo es la próxima vez. Cuando el reloj cambia al horario de verano o de invierno, las 22:00
siguen siendo las 22:00.

> **Conviene saber.** La zona horaria del nodo es la que elegiste al [instalarlo](01-install.md). La dice `timedatectl`, y la cambia `timedatectl set-timezone Europe/Madrid`.
> Los nombres son los de `timedatectl list-timezones`. No hace falta reiniciar Oxhive. También se cambia desde la página, en [How it should be](74-how-the-node-should-be.md) (cómo debería estar).

Un tramo tiene un precio. Con una copia cada hora de 22:00 a 06:00, la última empieza a las 05:00 y la siguiente a las 22:00. Alguien que trabaja todo el día
podría perder 17 horas de trabajo. El diálogo dice esa cifra antes de que guardes: **You could lose up to 17 hours of work.** (Podrías perder hasta 17 horas de trabajo.) Con una al día entre las mismas horas dice 32, porque
una copia puede empezar a las 22:00 y la de la noche siguiente a las 06:00. Si es demasiado, deja **At any hour**. Mientras una
máquina está en marcha, una copia solo lee lo que cambió.

**Si el nodo estuvo apagado** durante todo el tramo, hace una copia de cada máquina en cuanto vuelve, por muchas que se perdiera. Si vuelve a las nueve de la
mañana con todo el mundo trabajando, quizá prefieras **Wait for the next time** (esperar a la próxima vez).

Si el tramo es demasiado corto para todas las máquinas, las que se quedaron sin turno van primero en el siguiente, la de la copia más antigua antes que las demás. La página y un aviso lo dicen, con lo que tarda más o menos
una copia de cada una. Alarga el tramo.

> **Conviene saber.** Con horas, una máquina sin ninguna copia espera a su primer turno. Haz tú la primera, con **Back up now**.

### Cuáles se quedan

![Un calendario de tres meses donde una regla deja los últimos siete días, una a la semana y una al mes](img/30-rule.svg)

Si se quedaran todas, la unidad se llenaría. Si solo se quedaran las siete últimas, un archivo borrado por error hace dos semanas estaría perdido. Por eso una regla
conserva muchas de las recientes y pocas de las antiguas.

| Campo | Qué conserva |
|---|---|
| **Keep the newest** (conservar las más nuevas) | Ese número de las últimas, se hicieran cuando se hicieran |
| **One a day for** (una al día durante) | La última de cada uno de los últimos días que tienen alguna |
| **One a week for** (una a la semana durante) | La última de cada una de las últimas semanas. Empiezan en lunes |
| **One a month for** (una al mes durante) | La última de cada uno de los últimos meses |
| **One a year for** (una al año durante) | La última de cada uno de los últimos años |

Una copia se queda si la quiere alguna línea. Las líneas no se suman: la copia de hoy es a la vez la última de su día, de su semana y de su mes. En el
dibujo, 7 días, 4 semanas y 3 meses no son 14 copias sino 11.

Un buen comienzo son 7 días, 4 semanas y 6 meses. [Un plan de copias de seguridad](35-a-plan-of-backups.md) muestra cómo decidirlo con tus propias cifras.
Si no tocas nada, se quedan las 7 más nuevas.

Lo que la regla nunca hace:

- Nunca borra una copia que hiciste a mano. Esas las borras tú.
- Nunca borra la más nueva que sea buena, digan lo que digan los números.
- Solo cuenta las verificadas. Si las tres últimas no pasaron su comprobación, las buenas más antiguas se quedan hasta que haya otras buenas nuevas.
- Cuenta días que tienen una copia, no días que pasan. Una máquina que estuvo apagada un mes no pierde nada.
- No borra nada de una máquina cuya última copia [parece un ataque](34-after-an-attack.md), hasta que una persona lo haya mirado.

Los días empiezan a las 00:00 UTC, que puede no ser tu medianoche. Una regla nueva se aplica a una máquina después de su próxima copia automática, y no cuando la guardas.

### Una máquina que es distinta

El menú de cualquiera de sus copias tiene **How long they stay…** (cuánto se quedan). Elige **One of its own** (una propia) y escribe sus números. Cada cuánto se hacen es igual para todo el
nodo; solo cambia lo que se queda.

Esa regla es de este nodo. Si la máquina se mueve a otro, cuenta la regla general del otro hasta que pongas otra allí.

## En otra unidad

Por defecto, las copias van a la carpeta de datos de Oxhive, junto a las máquinas. Sirve para probar, y no sirve de nada el día que se rompe la unidad.

1. Conecta otra unidad y haz que el sistema la monte siempre en el mismo lugar, por ejemplo en `/mnt/backups`. También sirve una unidad de red que el sistema
   tenga montada.
2. En **Backups**, pulsa **Use another drive…** (usar otra unidad). Escribe la carpeta nueva, y la página da las órdenes exactas para ella.
3. Son estos cuatro pasos:

   ```sh
   # The folder, which has to belong to the service
   install -d -o oxhive -g oxhive -m 700 /mnt/backups

   # In the editor that opens, the four lines of the next block,
   # between the two comments: what is below the second one is thrown away
   systemctl edit oxhive

   # In the "args" of the module "vm" add: "--backup-dir", "/mnt/backups"
   nano /etc/oxhive/oxhive.toml

   # See below what happens to the machines
   systemctl restart oxhive
   ```

   ```ini
   [Unit]
   After=mnt-backups.mount
   [Service]
   ReadWritePaths=-/mnt/backups
   ```

   Las dos primeras líneas permiten que la unidad se monte antes de que arranque Oxhive. El guion es lo que deja arrancar a Oxhive, y con él a las máquinas, el día
   que falta la unidad. Por el mismo motivo su línea en `/etc/fstab` necesita `nofail`, como en las [ubicaciones](21-locations.md).

   Las máquinas siguen en marcha cuando se reinicia Oxhive. La excepción son las protegidas por la [alta disponibilidad](62-high-availability.md), que pueden arrancar en
   otro nodo. Las órdenes son las que da la página. No se ejecutaron para este capítulo: las opciones se probaron en un servidor arrancado a mano.

   Si la unidad es de red y deja de responder, la página dice **Its drive has not answered since** (su unidad no responde desde), las copias fallan hasta que responda, y las
   máquinas no lo notan. [Copias lejos](32-far-copies.md#qué-puede-ir-mal) dice qué mirar.

4. Ahora la página dice **Stored in** (guardadas en) y la carpeta nueva. En **Previous backups** (copias anteriores) hay dos botones. **Bring them here…** (traerlas aquí) copia las antiguas y las vuelve a leer.
   Borra tú la carpeta antigua cuando hayas visto que están todas. **Leave them…** (dejarlas) empieza aquí desde nada.

   Hasta que pulses uno de los dos, **no se hace ninguna copia automática**, y la página y un aviso lo dicen. Si no, se volvería a copiar entera cada máquina, y ninguna regla contaría las
   antiguas. Si la unidad antigua se ha ido para siempre, pulsa **Leave them…**. Mientras tanto puedes hacer copias a mano.

Si un día la unidad no está conectada, Oxhive y las máquinas arrancan igual. No se escribe nada en la carpeta vacía donde debería estar la
unidad. Las copias fallan, y la página y los avisos dicen por qué. Cuando conectas la unidad y la montas, con `mount -a`, siguen sin
reiniciar nada.

> **Cuidado.** Versiones anteriores de estos pasos tenían `RequiresMountsFor=/mnt/backups` y no tenían guion. Con esas líneas, un nodo que arranca sin
> la unidad de las copias no arranca ninguna máquina, y nada aparece como fallido. Si el tuyo las tiene, **Backups** lo dice, y **See what to
> change…** (ver qué cambiar) da las líneas que hay que escribir en su lugar.

## Cifradas

Quien se lleva la unidad de las copias tiene todos los discos de todas las máquinas, con su correo, sus facturas y sus contraseñas. Si la unidad
cabe en un bolsillo, o está en un lugar que no es tuyo, cífrala.

![La frase de contraseña y la clave de recuperación abren el mismo candado. Basta con una, y sin las dos nadie puede leer las copias](img/30-two-keys.svg)

Hay dos claves, y cualquiera de ellas lo abre todo:

- La **frase de contraseña** (passphrase). La escribes tú, larga, en un archivo del nodo, porque las copias se hacen de noche sin nadie que la escriba. Tiene al menos 12 caracteres.
- La **clave de recuperación** (recovery key). La crea Oxhive y la muestra una vez. Es para el día en que el nodo, y ese archivo, ya no existan.

Un repositorio se cifra desde que nace. Para cifrar las copias que tienes, creas otro y las traes.

1. En **Backups**, en **Encryption** (cifrado), pulsa **Set up…** (configurar). Escribe la carpeta nueva y el archivo de la frase de contraseña, y sigue las órdenes. Son las de la
   sección anterior y una más, que pide la frase de contraseña y la deja en un archivo que solo puede leer el servicio:

   ```sh
   install -o oxhive -g oxhive -m 400 /dev/stdin /etc/oxhive/backups.key
   ```

   Las opciones que hay que añadir son `"--backup-dir", "/mnt/backups-2", "--backup-key-file", "/etc/oxhive/backups.key"`.
2. Después de reiniciar, **Encryption** dice **Ready to start: the encrypted repository has not been created yet** (listo para empezar: el repositorio cifrado todavía no se ha creado). Pulsa **Create…** (crear) y después **Show the
   recovery key** (mostrar la clave de recuperación).
3. Escribe la clave en papel, o imprímela. Después vuelve a escribirla **desde el papel**. Hasta que no coincida, no se crea nada. Tienes media hora.
   ![La clave de recuperación, y el campo donde se vuelve a escribir desde el papel](../img/30-recovery-key.png)

4. **Create**. Ahora la página dice **On** (activado).
5. En **Previous backups**, **Bring them here…**. Traer los 780 MiB de la tienda tardó casi 3 minutos.

La carpeta antigua sigue ahí y no está cifrada. Cuando la nueva lo tenga todo, bórrala.

> **Cuidado.** Si pierdes la frase de contraseña y también la clave de recuperación, las copias están perdidas. Nadie puede abrirlas, y no hay a quien pedírselo.

Guarda el papel lejos del nodo: en casa, en una caja fuerte, con alguien de confianza. Junto al nodo, el mismo incendio se lleva las dos. En un archivo dentro de una
máquina que está en las copias, no se puede leer el día que hace falta.

Después pruébala. Esto es con el programa que viene con Oxhive y un archivo con lo que hay en el papel, en cualquier ordenador que pueda ver la carpeta:

```sh
oxhive-backup --repo /mnt/backups-2 --key-file paper.key list
```

```text
1798209436-1e49f8e455dc2e1d537070e2  100  shop  verified  [disk-0 4294967296 bytes, disk-1 2147483648 bytes, efi-vars 4194304 bytes]
```

Lo que el cifrado no oculta es cuántas copias hay, cuándo se hizo cada una y más o menos su tamaño. Quien pueda escribir en la
carpeta sigue pudiendo borrarlas. Para eso está la sección siguiente, y [otro lugar](32-far-copies.md).

### Cambiar las claves

`oxhive-backup --repo DIR --key-file KEY passphrase NEW_FILE` cambia la frase de contraseña, y `recovery-key` crea otra clave de recuperación. Después de lo primero, da
al servidor el archivo nuevo. Ninguna de las dos vuelve a escribir las copias, y eso tiene una consecuencia: quien conocía la clave antigua y se quedó
una copia del pequeño archivo `format.json` todavía puede abrirlas. Si te han robado una clave, crea otro repositorio.

## Copias que nadie puede borrar

Un error, un compañero enfadado o un ladrón con tu contraseña pueden borrar copias. **Protect…** (proteger), en el menú de una copia, lo prohíbe durante unos días.
**Protect new ones** (proteger las nuevas), en la regla, lo hace con cada una al crearla, también con las hechas a mano.

Nadie puede borrar desde Oxhive una copia protegida antes de su fecha, ni siquiera un administrador. La fecha se puede retrasar y nunca adelantar, así que
piensa en el espacio: lo que proteges durante un año se queda un año. Diez años, 3653 días, es el máximo.

Tiene un límite que debes conocer. Es Oxhive quien se niega. Alguien que entre en el sistema del nodo, o que se lleve la unidad, puede borrar los
archivos. De eso solo protege una copia en otro ordenador, con una clave que no puede borrar: [Copias lejos](32-far-copies.md).

## ¿Es buena?

Hay tres respuestas, y cada una dice más que la anterior:

| | Qué demuestra | Cómo |
|---|---|---|
| **Verified** | Todos los bytes que se escribieron se pueden leer y son los mismos | Sola, con cada copia. **Verify again** (verificar otra vez) lee una entera, para saber si la unidad la ha dañado desde entonces, y la repara si puede |
| **Test restore** (prueba de restauración) | Un sistema arranca desde ella | **Test restore** en el menú. Automática en **Test restores** (pruebas de restauración), **Change…** |
| Un ensayo | Tu gente puede trabajar con ella | Tú, siguiendo [Restaurar](31-restore.md), de vez en cuando |

Una prueba de restauración crea una máquina temporal sin red, con 2 procesadores y 4 GiB como máximo, la arranca, la observa y la borra. La original no se
toca. **Result of the test…** (resultado de la prueba) tiene lo que se vio, con una imagen de su última pantalla. Dice **Started** (arrancó) cuando un sistema operativo tomó el control y siguió usando sus
discos. No dice que tu web responda.

Activa la automática, cada semana o cada 30 días. Toma la última copia verificada de cada máquina, de una en una, y no se
ejecuta sin bastante espacio libre y memoria.

## ¿De quién es?

Se borra la máquina 100 y, meses después, otra máquina recibe el número 100. Sus copias no se mezclan: cada máquina tiene una identidad que no se vuelve a usar nunca,
y sus copias la llevan.

Las copias de las máquinas que ya no están se quedan. Ninguna regla las borra, porque la regla era de una máquina que ya no existe.
**Not under any rule** (sin ninguna regla) dice cuántas hay. Cuando lo tengas claro, bórralas a mano.

Las de una versión muy antigua de Oxhive no tienen identidad. La página pregunta por ellas una vez: un botón con el nombre de la máquina abre la lista, con los nombres
que tenían, para que digas si son todas de ella.

## Qué puede ir mal

**The backups are on the same drive as the machines: if it broke, both would be lost.** (Las copias están en la misma unidad que las máquinas: si se rompiera, se perderían las dos.) Es solo un aviso, y tiene razón. Mira [En otra unidad](#en-otra-unidad).

**The backup failed; the machine was not affected. The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the backup: copying it to the data
folder took more than 10 seconds.** (La copia falló; la máquina no se vio afectada. El invitado escribió como siempre y no perdió nada, pero lo que sobrescribió no se pudo conservar para la copia: copiarlo a la carpeta de datos tardó más de 10 segundos.) La unidad de la carpeta de datos está demasiado ocupada, o es demasiado lenta. Para proteger tu máquina, Oxhive renuncia a la copia en lugar de hacer esperar a la
máquina. Se vuelve a intentar en una hora. Si ocurre todos los días, mira qué más usa esa unidad a esa hora, o lleva los datos a una más rápida. En
las pruebas de este capítulo ocurrió en una unidad que escribía 1.4 MB por segundo, y nunca en una que escribía 119.

**There is no space left in the data folder.** (No queda espacio en la carpeta de datos.) Mientras se copia una máquina en marcha, el contenido antiguo de lo que sobrescribe necesita sitio ahí. [Ubicaciones](21-locations.md)
dice cómo hacerlo.

**The backup is damaged in one place, in disk-0 at byte 2242904064.** (La copia está dañada en un lugar, en disk-0 en el byte 2242904064.) Un trozo del repositorio no es lo que se escribió. Cuando una comprobación lo encuentra, Oxhive busca
el mismo trozo en la [segunda copia](32-far-copies.md), y después en los discos de la máquina, también en marcha. Cada trozo tiene un nombre que sale de lo que
contiene, así que uno que cambió desde entonces nunca se toma por el bueno. Si los encuentra todos, la tarea termina bien y dice de dónde salieron. Si no, la copia dice
**Damaged** (dañada), y la tarea dice qué se miró. Entonces haz tres cosas, en este orden:

1. Mira [la salud de la unidad](23-health-of-the-drives.md), también cuando se reparó. En una buena, un bit no cambia solo.
2. Si la segunda copia no estaba conectada, conéctala y pulsa **Repair** (reparar) en el menú de la copia, o en el aviso de la parte de arriba de la página.
3. Si el mensaje dice que se perdió una lista de sus trozos, pulsa **Back up now**. Si la máquina no ha cambiado desde entonces, la copia nueva vuelve a escribir esa lista. **Verify
   again** dice si fue suficiente.

**2 pieces that were put back were damaged again when read from the drive.** (2 trozos que se repusieron estaban dañados otra vez al leerlos de la unidad.) Lo que Oxhive escribe ahí no vuelve igual. No esperes a otra comprobación:
[cambia la unidad](23-health-of-the-drives.md), y guarda las copias en otra. Hasta entonces, lo que tienes es la segunda copia.

Otras copias pueden compartir ese trozo. Dicen **Damaged** desde el momento en que se encuentra, y **Not verified** (sin verificar) cuando ha vuelto, hasta que se lee cada una.

**This backup cannot be deleted: it is protected for 2 days more, and nobody can shorten that.** (Esta copia no se puede borrar: está protegida durante 2 días más, y nadie puede acortarlo.) Es lo que alguien pidió. Espera, o haz sitio de otra manera.

**The encrypted repository in … has not been created yet, so there is nothing in it.** (El repositorio cifrado de … todavía no se ha creado, así que no hay nada en él.) Diste al servidor una clave y una carpeta vacía. Pulsa **Create…**. Si
ahí había un repositorio, no crees nada: su unidad no está montada.

**The backups are not in …: is that drive connected?** (Las copias no están en …: ¿está conectada esa unidad?) La carpeta está ahí y está vacía. Monta la unidad. No se escribió nada en su lugar.

**… is encrypted: its passphrase or its recovery key is needed** (… está cifrado: hace falta su frase de contraseña o su clave de recuperación), **other users can use the key file …: run chmod 600 on it** (otros usuarios pueden usar el archivo de clave …: ejecuta chmod 600 sobre él) y **the passphrase needs at least 12
characters** (la frase de contraseña necesita al menos 12 caracteres) los dice la orden, o el registro cuando arranca el servidor. Dicen qué hacer.

**The record of backup … cannot be read. Nothing is cleaned up until it is deleted.** (La ficha de la copia … no se puede leer. No se limpia nada hasta que se borre.) Sin su ficha no se sabe qué trozos necesita esa copia, así que no se libera espacio. Si hay
una segunda copia, puede que allí esté entera: míralo antes de borrarla aquí.

**No automatic backup is being made.** (No se está haciendo ninguna copia automática.) La carpeta de las copias cambió, y nadie ha dicho todavía qué hacer con las de antes. En **Previous backups**, tráelas o déjalas. Si dice **It could not be
seen whether there are backups in …** (no se pudo ver si hay copias en …), la unidad antigua no está conectada: conéctala, o déjalas si se ha ido para siempre.

**… machines had no turn in the last stretch: it is too short.** (… máquinas no tuvieron turno en el último tramo: es demasiado corto.) Su detalle dice cuánto tarda más o menos una copia de cada una. En **Automatic**, **Change…**, alarga el tramo, o elige solo una hora para empezar.

**The automatic backups begin at any hour** (las copias automáticas empiezan a cualquier hora), entre los avisos, cuando habías elegido horas. El nodo no sabe su zona horaria, o le falta el paquete `tzdata`. Las copias se hacen igual.
`timedatectl` dice la zona, y `timedatectl set-timezone Europe/Madrid` la pone.

**… backups have waited more than a day to be checked** (… copias llevan más de un día esperando a que se comprueben), entre los avisos. Se hacen más deprisa de lo que se pueden volver a leer, así que nadie sabe todavía si son buenas. Ponlas en una unidad más rápida, o hazlas
con menos frecuencia.

**Machine … has no recent backup** (la máquina … no tiene ninguna copia reciente), entre los avisos. Con una copia al día a cualquier hora, llega cuando la última buena tiene un día y medio. Con un tramo espera más: la cifra que dice el diálogo y la mitad más. El motivo está en
**Activity** (actividad), en la última tarea que falló. Los avisos solo llegan a tu correo si [lo configuras](70-every-day.md).

## Pruébalo

**1.** Una regla conserva las 3 más nuevas, una al día durante 5 días y nada más. Las copias se hacen cada 6 horas. ¿Cuántas se quedan?

<details><summary>Respuesta</summary>

Siete o menos. Las 3 más nuevas son de hoy, o de hoy y de ayer. De cada uno de los 5 últimos días se queda la última, y la de hoy ya está
entre las 3. Si las tres últimas son todas de hoy, 3 + 4 = 7. Si solo una es de hoy, las otras dos son de ayer y la última de
ayer es una de ellas: 3 + 3 = 6. El diálogo lo muestra con tus propias copias, sin contar.

</details>

**2.** Haz una copia de una máquina, escribe dentro de ella un archivo de 100 MB, y haz otra. ¿Cuánto espacio añadió la segunda? Ahora borra la primera. ¿Sigue siendo
buena la segunda?

<details><summary>Respuesta</summary>

Añadió lo que ocupa el archivo y poco más. Si es texto o ceros, mucho menos de 100 MB, porque los trozos se comprimen y los vacíos no se guardan. Elige **Verify again** en la segunda
después de borrar la primera: todos los trozos que necesita siguen ahí.

</details>

**3.** Tu clave de recuperación está en un cajón. Demuestra que abre las copias, sin tocar el servidor.

<details><summary>Respuesta</summary>

Escríbela en un archivo, haz `chmod 600` a ese archivo, y ejecuta `oxhive-backup --repo DIR --key-file FILE list`. Si muestra la lista de las copias, es correcta. Borra el archivo después. Si no
entiendes tu propia letra, crea otra clave ahora con `recovery-key`, mientras la frase de contraseña todavía funciona.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Back up now** | Página y menú de una máquina o un contenedor | Una copia que no borra ninguna regla | Operador de la máquina |
| **Cancel** | El mismo lugar, mientras se hace | No queda ninguna copia | Operador de la máquina |
| **Automatic**, **Change…** | **Backups** | Cada cuánto, desde 1 hora hasta un año por la API; a qué horas; qué se queda, hasta 1000 de cada tipo; la protección | Administrador de todo |
| **How long they stay…** | Menú de una copia | Una regla para una máquina | Administrador de la máquina |
| **Protect…** | Menú de una copia | De 1 a 3653 días | Administrador de la máquina |
| **Delete…** (borrar) | Menú de una copia | Para siempre. No afecta a las demás, ni a su segunda copia | Administrador de la máquina |
| **Verify again** | Menú de una copia | La vuelve a leer entera | Operador de la máquina |
| **Test restore**, **Cancel test** (cancelar la prueba), **Result of the test…** | Menú de una copia | Si un sistema arranca. No es para contenedores | Operador de todo |
| **Test restores**, **Change…** | **Backups** | Nunca, cada día, cada semana o cada 30 días | Administrador de todo |
| **Encryption**, **Set up…**, **Create…** | **Backups**, en la página del propio nodo | Un repositorio cifrado. Desde otro nodo no se ofrece | Administrador de todo |
| **Previous backups**, **Bring them here…**, **Leave them…** | **Backups**, después de cambiar la carpeta | Copia las antiguas, o empieza desde nada. Ninguna de las dos las borra. Hasta entonces no se hace ninguna copia automática | Administrador de todo |
| **Not under any rule** | **Backups** | Las de máquinas que no están aquí, y de quién son las antiguas | Administrador de todo |
| **Restore…** (restaurar), **Start from the backup…** (arrancar desde la copia), **Start without network…** (arrancar sin red), **Restore over the machine…** (restaurar sobre la máquina), **Browse files** (explorar los archivos) | Menú de una copia | [Restaurar](31-restore.md) | |
| **Second copy** (segunda copia), **From other servers** (de otros servidores) | **Backups** | [Copias lejos](32-far-copies.md) | |
| **The other site** (el otro sitio), y la página **Other sites** (otros sitios) | **Backups** | [Otro sitio](33-another-site.md) | |
| **Signs of an attack** (señales de un ataque) | Menú de una copia | [Después de un ataque](34-after-an-attack.md) | |
| **Automatic snapshots** (instantáneas automáticas) | **Backups** | [Instantáneas](24-snapshots.md) | |

Las horas en el diálogo de las copias automáticas:

| Campo | |
|---|---|
| **Begin** | **At any hour**, **From an hour on** o **Only between two hours** |
| **From** (desde), **Until** (hasta) | Horas del reloj del nodo. Si la segunda es anterior a la primera, es del día siguiente |
| **If the node was off** (si el nodo estuvo apagado) | **Make one as soon as it is back** (hacer una en cuanto vuelva), o **Wait for the next time** |

Qué significa cada columna de la lista:

| Columna | |
|---|---|
| **State** (estado) | **Verified**, **Not checked yet**, **Being checked**, **Not verified** o **Damaged**, y debajo, si está protegida |
| **Second copy** | **Copied** (copiada), **Pending** (pendiente) o **Failed** (falló), con el motivo en el menú |
| **Test restore** | **Started**, **Did not start** (no arrancó) o **Not done** (sin hacer). La última no dice nada contra la copia: no había sitio, o el nodo iba tan lento que el sistema seguía arrancando después de 15 minutos |
| **Kind** (tipo) | **Manual**, **Automatic** (automática), o **Copy point** (punto de copia) de la copia a otro sitio |
| **Disks** (discos), **Data**, **Space added** | El tamaño de los discos, lo que tienen dentro, y lo que ocupó la copia en el repositorio |

El programa `oxhive-backup` hace lo mismo sin un servidor: `list`, `config`, `verify`, `extract`, `protect`, `delete`, `clean`, `sync`, `init`, `passphrase` y `recovery-key`. `--help` explica
cada uno. [Restaurar](31-restore.md) lo usa para el peor día.

## Para saber más

- [Protección de los datos](../../PROTECTION.md): por qué cada cosa es así, y sus límites. En inglés, como las dos siguientes.
- [El repositorio](../../../crates/oxhive-backup/README.md): su formato, su cifrado, y qué puede hacer alguien con la carpeta y sin la clave.
- [La API](../../API.md#backups), para hacer todo esto desde un programa.
- Siguiente: [Restaurar](31-restore.md).
