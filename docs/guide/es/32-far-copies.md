<!-- made from a19c3597, text ef06dc7d80da -->
# Copias lejos

[English](../32-far-copies.md)

Al final de este capítulo cada copia de seguridad estará también en otro lugar, cifrada antes de salir, y habrás traído de vuelta una máquina desde allí con el nodo perdido. Necesitas
tener en marcha las [Copias de seguridad](30-backups.md), y haber [restaurado](31-restore.md) una vez.

## Por qué una segunda copia

Una copia no es bastante, porque lo que se lleva la máquina a menudo se lleva también la copia.

![Una segunda copia en el mismo nodo sobrevive a una unidad rota. En otro ordenador, también a un robo. Lejos, también a un incendio. Con un intruso, depende de la clave](img/32-what-survives.svg)

Una vieja regla lo resume: tres copias, en dos tipos de soporte, una de ellas en otro lugar. Con Oxhive son la máquina, su copia en otra unidad, y la segunda copia en otro lugar.

La última fila necesita una explicación. Quien entra en tu nodo con todos los permisos puede usar todo lo que puede usar el nodo, también su clave de la segunda copia. Si esa clave puede borrar, las copias se pueden borrar desde tu propio nodo. Por eso el mejor lugar es uno donde tu nodo **solo pueda añadir**.

## Qué lugar

| | Bueno para | En qué pensar |
|---|---|---|
| Otro servidor de Oxhive | Dos oficinas, o la tuya y la de un amigo o un familiar | Su clave solo puede añadir, si no dices otra cosa. No puede leer lo que guarda. Y tus máquinas pueden [seguir allí](33-another-site.md) |
| Almacenamiento compatible con S3 | Cuando no tienes otro lugar | Normalmente pagas por el espacio, y a veces por traerlo de vuelta. Mira si tiene claves que no pueden borrar, o un bloqueo para sus objetos |
| Una unidad o una carpeta del nodo | Una unidad que te llevas a casa cada viernes, o una de la red | El sistema tiene que montarla. Quien entra en el nodo puede borrarla mientras está conectada |

**S3** es una manera de guardar archivos por la red que hablan muchos programas y empresas. Hay un solo segundo lugar, no varios.

## En otro servidor de Oxhive

![Tu nodo tiene las copias y la frase de contraseña. El otro servidor tiene lo mismo, cifrado, no puede leerlo, y tu nodo allí solo puede añadir](img/32-two-servers.svg)

Llamamos `shop`, la tienda, al nodo con tus máquinas, y `office`, la oficina, al otro. Primero, en la oficina:

1. En **Backups** (copias de seguridad), en **From other servers** (de otros servidores), pulsa **Add…** (añadir).
2. **Name of that server** (nombre de ese servidor): `shop-site`. De 3 a 63 letras minúsculas, cifras y guiones.
3. **Name or address by which it finds this node** (nombre o dirección con la que encuentra este nodo): cómo llega la tienda a la oficina, por ejemplo `office.example.com`. El puerto es 8190, si no lo cambias. Si hay un router entre las dos, abre ese puerto en él, y en el cortafuegos de la oficina.
4. **It can take at most** (puede ocupar como mucho): para que un error o un ladrón no llene la unidad de la oficina.
5. **It can delete old copies** (puede borrar copias antiguas): déjalo sin marcar.
6. **Make the code** (crear el código). Cópialo entero. Solo se muestra una vez, y quien lo tenga puede añadir copias allí.

Ahora en la tienda:

1. En **Backups**, en **Second copy** (segunda copia), pulsa **Set up…** (configurar) y después **Far away…** (lejos).
2. En **Where** (dónde), **Another Oxhive server** (otro servidor de Oxhive). Pega el código.
3. **Try it and use it** (probarlo y usarlo). Escribe, lee e intenta borrar allí una cosa pequeña, y dice lo que vio.
4. Ahora crea el repositorio cifrado, y muestra su **recovery key** (clave de recuperación). No es la de tu primer repositorio. Escríbela también en papel, con el nombre del lugar, y vuelve a teclearla.
5. **Copy now** (copiar ahora), para no esperar.

