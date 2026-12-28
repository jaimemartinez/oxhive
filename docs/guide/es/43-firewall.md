<!-- made from 9a108461, text 9779d4ea45e3 -->
# El cortafuegos

[English](../43-firewall.md)

Al final de este capítulo sabrás abrir exactamente las puertas que necesitan tus máquinas, y averiguar por qué no funciona una conexión. Necesitas saber qué son una dirección y un
puerto ([las ideas de las redes](40-network-ideas.md)), y cómo crear una red y dar a una máquina una tarjeta en ella ([redes de un nodo](41-networks-of-a-node.md)).

## La idea

Un programa que ofrece algo espera en un **puerto** numerado de su máquina. Una página web espera en el puerto 80 o en el 443. Una base de datos PostgreSQL espera en el 5432. Un
**cortafuegos** decide qué llamadas llegan hasta ese puerto.

En Oxhive el cortafuegos no está dentro de la máquina. Está en el nodo, en la tarjeta de cada máquina, así que el sistema de dentro no puede desactivarlo. Funciona así:

- **Nadie puede llamar a una máquina hasta que lo dice una regla.** Eso incluye a las otras máquinas de la misma red y del mismo grupo.
<!-- pending: rules for what goes out -->
- **Una máquina puede llamar a otras.** A su salida no se limita nada, hasta que escribes una regla para su grupo en **What may leave** (qué puede salir). Desde entonces sus
  máquinas solo empiezan lo que dicen esas reglas. Aquello a lo que llama tiene su propia puerta.
- **Las respuestas no necesitan regla.** Si web-1 puede llamar a db-1, lo que responde db-1 vuelve.

![De tres llamadas a la base de datos, solo pasa de su tarjeta la que permite una regla](img/43-the-door.svg)

Las reglas no se escriben entre direcciones. Pones las máquinas en **grupos** con el nombre de lo que hacen, y después escribes una frase: *web puede llegar a db en tcp/5432*.
Cuando hay una segunda máquina para la web, la añades al grupo, y las reglas se quedan como están.

`tcp` y `udp` son las dos maneras en que hablan los programas por una red. Cuál se usa, y en qué puerto, está en el manual del programa. `icmp` es lo que usa `ping`, y no tiene
puerto.

> **Conviene saber.** Este cortafuegos es para las tarjetas que están en una red de Oxhive. Una tarjeta con **NAT**, o en un puente que hiciste a mano, no pasa por él.

## Un caso real: una tienda y su base de datos

Una tienda pequeña tiene una página web y una base de datos. La página se tiene que ver desde la oficina. La base de datos guarda los pedidos, y solo debe llegar a ella la máquina
de la web.

![La oficina llega a web-1, y solo web-1 tiene una tarjeta en la red donde está la base de datos](img/43-two-networks.svg)

Hay dos redes:

| Red | Llega a | Direcciones | Por qué |
|---|---|---|---|
| `office` | Una red física | `192.0.2.0/24` | En ella están los portátiles de la oficina |
| `inside` | Solo este nodo, que también da direcciones y nombres | `10.10.0.0/24` | Para lo que nadie de fuera debe ver |

web-1 tiene una tarjeta en cada una. db-1 tiene solo una, en `inside`. Esto ya es una protección: desde la oficina no hay camino a la base de datos, digan lo que digan las reglas.

La configuración inicial de web-1 configura las dos tarjetas en su primer arranque. La primera es la de `office`, con la dirección fija 192.0.2.20. La segunda pide su dirección.

> **Cuidado.** Si seguiste una versión anterior de esta página, escribiste un archivo para la segunda tarjeta, `/etc/netplan/60-inside.yaml`. Bórralo. Con ese archivo y la
> configuración inicial juntos, Ubuntu 24.04 puede esperar dos minutos en cada arranque a una tarjeta con un nombre que ya no está.

El nodo le da una dirección, e `ip -br a` muestra las dos tarjetas con las suyas. En nuestra prueba la de `inside` fue 10.10.0.128.

