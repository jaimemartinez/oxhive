<!-- made from dce5bd53, text 0425026593d8 -->
# Cada día

[English](../70-every-day.md)

Al final de este capítulo tendrás una rutina: qué mirar cada día, cada semana y cada mes, y a quién se avisa cuando algo falla mientras nadie
mira. Necesitas al menos un nodo con máquinas, y [copias de seguridad](30-backups.md).

Una [prueba](../../../packaging/trial/everyday.py) hizo este capítulo en un ordenador con su propio servidor de correo y un navegador. El aviso de una máquina que se paró era real. El correo se envió con los dos tipos de cifrado. **Add…**, **Try it**, **Remove…**, **Silence…**, **End now** y **It is meant to be stopped** se pulsaron en la página. Los consejos, los registros y el uso a lo largo del tiempo se pidieron por la API. Los demás avisos de la tabla, apartar un consejo y los precios no se probaron allí: lo que se dice de ellos se leyó en el programa.

## La idea: el nodo te avisa, y tú compruebas lo que él no puede saber

La mayor parte del trabajo la hace el propio nodo. Lo mira todo cada pocos segundos y dice cuándo algo va mal. A ti te quedan dos cosas: que el aviso llegue a una persona, y
lo que ningún programa puede saber, como si una máquina restaurada es de verdad la que necesitabas.

![Dos minutos cada día, quince cada semana y una hora cada mes, con lo que hay que mirar en cada uno](img/70-rounds.svg)

## Primero: que se avise a alguien

Al principio los avisos están solo en la página. Si nadie la abre, nadie se entera. Haz esto el primer día.

![Los avisos de north van por correo o por web a ana; si se apaga north, los envía south, de su clúster](img/70-alert.svg)

1. Abre **Alerts** (avisos) y elige **Send them by mail or to a chat…** (enviarlos por correo o a un chat). Más adelante el botón es **Add…** (añadir), al lado de **Who is told** (a quién se avisa). Tienes que ser administrador con un [segundo factor](53-second-factor-and-passkeys.md): quien recibe los avisos
   sabe lo que falla aquí. Si no lo tienes, el diálogo lleva el enlace para activarlo.