![La página Backups de la tienda, con su segunda copia en la oficina y lo que puede hacer allí su clave](../img/32-place.png)

Desde ese momento, cada copia nueva se copia en cuanto está verificada. En la tienda, la siguiente copia estaba en la oficina un segundo después de terminar aquí, porque solo viaja lo que es nuevo. Los dos servidores estaban en el mismo ordenador: con una línea, calcula lo que es nuevo dividido entre su velocidad.

Para saber que salió bien, busca **Copied** (copiada) en la columna **Second copy**. En el menú de una copia que falló, **Why it is not copied…** (por qué no está copiada) dice el motivo.

### Lo que puede hacer la clave

La página dice una de estas dos cosas, y no la saca de lo que marcaste: lo ha probado.

- **This key can only add. Whoever took over this server could not delete or change the copies that are already there.** (Esta clave solo puede añadir. Quien se apoderara de este servidor no podría borrar ni cambiar las copias que ya están allí.)
- **This key can delete what is there.** (Esta clave puede borrar lo que hay allí.) Quien se apoderara de este servidor podría borrar también las copias, salvo que el almacenamiento bloquee sus objetos.

Intentamos borrar una copia desde la tienda con una clave del primer tipo. La respuesta dice que no se puede borrar, porque el almacenamiento lo rechaza con esta clave:

```text
cannot delete backup …: the storage refuses it with this key (403 AccessDenied)
```

Tiene un precio. La oficina nunca olvida nada por su cuenta: las copias se acumulan hasta que alguien las borra allí. En **From other servers**, **Keys…** (claves) dice cuántas tiene cada servidor.

## En un almacenamiento compatible con S3

1. En tu proveedor, crea un bucket para esto y nada más, y una clave que pueda leer, listar y añadir, y no borrar, si tiene ese tipo de clave.
2. En **Set up…**, **Far away…**, elige **S3-compatible storage** (almacenamiento compatible con S3).
3. **Address** (dirección) es la del servicio, como `https://s3.example.com`, sin el bucket. **Bucket**, **Region** (región), **Key** (clave) y **Secret** (secreto) vienen del proveedor. **Folder in the bucket** (carpeta en el bucket) permite que varios nodos compartan uno.
4. Si el almacenamiento lo llevas tú, con un certificado propio, pégalo en **Certificate of its own** (certificado propio).
5. Lo demás es como con otro servidor.