### Dos programas pequeños para practicar

Puedes seguir esto con un servidor web y una base de datos de verdad. Para probar el cortafuegos basta con que algo escuche, así que aquí tienes dos programas de unas pocas líneas.
Las dos máquinas tenían Ubuntu 24.04, que ya trae Python.

En db-1, guarda esto como `db.py` y arráncalo con `python3 db.py 0.0.0.0`:

```python
import socketserver, sys
class Answer(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall(b"12 orders\n")
        self.request.recv(100)
socketserver.ThreadingTCPServer.allow_reuse_address = True
socketserver.ThreadingTCPServer((sys.argv[1], 5432), Answer).serve_forever()
```

En web-1, guarda esto como `web.py` y arráncalo con `sudo python3 web.py`:

```python
import http.server, socket
class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        try:
            with socket.create_connection(("db-1.inside.internal", 5432), 3) as s:
                text = "The shop has " + s.recv(100).decode()
        except OSError as e:
            text = f"The shop cannot reach its database: {e}\n"
        self.send_response(200)
        self.end_headers()
        self.wfile.write(text.encode())
http.server.ThreadingHTTPServer(("0.0.0.0", 80), Page).serve_forever()
```

La página pregunta a la base de datos el número de pedidos. Si no puede, dice por qué.

### 1. Todavía no hay nada abierto

Desde un portátil de la oficina, pide la página:

```sh
curl -m 5 http://192.0.2.20
```

```text
curl: (28) Connection timed out after 5001 milliseconds
```

El programa está en marcha, y aun así no responde nadie. Oxhive no rechaza la llamada, la descarta. Por eso el portátil espera hasta que se cansa. Recuerda esta espera: es la señal
de un cortafuegos cerrado.

### 2. Dos grupos

1. Abre **Networks** (redes) y busca **Groups** (grupos). Pulsa **New group** (grupo nuevo).
2. En **Name** (nombre) escribe `web`, y marca web-1. Pulsa **Continue** (continuar).
3. Oxhive muestra lo que haría el cambio antes de hacerlo. Aquí dice "Nothing has to change on the node." (no hay que cambiar nada en el nodo), porque ninguna regla usa todavía el
   grupo. Pulsa **Apply** (aplicar).
4. Haz lo mismo con un grupo `db` que tenga db-1.

### 3. La oficina puede llegar a la página

1. En **Who may reach whom** (quién puede llegar a quién), pulsa **New rule** (regla nueva).
2. En **Who** (quién), elige **Some addresses** (algunas direcciones), y en **Addresses** (direcciones) escribe `192.0.2.0/24`.
3. En **May reach** (puede llegar a) elige `web`. En **On** (en) escribe `tcp/80`.
4. Deja **Name** vacío: se llamará `addresses-to-web`. En este ejemplo escribimos `office-to-web`.
5. Pulsa **Continue**. "This will be done on the node:" (esto se hará en el nodo) tiene un solo paso, que carga el cortafuegos. Pulsa **Apply**.

Pide otra vez la página. Ahora responde que la tienda no llega a su base de datos, porque se agotó el tiempo:

```text
The shop cannot reach its database: timed out
```

Es un paso adelante. El portátil llega a web-1, y ahora es web-1 quien espera en vano a db-1.

### 4. Pregunta antes de abrir

Ya sospechas qué falta. No tienes que adivinarlo: en **Why does this not arrive?** (¿por qué no llega esto?), escribe web-1, db-1 y `tcp/5432`, y pulsa **Check** (comprobar). Dice
**It does not arrive** (no llega), y debajo recorre el camino paso a paso, hasta el que lo para:

| Paso | Qué dice | |
|---|---|---|
| **Card** (tarjeta) | It is on, with its card connected (está encendida, con su tarjeta conectada) | Pasa |
| **Network** (red) | The network inside is as it was decided (la red inside está como se decidió) | Pasa |
| **Card** | It is on, with its card connected | Pasa |
| **Address** (dirección) | Its address on inside is 10.10.0.129. With another one it does not arrive (su dirección en inside es 10.10.0.129; con otra no llega) | Pasa |
| **Leaving** (al salir) | It uses its own card and address, or it would not leave (usa su propia tarjeta y su propia dirección, o no saldría) | Pasa |
| **Arriving** (al llegar) | No rule allows it and inbound traffic is denied by default. (ninguna regla lo permite, y el tráfico de entrada se deniega si no se dice otra cosa) | Se para aquí |

La primera tarjeta es la de web-1, y la segunda la de db-1. Junto al último paso hay un botón **New rule**. La respuesta sale de las mismas reglas que tiene cargadas el nodo. No se
envía ningún paquete, así que puedes preguntar por un programa que todavía no has instalado. Si una de las máquinas está apagada, se para en **Card**: arráncala para ver el resto.

### 5. La página puede llegar a la base de datos

Añade la segunda regla: **Who** `web`, **May reach** `db`, **On** `tcp/5432`. Aquí se llama `web-to-db`.

![El diálogo New rule: quién es web, puede llegar a db, en tcp/5432, y el nombre es opcional](../img/43-new-rule.png)

Después pide la página desde el portátil, y ya dice cuántos pedidos hay:

```text
The shop has 12 orders
```

Y **Why does this not arrive?** dice ahora **Not stopped by Oxhive** (Oxhive no lo para). Su paso **Arriving** pasa, con "Rule 'web-to-db' allows it." (la regla 'web-to-db' lo
permite) y un botón que abre la regla. Nunca dice que funciona, porque no ve dentro de db-1: "Oxhive lets it through. What is left is the system of the other machine, with its own
firewall, and its program." (Oxhive lo deja pasar; queda el sistema de la otra máquina, con su propio cortafuegos, y su programa).

Esta captura es de una versión anterior de la página, que lo llamaba "Check a connection" (comprobar una conexión) y respondía "Yes" (sí):

![En la página de antes, la comprobación de web-1 a db-1 en tcp/5432 dice Yes, porque lo permite la regla web-to-db](../img/43-check.png)

Estas son las dos reglas y los dos grupos, como los tiene la página:

![Dos reglas, de la oficina a web y de web a db, y los grupos db y web con una máquina cada uno](../img/43-networks-page.png)

### 6. Comprueba lo que tiene que seguir cerrado

Una puerta abierta se nota cuando falta. Una que debería estar cerrada no la nota nadie. Pregunta también por esas, siempre que termines un cambio:

| De | A | En | Por qué no llega |
|---|---|---|---|
| 192.0.2.50, un portátil | db-1 | `tcp/5432` | The network inside is not connected to anything outside, so nobody gets in from there. (la red inside no está conectada a nada de fuera, así que por ahí no entra nadie) |
| 192.0.2.50 | web-1 | `tcp/22` | No rule allows it and inbound traffic is denied by default. |
| db-1 | web-1 | `tcp/80` | Una regla va en un solo sentido. |
| web-1 | db-1 | `icmp` | La regla es para el puerto 5432, y `ping` es otra cosa. |
| 198.51.100.7, alguien de fuera | web-1 | `tcp/80` | La regla es solo para las direcciones de la oficina. |

La cuarta línea es una trampa frecuente. `ping` no recibe respuesta de db-1, y la base de datos funciona perfectamente. **Para saber si un puerto está abierto, prueba ese puerto**,
por ejemplo con `nc -vz -w 3 db-1.inside.internal 5432` en web-1.

Cuando preguntas por una máquina con dos tarjetas, puede haber un camino por cada red. La página muestra el que llega más lejos, y ese es el que decide. Los demás están plegados
debajo, como "1 other way" (otro camino).

## ¿Por qué no funciona?

Cuando falla una conexión, la primera pista es cómo falla. Esperar y que te rechacen son fallos distintos.