2. En **By** (por), deja **Mail** (correo). Para un chat o un teléfono, mira [más abajo](#a-un-chat-o-a-un-teléfono). Un webhook es la dirección de un programa tuyo que recibe cada aviso: en [Automatizar](72-automation.md#recibe-los-avisos-en-un-programa) hay uno.
3. Rellénalo:

   | Campo | Qué escribir |
   |---|---|
   | **Name** (nombre) | Aquello por lo que lo reconocerás, como `admins`. Letras minúsculas, cifras y `-` |
   | **Sent to** (enviado a) | `admins@example.com`. Pueden ser varias, separadas por comas |
   | **Sent from** (enviado desde) | `oxhive@example.com`. Muchos servidores solo aceptan la dirección del usuario que inicia sesión |
   | **Mail server** (servidor de correo), **Encryption** (cifrado) | `smtp.example.com`, y el tipo que diga tu proveedor. Sin cifrado no se envía nada |
   | **User of the server** (usuario del servidor), **Password of the server** (contraseña del servidor) | Los de esa cuenta de correo, los dos o ninguno |

4. Si el servidor de correo está en tu propia red, marca **It is this node or a server inside my network** (es este nodo o un servidor dentro de mi red).
5. Escribe tu contraseña de Oxhive y el código, y elige **Add**.
6. Elige **Try it** (probarlo) en su fila. Se envía un mensaje de prueba, y el diálogo espera hasta que ha salido o dice por qué no salió.

**Cómo saber que salió bien.** Llega la prueba. Si no llega, la lista de destinos dice **Failing** (falla), con el motivo. Esto es lo que recibió aquí un programa pequeño, tal como lo apuntó:

```text
started | warning | Test message
```

Y este es el correo de una máquina a la que se terminó por la fuerza. El aviso estaba en la página 41 segundos después. Los mensajes salen juntos cada 30 segundos, así que el correo tarda un poco más. Dice que el sistema, o algo de fuera de Oxhive, terminó la máquina `falls`:

```text
Subject: [Oxhive north] Machine falls was ended by the system or from outside

CRITICAL: Machine falls was ended by the system or from outside
Something outside Oxhive ended its process.
Since 2026-12-25 21:56 UTC
```

Ese programa está en [Automatizar](72-automation.md#recibe-los-avisos-en-un-programa).

### A un chat o a un teléfono

En **By**, elige el servicio. La página pide lo que ese necesita, y lo demás es igual que para el correo.

| Servicio | Qué necesitas de él |
|---|---|
| **Slack, Mattermost or Rocket.Chat** | La dirección de un webhook entrante del canal |
| **Microsoft Teams** | La dirección de un flujo de trabajo que envíe avisos de webhook al canal. Los conectores antiguos ya no existen |
| **Discord** | La dirección de un webhook del canal |
| **Telegram** | El token de un bot, que lo da BotFather, y el número del chat |
| **ntfy** | La dirección del tema, como `https://ntfy.sh/the-topic`, y un token si el tema lo pide |
| **Gotify** | La dirección de tu servidor y el token de una aplicación |

ntfy y Gotify suenan más fuerte cuando el aviso es crítico, y más flojo cuando termina. El nombre de una máquina nunca llama a nadie en el chat, ni se convierte en un enlace.

> **Cuidado.** Los mensajes llevan los nombres de tus máquinas y lo que falla en ellas, y el servicio los lee. En un servidor público de ntfy, también cualquiera que sepa el tema. Si eso es demasiado, usa un servidor tuyo.

Lo probamos con servidores nuestros que contestan como estos servicios, y todavía no con los servicios de verdad. Un chat solo se añade desde la página, no en el archivo.

### Lo mismo, en un archivo

También se puede escribir en el nodo, en `/etc/oxhive/watch.toml`. Úsalo si preparas muchos nodos con un script, si tu cuenta es de la empresa, a la que este nodo no puede pedir un segundo factor, o si el certificado de tu servidor de
correo está firmado por una autoridad propia. En el diálogo, **Write it in the file of the node instead…** (escribirlo mejor en el archivo del nodo) da las líneas listas para copiar. Estas son unas para el correo:

```toml
[[email]]
name = "admins"
server = "smtp.example.com"
tls = "implicit"
from = "Oxhive <oxhive@example.com>"
to = ["admins@example.com"]
user = "oxhive@example.com"
password_file = "mail.password"
```

Escribe la contraseña en el archivo `mail.password`, a su lado, y deja que solo el servicio lea los dos, como dice la página. Después reinicia Oxhive con `systemctl restart oxhive`, y usa **Try it** como arriba. Lo que está en el archivo se cambia en el
archivo: en la lista, los de la página tienen **Remove…** (quitar) y los del archivo no.

> **Cuidado.** Si se apaga el nodo entero, no puede avisar a nadie. En un clúster avisan los otros nodos, si también tienen un destino. Con un solo nodo, haz que algo de fuera pregunte por su página de vez en cuando.

## Cada día: dos minutos

Abre la primera página. Tiene los problemas de todos los nodos que administras, del peor al menor: **Problem** (problema) te necesita ahora, **Take a look** (échale un vistazo) puede esperar unas horas, y **Worth doing** (merece la pena) es un consejo.

![La primera página, con un problema arriba, su motivo y un botón](../img/80-problem.png)

- *No problems found* (no se han encontrado problemas), y nada dice que algo no se pudo mirar: has terminado.
- Un problema: ábrelo. Dice qué es y tiene el botón. Si la causa no está clara, [Encontrar un fallo](80-find-a-fault.md).
- Dice que algo **no se sabe** ("not known"): no es una buena noticia. Alguien dejó de medir, y eso va primero.

Para saber qué pasó mientras dormías, abre **Activity** (actividad), **Show all** (ver todo), y elige **Last night** (anoche): lo que se hizo y lo que salió mal, en el orden en que ocurrió.

Después **Backups** (copias de seguridad): ¿la última de cada máquina es de anoche? [Automatizar](72-automation.md#pregunta-cada-mañana-si-las-copias-están-bien) tiene un script que lo pregunta por ti.

## Cada semana: quince minutos

**1. La capacidad.** En **Nodes** (nodos), **Capacity** (capacidad). Dice qué se va a agotar, entre qué fechas, y por qué lo cree. Necesita cuatro semanas de historia antes de decir una fecha, y hasta entonces dice desde cuándo lo sabrá:

```text
Not known yet: it takes 4 weeks of history. Known from 22 Jan 2027
```

También dice lo que se desperdicia: máquinas que no usa nadie, otras más grandes de lo que necesitan, instantáneas viejas. Nunca hace nada solo. Cada consejo tiene al lado su botón, que antes muestra lo que se va a hacer.

Lo que no quieras volver a ver, apártalo con **Put away…** (apartar) y un motivo. Solo vuelve si empeora claramente.

**2. Las unidades.** En **Storage** (almacenamiento): una unidad que se desgasta lo dice meses antes, si miras. Mira [La salud de las unidades](23-health-of-the-drives.md).

**3. Los silencios.** En **Alerts**: ¿sigue haciendo falta alguno? Un silencio siempre termina, en 30 días como mucho. A una máquina que tiene que estar apagada no se la silencia: **It is meant to be stopped** (tiene que estar parada) termina su aviso.

**4. La actividad.** Lo que terminó mal, y lo que no reconoces. Si no sabes quién hizo algo, lo sabe la [auditoría](54-audit.md).

## Cada mes: una hora

**1. Restaura una máquina.** Elige una, una distinta cada mes. Restáurala sin red y ábrela: ¿es la que esperabas, con sus datos de ayer? Es la única prueba de que las copias de seguridad funcionan. [Restaurar](31-restore.md) dice cómo.

**2. Actualiza.** Oxhive, y el Linux de cada nodo. El [capítulo siguiente](71-updates.md) dice qué se para y qué no.

**3. Las personas.** ¿Quién se ha ido? Mira los usuarios, sus roles y los tokens de los scripts. Mira [Personas y roles](50-people-and-roles.md).

**4. Y si.** En **Capacity**, **What if** (y si) responde si cabría todo si fallara un nodo, o si añadieras diez máquinas como una de las tuyas. Aquí, con un solo nodo pequeño, que solo hay sitio para 1 de 10:

```text
No: there is room for 1 of 10
```

Con alta disponibilidad, pregunta por el fallo de cada nodo, de uno en uno. La respuesta cambia cada vez que añades una máquina.

## Mira hacia atrás en el tiempo

La página de cada máquina y de cada nodo tiene su uso en la última hora, el último día, semana, mes y año: procesador, memoria, unidades y red.

- Cada punto tiene la media **y el máximo**. Un pico de dos segundos sigue ahí un año después.
- Un hueco no es un cero. Significa que nadie midió: la máquina estaba apagada, u Oxhive estaba parado.
- La memoria de una máquina es la que ocupa QEMU, y no la que usan dentro sus programas.
- El espacio es lo que ocupan sus discos en la ubicación, y no lo llenos que están por dentro.

Cuando alguien dice "va lento desde el martes", mira el mes y busca qué cambió el martes. Sin esa costumbre, la memoria engaña.

Si ya tienes Prometheus, Oxhive le da las mismas cifras: [Automatizar](72-automation.md#prometheus).

## Lee los registros

**Nodes**, **Logs** (registros) tiene junto, por horas, lo que dijo en ese nodo cada parte de Oxhive: los servicios, el QEMU de cada máquina, y lo que se pidió.

- **Only problems** (solo los problemas) deja lo que dice que es una advertencia o un error. Va por palabras, así que puede dejarse alguno.
- Elige una máquina, y muestra solo lo que la nombra.
- Encima de la lista dice lo que no se pudo leer. Una lista vacía con algo sin leer no es una buena noticia.
- Lo que parece una contraseña o una clave se cambia por `(hidden)` (oculto).

Los registros no llenan la unidad: cada servicio guarda 10 MiB y tres copias anteriores.

**Report…** (informe) hace un solo texto con el estado del nodo y sus registros, para quien te ayude. Los nombres y las direcciones se cambian por otros que son los mismos en todo el texto. Así empieza uno, que avisa de leerlo antes de enviarlo:

```text
Report of Oxhive. What looks like a password or a key was removed, and names and addresses replaced by others
that are the same in the whole text. Read it before you send it: a program can write anything in its log.
…
== Services ==
vm: running, 0 restarts, last exit: none
watch: running, 0 restarts, last exit: none
advice: running, 0 restarts, last exit: none
```

Oxhive no se lo envía a nadie. Léelo antes de enviarlo: cambia lo que reconoce, y puede haber algo más.

## Todas las funciones y todos los ajustes

### Avisos

| Aviso | Cuándo | Cuánto tiene que durar |
|---|---|---|
| Máquina parada sin que se pidiera | Estaba en marcha, y nadie pidió a Oxhive que la parara. El aviso dice *stopped by itself* (se paró sola) si se apagó desde dentro o falló, y *was ended by the system or from outside* (la terminó el sistema o algo de fuera) si otra cosa del nodo terminó su proceso | 30 segundos |
| Máquina parada por su memoria | El sistema terminó su proceso por falta de memoria. Acaba cuando alguien dice **I have seen it** (lo he visto), o un día después si la máquina vuelve a estar en marcha | Enseguida |
| Disco casi lleno dentro de una máquina | Su [agente invitado](10-machines.md#el-agente-invitado) dice que un sistema de archivos está al 90% con menos de 20 GiB libres, o que se llenará en 24 horas al ritmo actual. Acaba por debajo del 85% | 5 minutos |
| Corriente del nodo, según su SAI | Va con batería, el SAI lleva un minuto sin contestar, o hay que cambiarle la batería | Enseguida |
| Un contenedor terminó o no se mantiene | Terminó solo con un error, o se arrancó tres veces y no duró diez minutos | 1 minuto |
| Disco o volumen de un contenedor casi lleno | Se usa el 90% o más. Acaba por debajo del 85% | 5 minutos |
| Se agota el espacio en disco | Menos del 10% libre, o lleno en 24 horas al ritmo actual, o no disponible | 5 minutos |
| Falta una copia de seguridad o está dañada | Una está dañada, o con copias automáticas no hay ninguna buena en un intervalo y medio | 1 minuto |
| Las copias parecen un ataque | La última de una máquina parece obra de un programa de secuestro | Enseguida |
| No se pueden leer las copias | El repositorio no responde, o el registro de una copia está dañado | 1 minuto |
| Un módulo falla una y otra vez | Un servicio falló tres veces seguidas, o no responde | 1 minuto |
| Un nodo no responde | Otro nodo del clúster, que no está en mantenimiento | 2 minutos |
| El clúster no guarda los cambios | Hay una mayoría, pero no escribe a tiempo | 1 minuto |
| El disco es demasiado lento para el clúster | 0.25 segundos o más por cada escritura | 1 minuto |
| No se puede escribir el registro de auditoría | | 1 minuto |
| Una unidad está fallando | Lo dice ella misma, o no le queda espacio de reserva | Enseguida |
| Una unidad está gastada | Sectores que no se pueden leer, o el 90% de su vida usado | 1 minuto |
| Acción programada sin hacer | Una regla no pudo hacer todo lo que tenía que hacer | Enseguida |
| No hay noticias | El que mide no responde | 2 minutos |

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Alerts** | Los que siguen, los que terminaron, a quién se avisa | Quien ve | `GET /alerts` |
| **Silence…** (silenciar) | No se avisa a nadie de que empieza, durante un tiempo y con un motivo. Sigue en la página. Si ya se avisó de su principio, también se avisa de su final | Operador | `POST /alerts/silences` |
| **End now** (terminar ahora) | Termina un silencio | Operador | `DELETE /alerts/silences/{id}` |
| **It is meant to be stopped** | Acepta que una máquina o un contenedor está apagado | Operador | `POST /alerts/{key}/accept` |
| **I have seen it** | Termina el aviso de una máquina que se paró por su memoria | Operador | `POST /alerts/{key}/accept` |
| **Add…** | Envía los avisos también a otra persona. Pide la contraseña y el segundo factor | Administrador del nodo entero | `POST /alerts/destinations`, solo desde el navegador |
| **Try it** | Envía una prueba a un destino, y espera hasta que llega | Administrador | `POST /alerts/destinations/{name}/test` |
| **Remove…** | No se envía nada más ahí, ni siquiera lo que estaba esperando. Se borra su secreto | Administrador del nodo entero | `DELETE /alerts/destinations/{name}`, solo desde el navegador |

| En `watch.toml` | Qué es |
|---|---|
| `[rules]` `disabled` | Reglas desactivadas, como `["backup"]`, o una máquina de una regla: `["vm_stopped:104"]` |
| `[rules]` `disk_free_percent`, `disk_full_hours` | 10 y 24 si no los cambias |
| `[[webhooks]]` `name`, `url`, `secret_file` | A dónde, y el archivo con el secreto que firma, de 16 letras o más |
| `[[webhooks]]` `allow_private` | Permite una dirección de tu propia red, o sin cifrado |
| `[[webhooks]]` `ca_file` | El certificado de una autoridad privada |
| `[[email]]` `name`, `server`, `port`, `tls` | `implicit` es el puerto 465, y `starttls` el 587. Sin cifrado no se envía nada |
| `[[email]]` `from`, `to` | En `to` puede haber varias direcciones |
| `[[email]]` `user`, `password_file` | Los dos, o ninguno |
| `[[email]]` `ca_file` | El certificado de tu propia autoridad, en PEM, si ninguna pública firmó el del servidor |

`oxhive-watch check` dice si el archivo está bien, sin arrancar nada:

```text
The configuration is valid. Destinations: operations
```

Un mensaje que no se puede entregar se vuelve a intentar durante tres días. En la prueba, la contraseña del correo era incorrecta cuando se paró la máquina. **Alerts** dijo por qué, *authentication failed* (falló la autenticación), y el mensaje llegó cuando la contraseña fue la correcta y Oxhive se había reiniciado. Hay un mensaje cuando algo empieza y otro cuando termina.

### Capacidad

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Capacity** | Qué se agotará, qué se desperdicia, qué no se sabe todavía | Quien ve | `GET /advice` |
| **What if** | Falla un nodo, más máquinas, otro nodo en su lugar, una máquina en otro sitio | Quien ve | `POST /advice/what-if` |
| **Put away…**, **Bring back** (traer de vuelta) | Oculta un consejo, y lo deshace | Operador | `/advice/{key}/dismiss` |
| **Cost of each machine** (coste de cada máquina) | Con los precios que tú das | Quien ve | `GET /advice/costs` |
| **Prices, groups and summary…** (precios, grupos y resumen) | Precios, máquinas que se suman, y un resumen cada lunes | Administrador | `PUT /advice/settings` |
| **Spreadsheet** (hoja de cálculo) | Las máquinas con su uso y su coste, o los consejos | Quien ve | `GET /advice/report` |
| No está en la página | Volver a mirar ahora | Operador | `POST /advice/refresh` |

### Uso, registros y actividad

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| El uso de una máquina | Última hora, día, semana, mes o año | Quien ve | `GET /vms/{id}/metrics` |
| El uso de un nodo | Lo mismo | Quien ve | `GET /node/metrics` |
| Los últimos 10 minutos | Procesador y memoria del nodo y de cada máquina, en tanto por ciento, cada 5 segundos | Quien ve, con lo que ve | `GET /history` |
| **Logs** | Todo lo que se dijo, por horas | Administrador | `GET /logs` |
| **Report…** | Un solo texto para quien te ayude | Administrador | `GET /logs/report` |
| **Activity** (actividad) | Las últimas 200 cosas que se pidieron | Quien ve | `GET /tasks` |

`GET /history` responde con todo a la vez, la cifra más nueva al final. Empieza vacío cada vez que se reinicia Oxhive, y una máquina apagada tiene ceros. La memoria de una máquina es la que toma ahora del nodo, comparada con la que le diste. Para un tiempo más largo, usa las dos filas de encima, con `?range=` y `hour`, `day`, `week`, `month` o `year`.

## Cuando se va la corriente: un SAI

Un SAI (UPS en inglés) es una batería entre el enchufe y el nodo. Si el nodo puede preguntarle, las máquinas se apagan bien antes de que la batería se acabe, y te avisa. Sin eso, terminan todas de golpe.

El nodo pregunta a un servidor de [NUT](https://networkupstools.org) (Network UPS Tools), que es quien tiene el cable del SAI: un NAS, un cortafuegos como pfSense u OPNsense, o este nodo con el paquete `nut` de Debian. Ese servidor tiene que dejar que la
dirección del nodo lo lea.

1. En **Nodes** (nodos), abre **UPS** y elige **Use a UPS…** (usar un SAI).
2. Escribe el **Server** (servidor) y el **Name of the UPS there** (nombre del SAI allí). Muchos NAS lo llaman `ups`. Si el nombre es otro, la página dice cuáles hay.
3. En **When the current goes** (cuando se va la corriente), elige una:
   - **Go off when little battery is left** (apagarse cuando quede poca batería): cuando el SAI lo diga. Es la normal.
   - **Go off after some minutes, or before if little is left** (apagarse tras unos minutos, o antes si queda poca): para una batería que tiene que durar para varios nodos, o que miente.
   - **Only tell it** (solo avisar): el nodo sigue encendido.
4. Escribe tu código, si tienes un segundo factor, y elige **Save** (guardar). Primero se pregunta al SAI, y si no contesta no se guarda nada.

**Cómo saber que salió bien.** La página dice **There is current** (hay corriente), y lo llena que está la batería. El aviso *The node is on battery* (el nodo va con batería) llega en cuanto desenchufas el SAI.

Lo que hace, y lo que no:

- Las máquinas se apagan en orden, como cuando apagas el nodo a mano. Tarda hasta 5 minutos, así que la batería tiene que durar eso cuando empieza.
- Si la corriente vuelve antes, no pasa nada y la cuenta empieza de nuevo.
- Si el SAI no contesta, el nodo no se apaga, dure lo que dure. Solo si iba con batería cuando dejó de contestar siguen contando los minutos.
- Cuando el nodo ya se está apagando, se apaga, aunque vuelva la corriente. Para que después arranque solo, mira en su firmware qué hace cuando vuelve la corriente.
- Lo que dice el SAI viaja sin cifrar. Pregúntale solo por una red tuya.

Una [prueba](../../../packaging/trial/ups.sh) lee el servidor de NUT de Debian 13, con una batería hecha de un archivo: con corriente, sin ella, con poca batería, y cuando ese servidor desaparece. Todavía no lo hemos probado con un SAI de verdad, ni hemos visto un servidor apagarse por él. Desenchúfalo una vez, con máquinas que no importen.

## Reinicia o apaga el nodo

En **Nodes** (nodos), abre el menú del nodo y elige **Restart the node…** (reiniciar el nodo) o **Switch off the node…** (apagar el nodo). Tienes que ser administrador, y estar en el navegador. Antes de que pase nada, la página dice:

- Qué máquinas están encendidas. Se apagan primero, en orden, y a la que no termina en 90 segundos se le corta la corriente.
- Cuáles no vuelve a arrancar nadie con el nodo.
- Cuáles de ellas arranca otro nodo, porque están protegidas.
- Qué está a medias, como una copia de seguridad. Con algo a medias se niega, salvo que digas que no importa.
- Si el clúster se queda sin mayoría.

Si el sistema está instalando paquetes en ese momento, el nodo dice que no, y por qué. Después de un reinicio, las máquinas que arrancan con el nodo vuelven con él, y las demás te esperan.

> **Cuidado.** Nadie puede encender un nodo desde aquí. Hace falta su botón, o la tarjeta remota del ordenador.

Todavía no lo hemos probado en un servidor de verdad.

## Qué puede ir mal

| Lo que dice | Qué es | Qué hacer |
|---|---|---|
| *Nobody is watching this node* (nadie vigila este nodo) | El servicio de avisos no está en marcha | [Un servicio que falla](80-find-a-fault.md#12-un-servicio-que-falla) |
| *Alerts are not sent to anybody* (los avisos no se envían a nadie) | No hay ningún destino | La primera parte de este capítulo |
| *Alerts do not reach admins* (los avisos no llegan a admins) | El servidor de correo, el chat o el webhook los rechaza | El motivo está al lado. Corrígelo, y envía una prueba |
| *Not known yet: it takes 4 weeks of history* (todavía no se sabe: hacen falta 4 semanas de historia) | No es un fallo | Espera |
| *Processor of the node: no room left* (procesador del nodo: no queda sitio) | En sus horas de más trabajo no queda nada | Mira qué máquina lo toma, y mueve una |
| *the service that reads the node (oxhive-node) is not running* (el servicio que lee el nodo no está en marcha) | No se pueden leer los registros del sistema ni las unidades | `systemctl status oxhive-node` dice por qué, y `systemctl start oxhive-node` lo arranca |

## Pruébalo

**1.** Te vas dos semanas de vacaciones. ¿Qué haces el último día para que otra persona pueda ocuparse?

<details><summary>Respuesta</summary>

Dale un usuario propio, con el rol que necesita, y comprueba que puede entrar. Añade su dirección a `to` y envía una prueba que te confirme. Cuéntale los dos minutos de cada día, dónde están las copias de seguridad y quién tiene la clave de recuperación. No le dejes tu contraseña.

</details>

**2.** Un aviso dice cada noche que `test-3` se paró, porque su usuario la apaga al irse. ¿Qué haces?

<details><summary>Respuesta</summary>

Es una máquina que alguien apaga desde dentro, así que cada vez cuenta como no pedida. Un silencio de 30 días lo oculta, y oculta también un fallo de verdad. Mejor: que su usuario la apague desde la página, o desactiva esa regla solo para esa máquina, con `disabled = ["vm_stopped:NUMBER"]`.

</details>

**3.** La gráfica del mes pasado muestra `db` al 20% de procesador de media. Su dueño dice que cada mañana va lenta. ¿Quién tiene razón?

<details><summary>Respuesta</summary>

Quizá los dos. La media de un mes esconde una hora cada mañana. Mira la línea del máximo, y después un día. Si a las nueve está al 100%, ahí lo tienes.

</details>

## Para saber más

- [Avisos](../../../crates/oxhive-watch/README.md), [consejos y costes](../../ADVICE.md), con cuántas veces aciertan sus fechas, [uso a lo largo del tiempo](../../METRICS.md) y [registros](../../LOGS.md). En inglés.
- El capítulo siguiente, [Actualizaciones](71-updates.md).