No se probó para este capítulo. [Lo que tiene que saber hacer un almacenamiento](../../PROTECTION.md#what-a-storage-has-to-know-how-to-do), en inglés, dice cuáles se probaron y con qué resultado: tres que puedes instalar tú, y todavía ningún proveedor de internet. Uno de ellos, Garage, no tiene claves que solo añadan.

## Copias que nadie puede borrar durante un tiempo

Una clave que solo añade protege de quien se apodere de tu nodo. Esto va más allá: hasta una fecha, nadie puede borrar una copia, ni con una clave que tenga todos los permisos, ni tú. Está apagado hasta que lo enciendes.

1. Elige los días. Lo habitual son 30: los atacantes suelen estar dentro dos semanas antes de que alguien lo note.
2. **En un almacenamiento compatible con S3**, crea el bucket con **Object Lock** (bloqueo de objetos), que la mayoría de proveedores solo ofrece en ese momento. Después, en **Set up…** o **Change…**, elige los días en **Nobody can delete them for** (nadie puede borrarlas durante). La página dice cuánto espacio ocupará y hasta qué día no hay vuelta atrás, y tienes que aceptarlo.
3. **En otro servidor de Oxhive**, se elige allí. En la oficina, en **From other servers**, elige los días en **Add…**, o para un servidor que ya envía sus copias en **Keys…**, **How long they are locked…** (cuánto tiempo están bloqueadas).
4. Apunta la clave de recuperación y guárdala lejos de los dos nodos. Si nadie puede borrar las copias y nadie puede abrirlas, no tienes nada.

Oxhive lo prueba con una cosa pequeña antes de aceptar el lugar. Si el almacenamiento no la guarda de verdad, la página dice **Nobody could be kept from deleting there** (no se pudo impedir que alguien borre allí) y por qué, y no lo usa. Después, cada copia en **Open** dice **Nobody can delete it until** (nadie puede borrarla hasta) y la fecha.

En una unidad o una carpeta esto no se puede prometer, porque quien tiene todos los permisos en tu nodo puede borrar allí. Una unidad desenchufada y en otra casa es una buena protección.

En qué pensar antes:

- Lo bloqueado ocupa espacio hasta su fecha, y una parte hasta 30 días más. Si el lugar se llena, las copias nuevas fallan.
- Más tarde se pueden elegir más días. Con menos, lo que ya está allí se queda como estaba.
- Quien tiene todos los permisos en el sistema de la oficina, o su unidad en la mano, puede borrar. Usa allí otra contraseña.

### Después de que alguien borre las copias

Quien tiene tu clave todavía puede esconder las copias y escribir basura encima, pero lo que había está debajo. En **Second copy**, **Open**, la página dice que se borraron copias y cuándo. Debajo dice a qué momentos se puede volver, primero el más nuevo, y cuántas copias perdidas trae cada uno. **Go back to before that…** (volver a antes de eso) lo hace.

Si también se ha perdido el nodo, haz lo de [Cuando se pierde el nodo](#cuando-se-pierde-el-nodo). En **There are already copies of this server there**, escribe la clave de recuperación y pulsa **Try it and use it**. La página dice que se borró o se cambió lo que abre las copias, y muestra un botón por cada momento al que se puede volver. Pulsa uno, que lo escribe en **Go back to what there was before** (volver a lo que había antes de), y otra vez **Try it and use it**.

## En una unidad o una carpeta

Elige **On another drive…** (en otra unidad) y sigue las órdenes, que son como las de [Copias de seguridad](30-backups.md#en-otra-unidad): una carpeta, un archivo con una frase de contraseña, y dos opciones, `--backup-copy-dir` y `--backup-copy-key-file`. Después de reiniciar, **Create…** (crear) hace el repositorio, con su clave de recuperación.

Si la unidad no está conectada, las primeras copias siguen como siempre, y la página dice **Not connected** (no conectada). Cuando vuelve, se copia lo que falta. Así que sirve una unidad que te llevas a casa los viernes. Ten dos, y siempre habrá una fuera.

Allí nunca se borra nada de forma automática, porque la carpeta pueden compartirla varios servidores. **Open** (abrir) muestra lo que hay, y las antiguas las borras a mano.

## Cuánto se quedan las copias

Por defecto, lejos se queda todo para siempre: también lo que tu regla borra aquí. Con una clave que puede borrar, en **Copies of what is deleted here** (copias de lo que se borra aquí) puedes elegir **Stay as this rule says** (se quedan como dice esta regla), con los mismos cinco números de [la regla de las copias](30-backups.md#cuáles-se-quedan). Propone las 7 más nuevas, 8 semanas y 12 meses.

Solo borra copias automáticas de las máquinas de este nodo, y nada mientras una máquina parezca atacada. Una copia que aquí está [protegida](30-backups.md#copias-que-nadie-puede-borrar) está protegida allí hasta la misma fecha.

## Una línea lenta

**Send at most** (enviar como mucho) limita la velocidad, en MiB por segundo, para que las copias no ocupen toda la conexión. Lo mínimo es 0.125.

Es solo para lo que sale. Cuando traes de vuelta una máquina, viene tan deprisa como permite la línea. Si eso dejaría a los demás sin internet, abre **Slow down what comes back too** (frenar también lo que vuelve) y escribe otra cifra en **Read at most** (leer como mucho). Acuérdate de ella el día que tengas prisa.

¿Cuánto tardará la primera? Divide lo que hay que copiar entre la velocidad de **subida** de tu línea, que suele ser la menor de las dos. Para 200 GiB con 20 Mbit/s, que son unos 2.4 MiB cada segundo:

```text
200 GiB × 1024 = 204 800 MiB
204 800 / 2.4  = 85 333 s = casi 24 horas
```

No tiene que ser de una vez. Si se corta la línea, o se reinicia un nodo, sigue desde donde estaba. Si la primera copia es demasiado grande, lleva el otro servidor a tu casa el primer día, en la red local, y trasládalo después. Su dirección será otra, así que necesita otro código:

1. En la oficina, **Keys…**, **Stop accepting…** (dejar de aceptar) para la clave antigua. Después **Add…** con el mismo nombre.
2. En la tienda, **Change…** (cambiar). En **Where**, elige otra vez **Another Oxhive server**, y pega el código nuevo.
3. Abre **There are already copies of this server there** (ya hay allí copias de este servidor), y escribe la clave de recuperación.

## Trae una máquina de vuelta desde allí

Si el nodo está vivo y solo se perdió su primer repositorio, abre el segundo: **Second copy**, **Open**. En el menú de cada copia están **Restore…** (restaurar), **Verify** (verificar) y **Delete…** (borrar). Quitamos el primer repositorio. La página dijo que el segundo estaba conectado, y la máquina volvió desde él en 25 segundos.

Si un trozo del primer repositorio está dañado, una máquina que arranca desde él toma sola ese trozo del segundo. **Verify again** (verificar otra vez) en el primer repositorio también lo trae de allí para siempre, y **Verify** en el segundo lo toma del primero.

### Cuando se pierde el nodo

Para esto es todo lo demás: la tienda se quemó, y tienes un ordenador nuevo y el papel con la clave de recuperación. Lo hicimos con un servidor nuevo y vacío.

1. En el nodo nuevo, [instala Oxhive](01-install.md).
2. En la oficina, en **From other servers**, **Keys…**, pulsa **Stop accepting…** para la clave antigua, porque quien tenga el nodo antiguo podría usarla. Las copias se quedan.
3. Allí mismo, **Add…** con **el mismo nombre**, `shop-site`. El código nuevo abre la misma carpeta.
4. En el nodo nuevo, **Set up…**, **Far away…**, y pega el código. Abre **There are already copies of this server there**, y escribe la clave de recuperación. Sin ella la página responde **There is already a repository there: give its passphrase or its recovery key to use it, or choose another folder** (ya hay un repositorio allí: da su frase de contraseña o su clave de recuperación para usarlo, o elige otra carpeta).
5. **Open** muestra todas las copias. **Restore…** para la máquina, y arráncala.

La nuestra volvió con su número, sus pedidos y sus facturas. Tardó 33 segundos para 3 GiB de datos, pero los dos servidores estaban en el mismo ordenador, así que esa cifra no dice nada de una línea de verdad. Divide lo que tiene la máquina entre la velocidad de la tuya, ahora de **bajada**: 3 GiB con 100 Mbit/s son más de 4 minutos, y 240 GiB casi 6 horas.

Lo que no vuelve así es lo que no está en la copia de una máquina: los usuarios de Oxhive, sus redes, sus ubicaciones y sus reglas. [Un plan de copias de seguridad](35-a-plan-of-backups.md) tiene una hoja para apuntarlos.

También puedes [seguir en la oficina](33-another-site.md), que ya tiene las copias. Es más rápido, porque no tiene que viajar nada.

## Qué puede ir mal

Los primeros mensajes vienen detrás de otros, como *Second copy:* (segunda copia). Aquí está solo la parte que dice qué ocurre.

**…the storage cannot be reached: io: Connection refused.** (No se puede llegar al almacenamiento: conexión rechazada.) El otro servidor está apagado, o su puerto está cerrado. Aquí las copias siguen. Cuando vuelve, lo que falta se copia en menos de una hora, o enseguida con **Copy now**.

**…the storage refuses it with this key (403 AccessDenied).** (El almacenamiento lo rechaza con esta clave.) Cuando borras, es lo que debe hacer una clave que solo añade: borra las copias antiguas en el otro lado. Cuando copias, alguien pulsó allí **Stop accepting…**, o quitó la clave: necesita un código nuevo.

**Not connected**, con una unidad. No está montada, o es otra unidad. No pulses **Create another…** (crear otro) si solo está fuera de su sitio: eso empieza uno vacío.

**The drive of … does not answer. What was copied is kept, and the rest is copied when it answers.** (La unidad de … no responde. Lo que se copió se conserva, y el resto se copia cuando responda.) O, mientras dura, **Its drive does not answer** (su unidad no responde), con la hora desde la que pasa. Es una unidad de red, y el
ordenador que la tiene está apagado, o hay un cable suelto. Un disco que se muere también lo hace. Mira que el otro ordenador esté encendido y que el nodo llegue a él, con `ping`. Aquí no tienes que hacer nada: Oxhive espera 3 minutos, abandona ese intento, y sigue
desde donde estaba cuando la unidad responde. Mientras tanto las copias de seguridad se hacen como siempre.

**That is not a whole code: copy it again.** (Ese código no está entero: cópialo otra vez.) Se quedó fuera una parte del código. Empieza por `oxhive-copies:` y tiene varias líneas.

**… servers cannot send copies: the program that receives them (oxhive-far) is not running** (… servidores no pueden enviar copias: el programa que las recibe (oxhive-far) no está en marcha), en el otro servidor. Es el módulo `far` de `/etc/oxhive/oxhive.toml`. Los [registros](80-find-a-fault.md) dicen por qué no arranca.

**The second copy is on the same drive as the first, or its drive is not mounted: a broken drive would take both.** (La segunda copia está en la misma unidad que la primera, o su unidad no está montada: una unidad rota se llevaría las dos.) Monta la unidad, o elige otra carpeta.

**…there is not enough free space in the destination: delete old copies there or use a bigger drive.** (No hay bastante espacio libre en el destino: borra allí copias antiguas o usa una unidad más grande.) Es de una unidad o una carpeta.

**…there is no space left in the storage.** (No queda espacio en el almacenamiento.) El otro servidor está lleno, o este llegó a su **It can take at most**. Borra allí copias antiguas. Para darle más, pulsa allí **Stop accepting…**, y crea otro código con el mismo nombre y una cifra mayor. Pégalo en **Change…**.

## Pruébalo

**1.** Desconecta el segundo lugar, haz una copia, y vuelve a conectarlo. ¿Qué dice la página cada vez?

<details><summary>Respuesta</summary>

Mientras no está, la copia se hace y se verifica, su **Second copy** está **Pending** (pendiente), y arriba dice por qué. Después de conectarlo, **Copy now** envía lo que faltaba. En nuestra prueba eso tardó menos de un segundo, porque había muy poco.

</details>

**2.** Tienes 60 GiB de copias, y cada día crecen 1.5 GiB. Tu línea envía 10 Mbit/s. ¿Cuánto tarda la primera copia, y cuánto cada día?

<details><summary>Respuesta</summary>

10 Mbit/s son unos 1.2 MiB cada segundo. La primera: 60 × 1024 / 1.2 = 51 200 s, unas 14 horas. Cada día: 1.5 × 1024 / 1.2 = 1280 s, unos 21 minutos. Cabe. Si lo de cada día tardara más de un día, la copia no se pondría nunca al día.

</details>

**3.** ¿Dónde guardas la clave de recuperación de la segunda copia, y por qué no en la tienda?

<details><summary>Respuesta</summary>

Es para el día en que la tienda no exista. Guárdala en otro lugar, y tampoco solo en la oficina: quien tuviera las copias y también la clave podría leerlo todo. En tu casa, o con alguien de confianza.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Second copy**, **Set up…** | **Backups**, en la página del propio nodo | Elegir el lugar. Solo uno | Administrador de todo, en el navegador |
| **Change…** | La misma fila, lejos | Otro lugar, otra clave, otra velocidad u otra regla. Los campos vacíos dejan lo que tiene | El mismo |
| **Stop…** (dejar de copiar) | La misma fila, lejos | No se copian más. Allí no se borra nada | El mismo |
| **Create…**, **Create another…** | La misma fila | El repositorio cifrado, con su clave de recuperación | El mismo |
| **Copy now**, **Cancel** (cancelar) | La misma fila | Enviar lo que falta | Operador de todo |
| **Open** | La misma fila | La lista de lo que hay allí | Quien ve el nodo entero |
| **Restore…** | Menú de una copia | Una máquina o un contenedor nuevos | Operador de todo |
| **Verify** | Menú de una copia | La lee entera. Toda la copia viaja de vuelta | Operador de todo |
| **Delete…** | Menú de una copia | Para siempre, si la clave puede. Si el primer repositorio todavía la tiene, se vuelve a copiar | Administrador de todo |
| **Why it is not copied…** | Menú de una copia del primer repositorio | El motivo | Quien ve la máquina |
| **From other servers**, **Add…** | **Backups** | Un código para otro servidor | Administrador de todo, en el navegador |
| **Keys…**, **Stop accepting…** | La misma fila | Quién envía copias aquí, y detener a uno. Sus copias se quedan | El mismo |
| **How long they are locked…** | **Keys…** | Durante cuántos días nadie puede borrar lo que llega. Más días cuentan también para lo que ya está | El mismo |
| **Go back to before that…** | **Open**, si allí se borró algo | Devuelve lo que alguien borró o cambió, donde el lugar bloquea | El mismo |
| **Machines** (máquinas) | La misma fila | [Otro sitio](33-another-site.md) | El mismo |

Los campos del lugar:

| Campo | |
|---|---|
| **Where** | **Another Oxhive server** o **S3-compatible storage** |
| **Code** (código) | El que dio el otro servidor |
| **Address**, **Bucket**, **Folder in the bucket**, **Region**, **Key**, **Secret** | Los del almacenamiento |
| **Certificate of its own** | En PEM, si no lo firmó ninguna autoridad conocida |
| **Send at most** | MiB por segundo, para lo que sale. Vacío es sin límite |
| **Slow down what comes back too**, **Read at most** | MiB por segundo, para lo que se lee de allí: restaurar y verificar. Vacío es sin límite |
| **Nobody can delete them for** | Solo en un almacenamiento compatible con S3 que tenga Object Lock. Hasta 365 días. Para lo que ya se copió no hay vuelta atrás |
| **Copies of what is deleted here** | **Stay there for ever** (se quedan allí para siempre), o **Stay as this rule says** |
| **Their passphrase or recovery key** (su frase de contraseña o su clave de recuperación) | Si ya hay allí copias de este servidor |
| **Go back to what there was before** | Solo si alguien las borró o las cambió, donde el lugar bloquea. La página ofrece las fechas, en la hora de tu ordenador |

Y los de un servidor que envía copias aquí:

| Campo | |
|---|---|
| **Name of that server** | Su carpeta. De 3 a 63 letras minúsculas, cifras y guiones |
| **Name or address by which it finds this node**, **Port** (puerto) | Lo que va en el código. 8190 por defecto |
| **It can take at most** | GiB. Vacío es sin límite |
| **It can delete old copies** | Sin esto, su clave solo añade |
| **Nobody can delete them for** | Días durante los que este nodo no deja a nadie borrar lo que llega |

## Para saber más

- [Copias lejos](../../PROTECTION.md#copies-far-away), la página técnica: cómo se sobrevive a un corte, qué hace cada almacenamiento, y qué se midió. En inglés, como la siguiente.
- [El programa que las recibe](../../../crates/oxhive-far/README.md): cómo usarlo a mano.
- Siguiente: [Otro sitio](33-another-site.md).