![Cuatro preguntas, desde la respuesta de Oxhive hasta un segundo cortafuegos dentro de la máquina](img/43-why-not.svg)

### Se rechaza al momento

En db-1 paramos el programa y lo arrancamos con `127.0.0.1` en lugar de `0.0.0.0`. Esa dirección significa "solo esta máquina". Muchas bases de datos se instalan así. La página
dice entonces que la conexión se rechazó:

```text
The shop cannot reach its database: [Errno 111] Connection refused
```

**Why does this not arrive?** sigue diciendo **Not stopped by Oxhive**, y tiene razón: la llamada llegó a db-1. Fue el sistema de db-1 el que respondió que nadie espera en ese
puerto. No toques el cortafuegos. Mira en db-1 qué está escuchando:

```sh
ss -ltn | grep 5432
```

```text
LISTEN 0      5          127.0.0.1:5432      0.0.0.0:*
```

Con `0.0.0.0:5432`, o con la dirección de db-1, se llega desde fuera.

### Espera, y Oxhive no lo para

Entonces la llamada pasó el cortafuegos del nodo, y no respondió nadie. O la máquina tiene otra dirección dentro, o tiene un cortafuegos propio. En db-1 activamos `ufw`, el de
Ubuntu, con solo el puerto 22 abierto. La página volvió a decir "timed out" (se agotó el tiempo), y Oxhive seguía sin pararlo, porque no ve dentro de la máquina. Con
`sudo ufw allow 5432/tcp` en db-1 volvieron los pedidos.

No hace falta un segundo cortafuegos dentro. Si lo conservas, abre cada puerto en los dos.

Si no sabes cuál de estas cosas es, pulsa **Follow a real packet** (seguir un paquete real), debajo de la respuesta, y haz la llamada otra vez. Durante 20 segundos el nodo mira lo
que pasa por las tarjetas de las dos máquinas. Después dice si el paquete salió, si llegó, y qué se respondió. Hace falta un administrador que pueda cambiar las redes. Lo explica
[Why does this not arrive?](../../TRAFFIC.md)

### Ver quién está hablando de verdad

**Conversations** (conversaciones) muestra lo que pasa por las redes del nodo en este momento. Pulsa **Show them** (mostrarlas), y pide la página unas cuantas veces:

| De | A | Servicio | Red |
|---|---|---|---|
| 192.0.2.50 | web-1 192.0.2.20 | tcp/80 | office |
| web-1 10.10.0.128 | db-1 10.10.0.129 | tcp/5432 | inside |
| web-1 10.10.0.128 | Node node-a 10.10.0.254 | udp/53 | inside |

La tercera línea es web-1 preguntando al nodo la dirección de db-1. Nadie escribió una regla para eso: una red donde el nodo da direcciones y nombres deja pasar esas preguntas.

Lo que para el cortafuegos no está en esta lista. Así que responde a una pregunta: si la llamada está aquí, el cortafuegos la dejó entrar. También muestra llamadas que no
esperabas, por ejemplo una máquina que habla con una dirección que no conoce nadie. Solo cuenta mientras miras, y no lee lo que se dice.

## Cambiar las reglas de máquinas que están trabajando

- **Un cambio tiene efecto al momento** y no se reinicia nada.
- **Quitar una regla no corta lo que está abierto.** Quitamos `web-to-db` mientras web-1 tenía una conexión con la base de datos. La conexión siguió, y no se dejó entrar una nueva.
  Si necesitas cortarla ahora, reinicia el programa o la máquina que la tiene.
- **Un cambio solo de las reglas no se deshace solo.** Otros cambios de las redes sí, a no ser que después todavía se llegue al nodo ([redes de un nodo](41-networks-of-a-node.md)).
  Las reglas son solo de las máquinas, así que no pueden dejarte fuera del nodo.
