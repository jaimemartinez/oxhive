<!-- made from 43f570c5, text 96ee30317957 -->
# Automatizar

[English](../72-automation.md)

Al final de este capítulo podrás hacer con un script lo que haces con la página: crear máquinas, preguntar cada mañana por las copias de seguridad y recibir los avisos en un programa
tuyo. Necesitas saber un poco de la terminal, y qué son una [máquina](10-machines.md) y una [copia de seguridad](30-backups.md).

Todos los scripts de este capítulo se ejecutaron tal como están escritos aquí, con sus comentarios en inglés, en un nodo de pruebas, y las respuestas son las suyas. Solo se cambiaron los
puertos y los nombres de los ordenadores.

## La idea: la página no tiene secretos

La página lo hace todo preguntando al nodo por una dirección, `/api`. Un script puede pedir ahí las mismas cosas, de la misma manera. No hay nada que solo la página pueda hacer con una
máquina.

Lo que cambia es quién pregunta. Una persona inicia sesión con una contraseña. Un script usa un **token**: una clave larga que creas para él, con un rol, y que puedes revocar sin tocar
nada más.

Lo que tarda no hace esperar al script con la línea abierta. Oxhive responde enseguida con el número de una tarea, y el script pregunta cómo va.

![El script pide una máquina, recibe el número de una tarea, y pregunta por ella hasta que dice ok o error](img/72-task.svg)

## Paso a paso: la primera pregunta

**1. Crea un token.** En el menú con tu nombre, abre tu cuenta, y en **API tokens** (tokens de la API) crea uno. Pide:

- **Name** (nombre): el del script, y no el tuyo. Es como lo reconocerás en la [auditoría](54-audit.md).
- El rol, y si es para todas las máquinas o solo para algunas.
- **Expires** (caduca): en cuántos días. Ponle un final, y una nota en tu calendario.

![Lector si solo lee, operador si arranca o hace copias, y administrador solo de sus máquinas si es posible](img/72-token.svg)

El token se muestra una vez, y empieza por `oxh_`. Nunca tiene más acceso que tú. Si tu rol baja, el suyo también.

**2. Guárdalo en un archivo que solo tú puedas leer**, y no en el script. Lo que se escribe en una orden lo pueden ver los demás usuarios de ese ordenador, y se queda en el historial. Dos
archivos, en el ordenador donde se ejecutan los scripts:

```sh
umask 077
nano ~/oxhive.token
```

Pega ahí el token y guarda. Después:

```sh
printf 'header = "Authorization: Bearer %s"\ncacert = "%s/oxhive.pem"\n' "$(cat ~/oxhive.token)" "$HOME" > ~/oxhive.curl
```

**3. Trae el certificado**, si el nodo se hizo el suyo. Pídelo, y compara su huella con la que ves en **Nodes** (nodos), **Certificate** (certificado):

```sh
openssl s_client -connect node.example.com:8443 -servername node.example.com </dev/null 2>/dev/null | openssl x509 > ~/oxhive.pem
openssl x509 -in ~/oxhive.pem -noout -fingerprint -sha256
```

> **Cuidado.** No uses `curl -k`. Acepta cualquier ordenador que responda, y le da tu token.

**4. Pregunta.**

```sh
export OXHIVE=https://node.example.com:8443
curl -sS -K ~/oxhive.curl $OXHIVE/api/vms | jq -r '.[] | [.id, .settings.name, .status] | @tsv'
```

```text
100	web-01	stopped
101	class-01	stopped
102	class-02	stopped
103	class-03	stopped
```

`jq` lee las respuestas, que son JSON. Está en Debian y Ubuntu: `sudo apt install jq`.

El nodo dice cómo está de la misma manera:

```sh
curl -sS -K ~/oxhive.curl $OXHIVE/api/node | jq '{hostname, version, cores, cpu_percent, memory_total, memory_used, nfs}'
```

```text
{
  "hostname": "north",
  "version": "0.1.0",
  "cores": 6,
  "cpu_percent": 99.84076690673828,
  "memory_total": 12541427712,
  "memory_used": 9589334016,
  "nfs": null
}
```