- **Para cambiar una regla de sitio sin un hueco**, añade la nueva, compruébala, y después borra la antigua.
- Cada cambio está en el [registro de auditoría](54-audit.md), con quién lo hizo.

## Cómo mantenerlo legible

- Llama a los grupos por lo que hacen las máquinas (`web`, `db`, `backup`), no por dónde están.
- Una máquina puede estar en varios grupos. Es mejor tener tres grupos con un significado claro que uno llamado `servers`.
- Abre un puerto, no un rango, a no ser que el programa lo necesite. `tcp/1-65535` es lo mismo que no tener cortafuegos.
- Para administrar (SSH, puerto 22) escribe una regla propia desde las direcciones de quien administra, o usa el [acceso remoto](45-remote-access.md) y no abras nada.
- `0.0.0.0/0` significa todo el mundo. Está bien para una página web pública, y para poco más.

## Todos los ajustes

Todo esto está en **Networks**. Para verlo, hay que poder ver el nodo entero. Para cambiarlo, hace falta el permiso "Change networks and the firewall" (cambiar las redes y el
cortafuegos), que se da en [personas y roles](50-people-and-roles.md).

### Grupos

| Ajuste | Para qué sirve | Ten en cuenta |
|---|---|---|
| **Name** | Cómo lo llaman las reglas | Hasta 32 letras, cifras, `.`, `-` o `_`. Después no se puede cambiar |
| Las máquinas | Quién está en él | Puede estar una máquina apagada. En la lista también hay contenedores, y no hay plantillas <!-- pending: containers in the list of the page --> |
| **Edit…** (editar) | Añadir o sacar máquinas | Todas las reglas del grupo valen para la nueva desde ese momento |
| **Delete…** (borrar) | Quitar el grupo | Solo si no lo usan ninguna regla ni ningún servicio. Si no, no se puede pulsar, y dice "A rule uses it: delete the rule first" (la usa una regla: borra antes la regla) |

### Reglas

| Ajuste | Para qué sirve | Ten en cuenta |
|---|---|---|
| **Who** | Un grupo, o **Some addresses** | A un grupo se le reconoce por la tarjeta de sus máquinas, no por la dirección que dicen tener |
| **Addresses** | Una dirección (`192.0.2.50`) o un bloque (`192.0.2.0/24`), de IPv4 o de IPv6 | También cubre a las máquinas con esas direcciones. IPv4 e IPv6 necesitan una regla cada una |
| **May reach** | El grupo al que se llama | Siempre un grupo, también para una sola máquina |
| **On** | Uno o varios: `tcp/443`, `udp/5000-5010`, `icmp` | Separados por comas o espacios. Solo números, no nombres como `https` |
| **Name** | Cómo la llaman las respuestas de Oxhive | Opcional. No hay dos reglas con el mismo |

Las reglas solo abren. No hay ninguna regla que prohíba, así que su orden no importa: si una permite una llamada, entra.

Estos grupos y estas reglas son de un solo nodo. Una red entre nodos tiene los suyos, que son iguales en todos ellos ([redes entre nodos](42-networks-between-nodes.md)). Lo que
cambia con IPv6 está en [su capítulo](44-ipv6.md).

### Why does this not arrive?

| Campo | Qué escribir |
|---|---|
| **From** (de), **to** (a) | El nombre o el número de una máquina, o una dirección, de IPv4 o de IPv6. Uno de los dos tiene que ser una máquina |
| **on** | Un solo servicio: `tcp/443`, `udp/53` o `icmp` |

Hay tres respuestas. **Not stopped by Oxhive** e **It does not arrive** ya las has visto. **Not known** (no se sabe) aparece cuando Oxhive no puede decir uno de los pasos. Un caso
es una regla para algunas direcciones, cuando la máquina que llama no tiene ninguna fija y podría tener una de esas u otra. Con una regla para `10.10.0.0/25`, que es la mitad de la
red, en una red donde nadie dijo a Oxhive la dirección de web-1, el paso **Arriving** dice que la regla solo cubre algunas de las direcciones que puede usar la máquina, y que le
des direcciones fijas:

```text
Rule 'half' covers only some of the IPs the machine may use; give it fixed IPs.
```

Haz lo que dice: escribe la dirección de esa máquina en su tarjeta. Donde el nodo da las direcciones, Oxhive las conoce.

Si todavía no se ha conservado un cambio de las redes, la respuesta es con ese cambio, y lo dice.

### Desde un programa

La página usa la misma [API](../../API.md) que puedes usar tú. Para hacer una pregunta, basta un token que pueda leer el nodo entero:

```sh
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  $OXHIVE/api/networks/explain -d '{"from": "vm-101", "to": "vm-102", "service": "tcp/5432"}'
```

Responde esto, en una sola línea:

```json
{
  "verdict": "allowed",
  "summary": "YES: vm-101 → vm-102 over tcp/5432. Rule 'web-to-db' allows it. Decided at: the entrance to vm-102 (network inside).",
  "paths": [
    {
      "network": "inside",
      "verdict": "allowed",
      "rule": "web-to-db",
      "point": "the entrance to vm-102 (network inside)",
      "detail": "Rule 'web-to-db' allows it."
    }
  ]
}
```

Aquí una máquina es `vm-` y su número. El `verdict` (veredicto) es `allowed` (permitido), `blocked` (bloqueado) o `depends_on_ip` (depende de la dirección). Es una buena
comprobación para cada noche: pregunta por lo que tiene que estar abierto y por lo que tiene que estar cerrado.

| Ruta | Qué hace |
|---|---|
| `GET /networks` | Grupos, reglas y redes, con su `revision` |
| `POST /networks/preview` | Lo que haría un cambio, sin hacerlo |
| `PUT /networks` | Hace el cambio. Lleva la `revision` que leíste, para que no escribas encima del cambio de otra persona |
| `POST /networks/explain` | Si las reglas dejan que uno llegue al otro, y cuál |
| `POST /networks/follow` | Lo que pregunta la página: cada paso, hasta el primero que lo para |
| `POST /networks/try` | Sigue un paquete real durante 20 segundos como mucho |
| `GET /networks/talks` | Las conversaciones. La primera pregunta empieza la cuenta, así que pregunta dos veces |

## Qué puede ir mal

| Mensaje | Qué significa | Qué hacer |
|---|---|---|
| No rule allows it and inbound traffic is denied by default. | La puerta está cerrada, como al principio | Escribe la regla, o pon la máquina en el grupo que la tiene |
| They share no network, and Oxhive does not take anything from one to another. Connect them to a common one, or have a machine as a router (no comparten ninguna red, y Oxhive no lleva nada de una a otra; conéctalas a una común, o ten una máquina como router) | Aquí una regla no sirve de nada: no hay camino | Da a una de ellas una tarjeta en la red de la otra, o pon un router entre ellas |
| The network inside is not connected to anything outside, so nobody gets in from there | Preguntaste desde una dirección de fuera, y la red no sale del nodo | Si hay que llegar a ella, da a la máquina una tarjeta en una red que salga |
| Rule x has no effect: web and new share no network (la regla x no tiene efecto: web y new no comparten ninguna red) | Un aviso. La regla está bien, pero ninguna máquina de un grupo ve a una del otro | Mira las tarjetas de las máquinas, o si el grupo está vacío |
| Invalid service: "https". Use tcp/443, udp/5000-5010 or icmp (servicio no válido) | **On** admite números | Escribe `tcp/443` |
| 192.0.2.10/24 is not the start of the block; did you mean 192.0.2.0/24? (no es el principio del bloque; ¿querías decir 192.0.2.0/24?) | Un bloque se escribe desde su primera dirección | Para el bloque entero, toma lo que propone. Para esa máquina sola, escribe `192.0.2.10` |
| Duplicate rule: web-to-db (regla duplicada) | Hay otra con ese nombre | Elige otro nombre, o déjalo vacío |
| Somebody changed the networks in the meantime. Look at them again before going on. (alguien cambió las redes mientras tanto; míralas otra vez antes de seguir) | Otra persona hizo un cambio mientras escribías el tuyo | Cierra, mira lo que hay ahora, y repítelo |
| Ask about a single port, for example tcp/443 (pregunta por un solo puerto, por ejemplo tcp/443) | **Why does this not arrive?** no admite rangos | Pregunta por uno de ellos |
| I do not know "printer": use the name of a machine with a network, or an address (no conozco "printer": usa el nombre de una máquina con una red, o una dirección) | Ninguna máquina tiene ese nombre | Mira el nombre |
| It is behind NAT, where nobody can call it. Connect it to a network (está detrás de NAT, donde no puede llamarla nadie; conéctala a una red) | La tarjeta de esa máquina no está en una red de Oxhive | Dale una tarjeta en una, o [publica el puerto](02-first-machine.md) |
| Neither end is a machine: Oxhive does not filter that traffic (ninguno de los dos extremos es una máquina: Oxhive no filtra ese tráfico) | Preguntaste por dos direcciones que no son de máquinas | Lo que hay entre ellas depende de tu router |
| Docker stops the traffic between the machines of a network. Oxhive does not change it. (Docker para el tráfico entre las máquinas de una red; Oxhive no lo cambia) | Un aviso. Hay un segundo cortafuegos en el nodo. También puede ser `ufw`, `firewalld` u otro | Debajo están las líneas que hay que escribir en el nodo para dejarlo pasar. Es mejor no tener Docker en el propio nodo |