La respuesta entera tiene además el sistema, cuántos segundos lleva encendido el nodo y qué puede hacer: UEFI, TPM, bridges, máquinas para ARM. `nfs` es quién es el nodo para los
servidores NFS: su nombre en `host` y, en `own`, un segundo nombre si lo tiene. Es `null` mientras el nodo no ha usado NFS. Dos nodos que digan ahí lo mismo no deben compartir una unidad,
porque el servidor los toma por uno solo.

Un token que solo ve algunas máquinas recibe `null` en `cpu_percent` y `memory_used`: la carga de todo el nodo diría que hay otras.

## Haz algo, y espera a que termine

Esta es una petición para crear una máquina, y su respuesta:

```sh
curl -K ~/oxhive.curl -H 'Content-Type: application/json' $OXHIVE/api/vms \
  -d '{"settings": {"name": "web-01", "cores": 1, "memory_mib": 128}, "disks": [{"size_gib": 1}]}'
```

```json
{"task":3}
```

Dice que se ha aceptado, y no que esté hecho. El error más común de un script es quedarse ahí. Estas dos funciones, en un archivo `ox.sh`, lo hacen bien, y los demás scripts las usan:

```sh
# ox METHOD ROUTE [BODY]: one request. OXHIVE and the file oxhive.curl say to whom and as whom.
ox() {
  curl -sS --fail-with-body -K "$HOME/oxhive.curl" -H 'Content-Type: application/json' \
    -X "$1" "$OXHIVE/api$2" ${3:+-d "$3"}
}

# ox_do METHOD ROUTE [BODY]: a request that starts a task. It ends when the task does, and fails if it fails.
ox_do() {
  local answer task state at=
  case $2 in /at/*) at=${2#/at/}; at=/at/${at%%/*} ;; esac   # the task is in the node that does it
  answer=$(ox "$@") || { echo "$answer" >&2; return 1; }
  task=$(jq .task <<<"$answer")
  while :; do
    answer=$(ox GET "$at/tasks/$task") || { echo "$answer" >&2; return 1; }
    state=$(jq -r .state <<<"$answer")
    [ "$state" = running ] || break
    sleep 1
  done
  jq -r '"\(.action): \(.state) \(.message // "")"' <<<"$answer"
  [ "$state" = ok ]
}
```

La primera, `ox`, hace una petición. La segunda, `ox_do`, hace una que empieza una tarea: termina cuando termina la tarea, y falla si ella falla. Con ellas, la segunda parte de esta línea solo
se ejecuta si la primera terminó bien:

```sh
. ./ox.sh
ox_do POST /vms/100/power/start && echo "it is on"
```

Y un error no se pierde. Esto es una máquina que ya estaba encendida:

```text
start: error The machine is already running
```

## Crea las máquinas de un aula

Un buen script se puede ejecutar dos veces. Este crea solo lo que falta, así que, si se corta a la mitad, ejecútalo otra vez:

```sh
#!/bin/bash
# Makes the machines of a classroom that are missing. Those that exist are not touched.
set -euo pipefail
. ./ox.sh
there=$(ox GET /vms | jq -r '.[].settings.name')
for n in 01 02 03; do
  name=class-$n
  if grep -qx "$name" <<<"$there"; then echo "$name is already there"; continue; fi
  ox_do POST /vms "{\"settings\": {\"name\": \"$name\", \"cores\": 1, \"memory_mib\": 128, \"tags\": [\"classroom\"]},
    \"disks\": [{\"size_gib\": 1}]}"
done
```

La primera vez, y la segunda, cuando dice de cada una que ya está ahí:

```text
create: ok
create: ok
create: ok
```

```text
class-01 is already there
class-02 is already there
class-03 is already there
```

Tienen la etiqueta `classroom` (aula), así que después puedes encontrarlas juntas. Para crearlas con su sistema ya instalado, empieza desde una [plantilla](11-templates-and-cloud-init.md).

## Pregunta cada mañana si las copias están bien

Falla si una máquina no tiene ninguna copia de las últimas 26 horas que se haya vuelto a leer bien. Solo usa lo que trae Python:

```python
#!/usr/bin/env python3
"""Fails if a machine has no backup of the last 26 hours that was read back well."""
import json, os, ssl, sys, time, urllib.request

ADDRESS = os.environ["OXHIVE"]
TOKEN = open(os.path.expanduser("~/oxhive.token")).read().strip()
TRUST = ssl.create_default_context(cafile=os.path.expanduser("~/oxhive.pem"))

def ask(route):
    request = urllib.request.Request(ADDRESS + "/api" + route, headers={"Authorization": "Bearer " + TOKEN})
    with urllib.request.urlopen(request, context=TRUST, timeout=30) as answer:
        return json.load(answer)

machines, backups = ask("/vms"), ask("/backups")
if backups.get("error"):
    sys.exit("The backups cannot be read: " + backups["error"])

limit, bad = time.time() - 26 * 3600, 0
for m in machines:
    good = [b["created"] for b in backups["items"]
            if b["vm"] == m["id"] and b["verified"] and b["verified"]["damaged"] == 0]
    if not good or max(good) < limit:
        bad += 1
        print(m["settings"]["name"], "has no good backup" if not good else "has an old one: " + time.ctime(max(good)))
print(f"{len(machines)} machines, {bad} without a recent backup")
sys.exit(1 if bad else 0)
```

Antes de hacer ninguna ("has no good backup", no tiene una copia buena), y después:

```text
web-01 has no good backup
class-01 has no good backup
class-02 has no good backup
class-03 has no good backup
4 machines, 4 without a recent backup
```

```text
4 machines, 0 without a recent backup
```

Termina con 1 cuando falta algo, que es lo que miran otros programas. Basta un token con el rol de lector (**Viewer**). Para ejecutarlo cada día a las ocho con `cron`, añade esta línea con
`crontab -e`. Si ese ordenador puede enviar correo, `cron` te envía lo que dice:

```text
0 8 * * * OXHIVE=https://node.example.com:8443 python3 /home/ana/backups.py
```

> **Conviene saber.** Mira las primeras líneas del script que preguntan por `error`. Si las copias no se pueden leer, la lista llega vacía. Un script que no mira eso dice que todo está bien
> el peor día.

## Recibe los avisos en un programa

Oxhive puede enviar cada aviso a una dirección tuya. Cualquiera puede escribir a una dirección, así que cada mensaje va firmado con un secreto que solo conocen los dos. El programa lo comprueba, y
también que no sea un mensaje antiguo repetido:

```python
#!/usr/bin/env python3
"""Receives the alerts of Oxhive, checks who signs them, and writes them down."""
import base64, hashlib, hmac, json, time
from http.server import BaseHTTPRequestHandler, HTTPServer

secret = open("hook.secret").read().strip()
# The one that the page of Oxhive gives begins with whsec_, and the rest of it is in base64.
KEY = base64.b64decode(secret[6:]) if secret.startswith("whsec_") else secret.encode()

class Hook(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        name, when = self.headers.get("webhook-id", ""), self.headers.get("webhook-timestamp", "0")
        mine = hmac.new(KEY, f"{name}.{when}.".encode() + body, hashlib.sha256).digest()
        given = [s[3:] for s in self.headers.get("webhook-signature", "").split() if s.startswith("v1,")]
        fresh = when.isdigit() and abs(time.time() - int(when)) < 300
        well = fresh and any(hmac.compare_digest(base64.b64encode(mine).decode(), s) for s in given)
        self.send_response(204 if well else 401)
        self.end_headers()
        if well:
            for a in json.loads(body)["alerts"]:
                print(a["status"], a["severity"], a["title"], sep=" | ", flush=True)

    def log_message(self, *_):
        pass

HTTPServer(("127.0.0.1", 9000), Hook).serve_forever()
```

Guárdalo como `hook.py` donde vaya a ejecutarse. Después añádelo en la página:

1. En **Alerts** (avisos), elige **Add…** (añadir) junto a **Who is told** (a quién se avisa). Te pide tu [segundo factor](53-second-factor-and-passkeys.md).
2. En **By** (por), elige **Webhook**. Ponle un nombre, como `operations`, y la dirección: `http://127.0.0.1:9000/oxhive` si el programa se ejecuta en el propio nodo.
3. Copia el **Secret** (secreto) en el archivo `hook.secret`, junto a `hook.py`. No se vuelve a mostrar. También puedes escribir uno tuyo, de 16 letras o más.
4. Marca **It is this node or a server inside my network** (es este nodo o un servidor de mi red) si el programa está ahí. Para cualquier otro ordenador, la dirección tiene que empezar por
   `https://`.
5. Escribe tu contraseña y el código, y elige **Add** (añadir).
6. Arranca el programa con `python3 hook.py`, y elige **Try it** (probarlo) en la fila de `operations`. El programa escribe que ha empezado un aviso de prueba:

```text
started | warning | Test message
```

Lo mismo se puede escribir en el nodo, en `/etc/oxhive/watch.toml`, con el secreto en `/etc/oxhive/hook.secret`. Es la manera de hacer lo mismo en muchos nodos con un script. Reinicia Oxhive
después:

```toml
[[webhooks]]
name = "operations"
url = "http://127.0.0.1:9000/oxhive"
secret_file = "hook.secret"
allow_private = true
```

`allow_private` hace aquí lo que hace la marca en la página.

Con una firma falsa responde `401` y no escribe nada. Eso también se probó.

El mismo mensaje puede llegar dos veces. Si tu programa hace algo con él, como abrir una incidencia, recuerda el `webhook-id` y descarta los repetidos. El cuerpo es este:

```json
{"id":"…","at":1800000000,"node":"north","test":false,"alerts":[{"key":"vm_stopped:100","status":"started",
 "severity":"critical","title":"…","detail":"…","started":1800000000,"ended":null}]}
```

## Prometheus

Si ya lo usas, basta un token de lector. Los nombres de las cifras empiezan por `oxhive_`:

```yaml
scrape_configs:
  - job_name: oxhive
    scheme: https
    metrics_path: /api/metrics
    authorization: { credentials_file: /etc/prometheus/oxhive.token }
    tls_config: { ca_file: /etc/prometheus/oxhive.pem }
    static_configs: [{ targets: ["node.example.com:8443"] }]
```

```text
oxhive_node_cpu_cores 6
oxhive_node_memory_total_bytes 12541427712
oxhive_node_cpu_usage_ratio 0.8921810913085938
…
```

Un Prometheus 2.45 leyó un nodo con estas líneas, sin errores. Con Oxhive parado, su `up` era 0 y las cifras faltaban.

Lo que no se sabe falta, y nunca es un cero. Haz que tus avisos de ahí también lo digan.

## Buenas costumbres

- **Un token para cada script**, con lo mínimo que necesita. Si uno se pierde, revocas ese.
- **Di a qué máquina te refieres.** Un número se vuelve a usar después de borrar una máquina. Con `?machine=` y su `identity`, que da `/vms`, Oxhive se niega si ya no es la misma, y dice que no se
  hizo nada:

  ```json
  {"error":"Machine 100 is not the one that was shown: its number is of another one now. Nothing was done"}
  ```

- **No lo pidas todo cada segundo.** Las listas llevan un `ETag`. Devuélvelo en `If-None-Match`, y mientras nada cambie la respuesta es `304`, sin cuerpo.
- **Pruébalo primero en una máquina que no importe**, sobre todo lo que borra.
- **Lo que borra no pregunta.** La página te pide que escribas el nombre. La API hace lo que se le dice.

## Todas las funciones y todos los ajustes

Hay 208 direcciones. Todas, con lo que cada una necesita, envía y responde, están en la [página de la API](../../API.md), que se escribe desde el propio programa y está en inglés. Para otros programas, lo
mismo está en `/api/openapi.json`. Estas son las reglas que son iguales en todas:

| Qué | Cómo |
|---|---|
| Quién pregunta | `Authorization: Bearer oxh_…` |
| Lo que se envía | JSON, con `Content-Type: application/json` |
| Leer, crear o hacer, cambiar, borrar | `GET`, `POST`, `PUT`, `DELETE` |
| Tamaños y horas | Bytes, salvo que el nombre termine en `_mib` o `_gib`. Segundos desde 1970, UTC |
| `200`, `204` | Hecho. `204` no tiene cuerpo |
| `202` | Es una tarea: `{"task": 12}`. Pregunta por `/tasks/12` hasta que `state` sea `ok` o `error` |
| `304` | Nada ha cambiado desde el `ETag` que enviaste |
| `400`, `422` | Algo de lo que enviaste está mal |
| `401` | El token no vale, o ha caducado |
| `403` | Su rol no basta, o esto no se puede hacer con un token |
| `404` | No existe, o el token no lo ve |
| `409` | No se puede hacer ahora |
| Otro nodo que este administra | `/at/FINGERPRINT` (su huella) antes de la ruta: `/api/at/FINGERPRINT/vms`. La tarea que empieza también está allí: `/api/at/FINGERPRINT/tasks/12` |

| De un token | En la API |
|---|---|
| Nombre, rol, máquinas, días | `POST /account/tokens`, solo desde la página |
| Lista de los tuyos, sin las claves | `GET /account/tokens`, solo desde la página |
| **Revoke…** (revocar) | `DELETE /account/tokens/{token}`, solo desde la página |

Un token no puede tocar usuarios, contraseñas, otros tokens, nodos emparejados ni las claves de las copias. Así, uno robado no puede crearse otro. Cuando cambias tu contraseña, se revocan todos tus
tokens.

Lo que necesita cada parte está en su capítulo, al final, con sus rutas.

## Qué puede ir mal

| Qué dice | Qué es | Qué hacer |
|---|---|---|
| `SSL certificate problem` (problema con el certificado) | curl no confía en el nodo | El paso 3. Si el nodo cambió su certificado, trae el nuevo |
| *Your role does not allow this: it needs “Start, stop and pause”* (tu rol no permite esto: necesita arrancar, parar y pausar) | El token es de lector | Uno con más rol, si ese script debe hacerlo |
| *This cannot be done with a token* (esto no se puede hacer con un token) | Usuarios, tokens y lo demás | Solo en la página |
| *Failed to deserialize the JSON body into the target type: settings: missing field `name`…* (falta el campo `name`) | Falta un campo, y dice cuál | Míralo en la [página de la API](../../API.md#what-is-sent) |
| *Machine 999 does not exist* (la máquina 999 no existe) | O ese token no la ve | Mira qué máquinas se le dieron |
| Funciona desde la terminal y no desde `cron` | `cron` no conoce tus variables, ni tu carpeta | Escribe `OXHIVE` y rutas enteras en su línea |

Los cuatro que tienen su frase en cursiva se vieron en la prueba.

## Pruébalo

**1.** Escribe una línea que diga cuántas máquinas están encendidas.

<details><summary>Respuesta</summary>

```sh
curl -sS -K ~/oxhive.curl $OXHIVE/api/vms | jq '[.[] | select(.status == "running")] | length'
```

</details>

**2.** Un script arranca cinco máquinas, una detrás de otra, solo con `curl`. Dice que todo fue bien, y dos están apagadas. ¿Qué falta?

<details><summary>Respuesta</summary>

Tomó el `202` por el final. Cada arranque es una tarea, y dos de ellas terminaron después en `error`. Con `ox_do` espera a cada una y dice por qué. Esas dos están en **Activity** (actividad), con su
motivo.

</details>

**3.** Luis deja la empresa. Las copias de la noche las empezaba un script suyo. ¿Qué miras antes de desactivar su usuario?

<details><summary>Respuesta</summary>

El token del script es suyo, así que se para con su usuario. Primero crea otro, de un usuario hecho para los scripts, cambia el archivo, y comprueba que funciona una noche. Las copias automáticas del
propio Oxhive no dependen de ningún usuario.

</details>

## Para saber más

- [La API](../../API.md): todas las direcciones, una a una. En inglés, como las dos siguientes.
- [Avisos](../../../crates/oxhive-watch/README.md#deliveries): cómo se firman los mensajes y cómo se vuelven a intentar.
- [Quién puede hacer qué](../../ACCESS.md), para los roles de los tokens.
- Si algo no funciona como debe, [Encontrar un fallo](80-find-a-fault.md).