Los pasos de **Why does this not arrive?**, el mensaje sobre NAT y el último de la tabla se han tomado del programa.

## Pruébalo

**1.** Quieres que web-1 pueda hacer `ping` a db-1, para saber desde un script si está encendida. ¿Qué regla hace falta? ¿Podrá entonces db-1 hacer `ping` a web-1?

<details><summary>Respuesta</summary>

**Who** `web`, **May reach** `db`, **On** `icmp`. db-1 responde a web-1, porque las respuestas no necesitan regla. En el otro sentido sigue cerrado, porque sería db-1 quien llama:

```text
web-1$ ping -c 2 -W 1 db-1.inside.internal
2 packets transmitted, 2 received, 0% packet loss
db-1$ ping -c 2 -W 1 web-1.inside.internal
2 packets transmitted, 0 received, 100% packet loss
```

</details>

**2.** La página todavía no está lista, y solo la debe ver el portátil 192.0.2.50. ¿Qué cambias, y cómo lo compruebas?

<details><summary>Respuesta</summary>

Edita `office-to-web` y escribe `192.0.2.50` en **Addresses**, sin un bloque. Después comprueba dos cosas: que el portátil sigue entrando, y que otra dirección de la oficina, como
192.0.2.1, no llega.

</details>

**3.** Alguien te escribe: "El programa de informes no llega a la base de datos, dice *Connection refused*. ¿Puedes abrir el cortafuegos?" ¿Qué respondes?

<details><summary>Respuesta</summary>

Que la causa no es el cortafuegos. Cuando está cerrado, la llamada espera hasta que se agota el tiempo. Si se rechazó, la llamada llegó, y no había nada escuchando en ese puerto de
la máquina de la base de datos. Pregunta si el programa está en marcha, en qué puerto, y si escucha solo en 127.0.0.1. Y mira **Why does this not arrive?** antes de escribirlo,
para estar seguro.

</details>

## Para saber más

- [Redes entre nodos](42-networks-between-nodes.md), donde las mismas reglas valen en todos los nodos.
- [Proteger el nodo](55-hardening.md): qué más hay que cerrar.
- [Encontrar un fallo](80-find-a-fault.md), cuando no está claro que la causa sea la red.
- Por dentro: [cómo está hecho el filtro y qué no hace](../../../crates/oxhive-net/README.md).
