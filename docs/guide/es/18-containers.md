<!-- made from 436c6f2b, text f35b43706717 -->
# Contenedores

[English](../18-containers.md)

<!-- IMAGE: registry.example.com/wordjs:2.12.0 stands for the public name of the image. Replace it in the whole file. Not to be published before. -->

Al final de este capítulo tendrás una web y su base de datos funcionando en dos contenedores, con sus datos guardados aparte, y
habrás perdido la base de datos y la habrás recuperado. Necesitas un nodo con Oxhive ([Instalarlo](01-install.md)), y saber qué es un
contenedor ([Las ideas](00-ideas.md)) y qué son una dirección y un puerto ([Las ideas de las redes](40-network-ideas.md)). No hace falta que hayas usado
contenedores antes.

Si dudas de si quieres un contenedor, lee primero [Un contenedor o una máquina](19-container-or-machine.md).

## La idea

Un contenedor se crea a partir de una **imagen**. Una imagen es un conjunto de archivos con una nota: qué programa hay que ejecutar, en qué puertos escucha, y en qué
carpetas guarda sus datos. No instalas nada dentro. Descargas la imagen y dices cuánto puede usar.

![Los archivos de una imagen se copian al disco de un contenedor, y sus programas escriben los datos en un volumen que se queda](img/18-image-container-volume.svg)

Tres cosas tienen vidas distintas, y casi todas las pérdidas de datos vienen de confundirlas:

| | Qué tiene | Cuándo termina |
|---|---|---|
| **Imagen** | El programa, tal como lo publicó su autor | Cuando la borras. Los contenedores creados con ella siguen, porque cada uno tiene su propia copia |
| **Disco del contenedor** | Esa copia, y lo que se escriba encima | Cuando borras el contenedor |
| **Volumen** | Los datos | Solo cuando borras el propio volumen |

Una versión nueva de un programa es un contenedor nuevo creado con una imagen nueva. El antiguo se borra, con su disco. El volumen pasa al
nuevo. Así que lo que importa va en un volumen, siempre.

### Dos tipos

- Una **aplicación** ejecuta un programa: una base de datos, un servidor web. Cuando termina el programa, termina el contenedor. Sus imágenes vienen de un
  **registro** (registry), un servidor de imágenes. Docker Hub es el más conocido.
- Un **sistema** es un Linux pequeño, como Debian o Alpine, con sus propios servicios. Entras en él e instalas cosas, como en una máquina. Sigue
  en marcha hasta que lo apagas.

### Quién llega a él

![Cinco maneras de conectar un contenedor, con quién puede empezar a hablarle y por dónde sale en cada una](img/18-ways-in.svg)

Un contenedor que acabas de crear está detrás de **NAT**: sale con la dirección del nodo, y no entra nadie. Dos contenedores detrás de NAT tampoco
se ven entre sí. Para dejar entrar a alguien hay dos maneras:

- **Publicar un puerto.** Lo que llega a un puerto del nodo va a un puerto del contenedor. Es para quien viene de fuera.
- **Una red de Oxhive.** Los contenedores y las máquinas que están en ella tienen ahí una dirección, y el cortafuegos dice quién puede llegar a quién.
  Es para lo que tiene que hablar por dentro.

Un contenedor puede tener las dos cosas, y la web de este capítulo las tiene.

### Lo que no hace un contenedor

> **Cuidado.** Un contenedor se queda en su nodo. No se puede mover a otro, ni en marcha ni parado, y la alta disponibilidad no lo arranca
> en otro sitio si se pierde el nodo. Si el nodo se rompe, el camino de vuelta es una copia de seguridad restaurada a mano en otro nodo. Lo que tiene que seguir solo
> va en una máquina: [Alta disponibilidad](62-high-availability.md).

## Prepara el nodo

Los contenedores vienen desactivados, porque están menos separados del nodo que las máquinas. Un administrador de todo el nodo los activa desde la página:

1. En **Overview** (resumen), pulsa **New container…** (contenedor nuevo).
2. La primera vez, dice qué activa. Pulsa **Turn on** (activar). Si tienes un segundo factor, te pide su código.

En unos segundos se abre la ventana del contenedor nuevo. Ciérrala por ahora, porque este capítulo empieza por una red. Si las redes también están desactivadas, [**Networks** tiene su botón](41-networks-of-a-node.md#la-primera-vez).

Desde entonces los contenedores arrancan con el nodo. Para desactivarlos, abre **Images** (imágenes), **Container images** (imágenes de contenedor), pulsa los tres puntos de arriba, y **Turn off containers…** (desactivar los
contenedores). Mientras haya un contenedor, aunque esté parado, no se hace, y dice cuál. Las imágenes y los volúmenes se quedan.

Si falta algo en el nodo, `/usr/lib/oxhive/oxhive-box check` dice qué, en una terminal del nodo.

## Una web con su base de datos

Una tienda pequeña quiere su web. Está hecha con WordJS, un programa para hacer webs, que guarda lo que se escribe en PostgreSQL, una base de datos.

![Los visitantes llegan a la web por un puerto del nodo. La web llega a la base de datos por una red donde una regla lo permite](img/18-case.svg)

Desde fuera solo se llega a la web. A la base de datos no se entra más que desde la web, y solo por el puerto de la base de datos.

Estos son los nombres y las direcciones. Los tuyos serán otros: `192.0.2.10` es el nodo.

| | Base de datos | Web |
|---|---|---|
| Nombre | `db` | `web` |
| Imagen | `postgres:16` | `registry.example.com/wordjs:2.12.0` |
| Dirección en la red `shop` | `198.51.100.20` | `198.51.100.10` |
| Puerto | 5432, solo para la web | 3000, para todos |
| Volúmenes | `db-data` | `web-data` y `web-uploads` |

Necesitas dos secretos que nadie pueda adivinar. Créalos en cualquier Linux, y guárdalos en tu gestor de contraseñas:

```sh
openssl rand -hex 16
openssl rand -hex 32
```

El primero es la contraseña de la base de datos. El segundo es la clave con la que la web firma sus sesiones, y WordJS la quiere de 64
letras o más.

### 1. La red

1. Abre **Networks** (redes) y pulsa **New network…** (red nueva).
2. **Name** (nombre): `shop`. **Reaches** (llega a): **Only this node** (solo este nodo). **Addresses** (direcciones): `198.51.100.0/24`. Deja lo demás.
3. **Continue** (continuar) muestra lo que se va a hacer en el nodo. Todavía no se ha tocado nada. **Apply** (aplicar) lo hace.

La red está en la lista, y su estado es **Working** (funciona).

### 2. La base de datos

1. En **Overview**, pulsa **New container…**.
2. En **From** (desde), elige **An application of a registry** (una aplicación de un registro). En **Name**, escribe `postgres:16`, y pulsa **Continue**.
   Sin el nombre de un registro, se busca en Docker Hub. La descarga muestra cómo va. Si cierras el diálogo, se para, y la próxima
   vez sigue por donde iba.
3. El segundo paso ya tiene lo que pide la imagen. Cambia esto:

   | Campo | Escribe |
   |---|---|
   | **Name** | `db` |
   | **Connection** (conexión) | **Network shop** (red shop) |
   | **Address** (dirección) | `198.51.100.20` |
   | **Keep /var/lib/postgresql/data in a volume** (guardar /var/lib/postgresql/data en un volumen) | Déjalo marcado. El volumen se llamará `db-data` |

4. En **Variables**, pulsa tres veces **Add a variable** (añadir una variable). Así recibe una imagen sus ajustes, y la página de cada imagen dice cuáles
   conoce.

   | Variable | Valor | **Secret** (secreto) |
   |---|---|---|
   | `POSTGRES_USER` | `wordjs` | |
   | `POSTGRES_DB` | `wordjs` | |
   | `POSTGRES_PASSWORD` | El primer secreto | Marcado |

5. En **Automatic start** (arranque automático), deja **Start** (arrancar) en **Together with the node** (junto con el nodo) y **Order** (orden) en `0`, y escribe `10` en **Then wait** (después esperar). Cuando arranca el nodo, la
   base de datos va primero, y la web la tiene lista diez segundos después.
6. Deja marcados **Start again if it ends by itself** (arrancarlo otra vez si termina solo) y **Start it now** (arrancarlo ahora). Pulsa **Create** (crear).

![El segundo paso tiene lo que pide la imagen: ya está marcado un volumen para la carpeta de los datos](../img/18-new.png)

Se abre la página del contenedor. Al elegir **Network shop** se quitó NAT, así que este contenedor tampoco sale a Internet. No lo necesita.

Cómo saber que salió bien: el estado es **Running** (en marcha), y la última línea de **Output** (salida) dice que está lista para recibir conexiones, así que espera a la web:

```text
LOG:  database system is ready to accept connections
```

Un secreto no se vuelve a mostrar a nadie: en esta página solo dice **Secret**.

### 3. La web

Pulsa otra vez **New container…**, con la imagen `registry.example.com/wordjs:2.12.0`. En el segundo paso:

| Campo | Escribe |
|---|---|
| **Name** | `web` |
| **Processor** (procesador) y **Memory** (memoria) | `2` núcleos y `1024` MiB |
| **Published ports** (puertos publicados) | Propone de `3000` a `3000`. Cambia **This node** (este nodo) a **Everybody** (todos) |
| **Add card** (añadir tarjeta), y en ella **Connection** y **Address** | **Network shop** y `198.51.100.10` |
| **Keep /app/backend/data in a volume** y **Keep /app/backend/uploads in a volume** | Déjalos marcados |
| **Order** | `1`, después de la base de datos |

Y estas variables:

| Variable | Valor | **Secret** |
|---|---|---|
| `WORDJS_PRESEED_CONFIG` | `1` | |
| `WORDJS_SITE_URL` | `http://192.0.2.10:3000` | |
| `WORDJS_DB_DRIVER` | `postgres` | |
| `WORDJS_DB_HOST` | `198.51.100.20` | |
| `WORDJS_DB_PORT` | `5432` | |
| `WORDJS_DB_NAME` | `wordjs` | |
| `WORDJS_DB_USER` | `wordjs` | |
| `WORDJS_DB_PASSWORD` | El primer secreto | Marcado |
| `WORDJS_JWT_SECRET` | El segundo secreto | Marcado |

Repásalas antes de pulsar **Create**. WordJS las lee la primera vez que arranca y las guarda en su volumen. Cambiar después una de estas
variables no cambia la web.

![La página de la web dice cuánto usa, sus dos tarjetas y sus volúmenes, y no muestra sus secretos](../img/18-web.png)

> **Cuidado.** **Everybody** significa cualquiera que llegue al nodo por ese puerto, sin cifrado. Está bien para probar esto en tu propia red. Antes
> de que la gente lo use desde fuera, pon delante un servidor web con un certificado.

### 4. La regla

La web todavía no llega a su base de datos. Es lo correcto: en una red de Oxhive nadie llega a nadie hasta que lo dice una regla.

Abre **Output** en `web`. Lo intenta durante diez segundos, dice por qué no pudo, termina, y vuelve a arrancar solo porque marcaste
**Start again if it ends by itself**. Entre otras líneas ves estas, que vuelven una y otra vez. Dicen que no pudo arrancar porque la conexión no llegó a tiempo:

```text
🔌 Postgres: Connecting to 198.51.100.20:5432/wordjs...
❌ Monolith failed to start: Error: Connection terminated due to connection timeout
```

No hay nada roto, ni nada que reparar en `web`. Lo que falta es la regla:

1. En **Networks**, pulsa **New group…** (grupo nuevo). **Name**: `web`, y marca el contenedor `web`. **Continue**, y **Apply**.
2. Otro grupo, `db`, con el contenedor `db`.
3. Pulsa **New rule…** (regla nueva). **Who** (quién): `web`. **May reach** (puede llegar a): `db`. **On** (en): `tcp/5432`. **Continue**, y **Apply**.

Para saber que salió bien sin esperar a la web, usa **Why does this not arrive?** (¿por qué no llega esto?) en la misma página. De `web` a `db` en `tcp/5432`, y pulsa **Check** (comprobar). Después
pregunta por `tcp/22`, que no permite ninguna regla, y compara. La primera dice **Not stopped by Oxhive** (Oxhive no lo para), y su paso **Arriving** (al llegar) nombra tu regla. La segunda dice **It does not arrive** (no llega),
y se para en ese mismo paso: `No rule allows it and inbound traffic is denied by default.` (Ninguna regla lo permite y el tráfico de entrada se niega por defecto.)

No tienes que arrancar `web` otra vez: la próxima vez que lo intenta, llega a su base de datos, prepara sus tablas y sigue. En nuestra prueba estaba
lista unos segundos después de la regla. Si antes hubiera fallado muchas veces, la espera entre dos intentos es más larga, hasta cinco minutos. **Restart** (reiniciar)
en `web` te ahorra esa espera.

Ahora abre `http://192.0.2.10:3000` en tu navegador.

### 5. Entra en la web

WordJS creó un primer usuario, `admin`, y escribió su contraseña en su volumen. Léela desde dentro:

1. En la página de `web`, abre **Terminal**. Estás dentro del contenedor.
2. Escribe esto, y copia lo que responde:

   ```sh
   cat /app/backend/data/initial-admin-password
   ```

   La respuesta es una línea, como `made-up-for-this-page`. La tuya es otra, larga y sin significado.
3. Abre `http://192.0.2.10:3000/admin`, entra con `admin` y esa contraseña, y cámbiala.
4. La antigua ya no sirve para nada. Quita su archivo, en el mismo terminal:

   ```sh
   rm /app/backend/data/initial-admin-password
   ```

Publica algo, con el título "Antes de la copia". Lo buscaremos después.

### 6. Una copia de seguridad

En la página de `db`, en **Backups** (copias de seguridad), pulsa **Back up now** (hacer una copia ahora). Haz lo mismo con `web`.

La copia de seguridad tiene los ajustes, el disco y los volúmenes del contenedor, todo de un mismo instante, mientras él sigue en marcha. Cuando termina se vuelve a
leer, y la lista dice **Verified** (verificada).

Guarda lo que está escrito, no el espacio vacío. En nuestra prueba, `web` tenía 12 GiB entre su disco y sus dos volúmenes. Su primera copia ocupó 555 MB, y estaba
verificada dos segundos después de su instante.

Publica otra cosa, "Después de la copia". No está en ninguna copia de seguridad.

> **Conviene saber.** Las dos copias son de dos instantes, un poco separados. Lo que la web escribió en la base de datos entre ellos solo está en una. Con un
> visitante no importa. Con muchos, apaga `web`, haz una copia de los dos, y arráncalo.

Hacerlo a mano sirve para aprender. Para cada día, activa las automáticas: son para todas las máquinas y los contenedores del nodo.
[Copias de seguridad](30-backups.md) cuenta cómo, y por qué deberían estar en otra unidad.

### 7. La pérdida

Ahora pierdes la base de datos, con su volumen.

1. En la página de `db`, pulsa **Shut down** (apagar). En su menú, elige **Delete…** (borrar) y escribe su nombre. El diálogo dice que su volumen se queda.
2. En **Images** (imágenes), abre **Container images** (imágenes de contenedor). Debajo, en **Volumes** (volúmenes), `db-data` ya no es de nadie. Pulsa **Delete…** y escribe su nombre.

Lo que se escribió estaba en ese volumen. La web no tiene de dónde leerlo. Sigue en marcha, pero `http://192.0.2.10:3000/readyz`, donde WordJS dice cómo está,
responde que no está lista:

```text
{"status":"not_ready","checks":{"installed":true,"booted":true,"db":"timeout"},"error":"Readiness check timed out."}
```

### 8. El camino de vuelta

![Los ajustes, el disco y el volumen vuelven de la copia. Lo posterior se pierde, y el secreto y el grupo se vuelven a poner a mano](img/18-restored.svg)

1. En **Backups**, busca la de `db` y, en su menú, elige **Restore…** (restaurar). El diálogo dice que se crea un contenedor nuevo y que no se cambia ninguno de los que
   hay. Pulsa **Restore**.
2. Abre el nuevo `db`. Está parado, y la página dice **Write again the value of POSTGRES_PASSWORD: a backup does not keep secrets** (vuelve a escribir el valor de POSTGRES_PASSWORD: una copia de seguridad no guarda secretos).
3. En **Settings…** (ajustes), vuelve a escribir el primer secreto en esa variable, y **Save** (guardar). Lo demás está como estaba, también que arranca junto con el nodo. Si
   el original siguiera ahí, el nuevo sería otro a su lado, con otro nombre, y **Start** sería **By hand** (a mano).
4. Abre **Networks**. Dice que `db` se restauró y no está en los grupos donde estaba. Pulsa **Put it back…** (devolverlo), y **Apply**. Ninguna regla deja entrar
   a nadie sin que alguien lo decida, y un contenedor restaurado no es una excepción.
5. Pulsa **Start** en el nuevo `db`.

![La base de datos restaurada está parada, y su página dice qué secreto falta](../img/18-restored.png)

Su nombre, su dirección y su volumen son los que tenía, porque estaban libres. La regla no cambió: habla de grupos.

`web` vuelve a llegar solo a su base de datos, y `/readyz` dice `"status":"ready"`.

Cómo saber que salió bien: "Antes de la copia" está en la web, y "Después de la copia" no. Eso es una copia de seguridad: el camino de vuelta a un
instante. Cada cuánto las haces decide cuánto pierdes. [Un plan de copias de seguridad](35-a-plan-of-backups.md) ayuda a elegir.

<details>
<summary>El mismo caso con órdenes</summary>

Todo lo anterior lo puede hacer un programa. [Automatizar](72-automation.md) explica los tokens y las tareas. Esta es la parte de los
contenedores, con la dirección del nodo en `OXHIVE` y un token en `TOKEN`:

```sh
# Asks the node for something. What takes time answers with the number of a task.
ox() { curl -sS -X "$1" "$OXHIVE/api$2" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' ${3:+-d "$3"}; }

ox POST /containers/images '{"reference": "postgres:16"}'
ox POST /containers/volumes '{"name": "db-data", "size_gib": 8}'
```

Cuando ha terminado la tarea de la imagen, el contenedor se crea con su `digest`, que da `GET /containers/images`:

```json
{
  "image": "sha256:…",
  "settings": {
    "name": "db", "cpu": 100, "memory_mib": 512, "disk_gib": 4,
    "mounts": [{ "volume": "db-data", "path": "/var/lib/postgresql/data" }],
    "networks": [{ "mode": "named", "network": "shop", "address": "198.51.100.20" }],
    "env": [
      { "name": "POSTGRES_USER", "value": "wordjs" },
      { "name": "POSTGRES_DB", "value": "wordjs" },
      { "name": "POSTGRES_PASSWORD", "value": "…", "secret": true }
    ],
    "autostart": { "order": 0, "delay_secs": 10 },
    "restart": true
  }
}
```

Eso va a `POST /containers`. Después, con su número: `POST /containers/ID/power/start`, `POST /containers/ID/backups`, y para restaurar,
`POST /backups/BACKUP/restore` con `{}`.

</details>

## Todo lo que tiene un contenedor

### Cuánto puede usar

- **Processor**, en núcleos, con un decimal: 0.5 es medio núcleo. Es un límite, no una reserva.
- **Memory**. Si sus programas piden más, el sistema termina uno de ellos, y normalmente el contenedor con él. No hay swap. Lo que muestra `free` dentro es la
  memoria del nodo, no este límite. Lo que escribe también espera en esta memoria hasta que lo tiene la unidad. Cuando está esperando más o menos una quinta parte
  de ella, el programa que escribe espera también a la unidad. No se termina por eso: con poca memoria, escribir mucho tarda más.
- **Disk** (disco). Solo crece. Toma de la unidad lo que se escribe en él, no todo su tamaño.

- **Processes** (procesos), contando sus hilos: 2048 como mucho, si no lo cambias en **Settings…**. Detiene a un programa que hace copias de sí mismo sin fin.
  La página del contenedor dice cuántos hay ahora.

- **Open connections of each card, at most** (conexiones abiertas de cada tarjeta, como mucho): la octava parte de las que el nodo puede seguir, 32768 en casi todos, si no
  lo cambias. Cuando llega ahí, las que están abiertas siguen y no empiezan otras nuevas. La página dice cuántas se rechazaron, y hay una alerta.
- **Protocols** (protocolos): **TCP, UDP and ping**, que es lo que usa casi cualquier programa. Elige **Any, and programs of 32 bits** (cualquiera, y programas de
  32 bits) si alguno necesita SCTP, o es de 32 bits y no arranca. Cuantos menos pueda usar, menos parte del nodo queda a su alcance. Un contenedor de antes de que se pudiera elegir tiene **Any**.

  Estos dos solo los ve quien puede cambiar todos los contenedores del nodo.

**Una imagen para programas de 32 bits.** En un nodo con procesador de Intel o AMD, el diálogo que descarga una imagen tiene **Platform** (plataforma). Deja la primera, la del nodo. Elige **linux/386** solo
si un programa existe para 32 bits y nada más. Va tan rápido como los otros. Su contenedor recibe **Any, and programs of 32 bits** él solo, y el diálogo dice qué abre eso. La misma imagen para dos plataformas son dos imágenes, y pueden estar las dos.

**Una imagen para ARM.** **Platform** tiene además **linux/arm64**, **linux/arm/v7** y **linux/arm/v6**. En un nodo con procesador de Intel o AMD sus programas se traducen uno a uno: lo que hace su
procesador va unas 10 veces más lento, y su disco y su red no. Sirve para probar una imagen, no para trabajar con ella cada día. Si hay una para tu nodo, deja la primera plataforma.
Cuando al nodo le falta algo, el diálogo dice qué. [Qué abre, que es nada, y lo rápida que es](../../CONTAINERS.md#images-for-arm), en inglés.

El procesador, la memoria y los límites de procesos y de conexiones cambian al momento, en marcha. Para lo demás, la página dice **Some changes wait until it starts again** (algunos cambios esperan a que vuelva a arrancar).

### Su orden y sus variables

**Command** (orden) sustituye a lo que ejecuta la imagen. Déjalo vacío si la página de la imagen no dice otra cosa. Las palabras con espacios van entre comillas. No es una
línea de un terminal: ahí `|`, `>` y `$NAME` no significan nada.

**Variables** son los ajustes que lee el programa cuando arranca. Con **Secret**, el valor se escribe una vez y no se vuelve a mostrar: ni en la página, ni a
otros administradores, ni en los registros, ni en las copias de seguridad. Quien entra en el terminal del contenedor puede leerlo, porque su programa puede.

### Volúmenes

Un volumen es un disco aparte, con un tamaño propio. Cuando creas un contenedor, la página ofrece uno para cada carpeta que la imagen declara como datos.
Los demás se crean en **Images**, **Container images**, **New volume…** (volumen nuevo), y se ponen en un contenedor en sus ajustes, con **Use a volume** (usar un volumen).

- Un volumen es de un solo contenedor a la vez. Dos que necesitan los mismos archivos los comparten a través de uno de ellos, o con una máquina que
  los sirva.
- **Read only** (solo lectura) deja que el contenedor lo lea y no escriba en él.
- Un volumen nuevo está vacío, y toma el dueño y los permisos de la carpeta donde se pone. Lo que tenía la imagen en esa carpeta queda oculto detrás, no se copia.
- Puede crecer, también con su contenedor en marcha: en **Container images**, elige **Grow…** (ampliar) en el menú del volumen y escribe su **New size** (tamaño nuevo). Lo que hay en él
  se queda, y no se copia nada. Nunca encoge.
- Para reutilizar uno, quítalo antes de su contenedor, o borra el contenedor.

**Used** (usado) dice lo que hay dentro, medido cada diez segundos mientras su contenedor está en marcha. Con el contenedor parado dice **Not known** (no se sabe). **Stored** (guardado) es lo que ocupa en
la unidad del nodo, que puede ser más: lo que se borra dentro no siempre se devuelve enseguida.

![Los volúmenes están debajo de las imágenes, cada uno con su contenedor y su tamaño](../img/18-images.png)

Si el nodo se apaga mientras crece un volumen, se abre como antes, con todo lo que había en él. Tiene el tamaño antiguo o, si ya estaba hecha la mayor parte del trabajo, el
nuevo. No se amplía mientras se hace una copia de seguridad de su contenedor. Crear y ampliar volúmenes es para administradores de todo el nodo. En su menú, **Tags…** (etiquetas) pone un volumen en un
proyecto, y su tamaño cuenta ahí.

No hay manera de dar a un contenedor una carpeta del nodo. Es a propósito: un contenedor que escribe en las carpetas del nodo puede hacerse con el nodo.

### Redes

Un contenedor tiene hasta cuatro tarjetas: como mucho una con NAT, y una en cada red.

- **NAT, reaches out from the address of the node** (NAT, sale desde la dirección del nodo) solo sale por IPv4. En **Published ports**, cada línea tiene el puerto del nodo, el
  del contenedor, **TCP** o **UDP**, y quién llega a él: **This node** o **Everybody**. Como mucho 64.
- **Network …** (red …) le da una dirección en esa red. Si la red reparte direcciones, deja **Address** vacío. Si no, escribe una que esté libre. Sus reglas están en [El cortafuegos](43-firewall.md).
- Sin tarjetas, no está conectado.

Desde dentro no puede cambiar su propia dirección ni su tarjeta.

### Cuándo arranca y cuándo termina

- **Automatic start**, como en una máquina. Con **Start** en **Together with the node**, arranca cuando arranca el nodo. El que tiene el **Order** más bajo va primero, y el siguiente
  empieza cuando ese ha arrancado y han pasado los segundos de **Then wait**. El orden es solo entre contenedores: no esperan a las máquinas.
  Con **By hand**, te espera a ti.
- **Start again if it ends by itself** es para aplicaciones. La primera espera es de un segundo, y crecen hasta cinco minutos si se cae una y otra vez.
  Cuando dura diez minutos, la cuenta empieza de nuevo.
- **Shut down** le pide que termine y espera 30 segundos. **Force stop…** (forzar la parada) lo termina al momento, y se pierde lo que no estaba guardado.
- **Leave it stopped** (dejarlo parado) aparece cuando no deja de caerse: no se arranca otra vez hasta que lo hagas tú.
- **Restart** lo apaga y lo arranca.

Si la unidad del nodo está casi llena, con menos de 1 GiB, los contenedores en marcha se detienen a esperar: **Waiting for space** (esperando espacio). Siguen solos cuando hay sitio. Eso es mejor que
una base de datos que escribe algo a medias.

### Ver dentro

- **Output** es lo que escribe su programa. Se conservan los últimos 8 a 16 MiB. En una aplicación, es el primer lugar donde mirar.
- **Terminal** abre una línea de órdenes dentro, como su administrador, sin contraseña. Si se corta tu conexión, sigue por donde iba cuando vuelves antes de
  90 segundos. Algunas imágenes no tienen línea de órdenes, y entonces no se puede abrir. Sin ratón, `Ctrl` y `Alt` a la vez salen de ella.
- **Use** (uso) dibuja su procesador, su memoria, sus unidades y su red, como con una máquina.

### Instantáneas, copias y copias de seguridad

| | Qué tiene | Qué no tiene | Para qué |
|---|---|---|---|
| **Snapshots** (instantáneas), **Take…** (hacer una) | El disco del contenedor | Sus volúmenes | Antes de cambiar algo en un sistema. Vuelve con el contenedor parado |
| **Copy…** (copiar) | El disco, como está ahora | Los volúmenes, los puertos publicados y la dirección fija, que solo puede tener uno | Un segundo contenedor para probar algo |
| **Copia de seguridad** | Los ajustes, el disco y los volúmenes | Los valores de sus secretos, su lugar en los grupos del cortafuegos | El camino de vuelta de una pérdida |

Una instantánea no toca los volúmenes a propósito: volver al programa de ayer no debe llevarse los pedidos de hoy. Tampoco es una
copia de seguridad: está en la misma unidad.

Una copia de seguridad siempre restaura un contenedor nuevo. Si el antiguo sigue ahí, el nuevo recibe otro nombre, y sus volúmenes también, y no se pierde ninguno. Sus puertos publicados solo vienen si
están libres, y no arranca con el nodo. Así puedes mirar dentro de una copia sin quitar lo que funciona. Dale otra dirección, o ninguna red,
antes de arrancarlo junto al original.

No hay para contenedores: instantáneas programadas, una regla de copias de seguridad para uno de ellos, las pruebas automáticas de las copias, ni la búsqueda en ellas de señales de un
ataque.

### Quién puede hacer qué

Una persona tiene sobre un contenedor los mismos permisos que sobre una máquina, y se le dan en la misma lista: [Personas y roles](50-people-and-roles.md). Dos
cosas cambian:

- El terminal es un permiso aparte. El de una máquina pregunta quién eres, y el de un contenedor no.
- Para usar NAT y puertos publicados hace falta un rol que pueda usar todas las redes.

Un contenedor admite **Tags**, como una máquina, al crearlo o en **Settings…**. Una etiqueta da acceso a él cuando un administrador la acepta, y si la etiqueta es un
[proyecto](51-projects.md), el contenedor cuenta en sus límites. Sus volúmenes tienen etiquetas propias, y cada uno cuenta como disco donde se acepta, encendido o apagado.
Crear un contenedor dentro de un proyecto sigue siendo para quien puede crear en todo el nodo.

Las instantáneas de un contenedor no cuentan en el disco del proyecto, y cada una es una copia entera de su disco. Por eso un proyecto también dice cuántas guarda cada
contenedor: 8, si nadie escribe otro número.

### Quién te avisa

Si los avisos se envían a alguien ([Cada día](70-every-day.md)), se le dice cuándo un contenedor termina con un error y nada lo vuelve a arrancar, cuándo
uno no se mantiene en pie, cuándo su disco o uno de sus volúmenes está casi lleno y, con las copias automáticas activadas, cuándo uno no tiene ninguna copia de seguridad reciente.
Uno que terminó bien, porque su trabajo estaba hecho, no es un aviso.

## Qué puede ir mal

| Lo que dice | Qué significa | Qué hacer |
|---|---|---|
| **Turn on**: "it did not start, so it was put back as it was. It said: …" (no arrancó, así que se ha dejado como estaba) | El servicio no pudo arrancar, y al final está el motivo. El nodo está como antes | Corrige eso, y púlsalo otra vez |
| **Containers cannot run on this node yet** (todavía no pueden funcionar contenedores en este nodo) | Falta algo en el nodo, y dice qué | Haz lo que dice. `/usr/lib/oxhive/oxhive-box check` dice lo mismo |
| `… has no image called …` (no tiene ninguna imagen llamada) | El nombre o la versión están mal escritos, o se retiró | Mira la página de la imagen en su registro |
| `… does not let us download …. If it is private, give a user and a password` (no nos deja descargarla; si es privada, da un usuario y una contraseña) | Muchos registros dicen esto también cuando la imagen no existe | Comprueba el nombre. Si es privada, abre **It needs a user** (necesita un usuario) |
| `… says that this node has downloaded too much` (dice que este nodo ha descargado demasiado) | El registro limita a quien no tiene usuario | Espera, o usa un usuario de ese registro |
| `… has no version for the processor of this node` (no tiene versión para el procesador de este nodo) | La imagen es para otro tipo de procesador | Busca una para el tuyo. Si es para `linux/386`, elígela en **Platform** |
| `Cannot find the server …` (no se encuentra el servidor) | El nombre del registro está mal, o el nodo no sale | Comprueba los servidores de nombres y la salida del nodo |
| `… does not use encryption` (no usa cifrado) | El registro no tiene HTTPS | Ponle un certificado. La manera de evitarlo es para quien administra el nodo |
| `Port 3000 of the node is published by the container web` (el puerto 3000 del nodo lo publica el contenedor web) | Un puerto del nodo es para uno solo | Elige otro en la primera casilla. El del contenedor se queda |
| `The volume db-data is of the container db` (el volumen db-data es del contenedor db) | Un volumen es de uno solo a la vez | Quítaselo antes a ese |
| `The secret … has no value: a backup does not keep it` (el secreto … no tiene valor: una copia de seguridad no lo guarda) | El contenedor está restaurado | Escríbelo otra vez en **Settings…** |
| `The container could not start: …` (el contenedor no pudo arrancar) | No se pudo ejecutar el programa. Dice por qué: muchas veces, una orden que no está en la imagen | Vacía **Command**, y prueba otra vez |
| **It ran out of memory: it may use …** (se quedó sin memoria: puede usar …) | Pidió más que su límite | Dale más. Si pide cada vez más, el programa tiene un fallo |
| **It ended by itself with code …** (terminó solo con el código …) | Su programa terminó con un error | Lee el final de **Output** |
| `There is not enough room on the node` (no hay bastante sitio en el nodo) | La unidad se quedaría con menos de 1 GiB | Borra imágenes y volúmenes que no usa nadie, o copias de seguridad antiguas |
| `The certificate of … is signed by somebody that this node does not know` (el certificado está firmado por alguien que este nodo no conoce) | Habitual con un registro propio | Pon en el nodo el certificado de quien lo firmó, como dice el mensaje |
| `198.51.100.20 on the network shop is the address of db …, which is running` (es la dirección de db, que está en marcha) | Escribiste la dirección de otro | Elige otra dirección, o para antes ese |
| `The container cannot use the network shop: Duplicate IP: …` (el contenedor no puede usar la red shop: IP duplicada) | Tenía escrita esa dirección, y ahora la tiene otro que está en marcha, normalmente el original de uno restaurado | Cambia la dirección en **Settings…**, o quita la red |
| `A disk can only grow` (un disco solo puede crecer) | Se le dio menos de lo que tiene | Crea un contenedor nuevo, con los mismos volúmenes |
| `A volume can only grow, and db-data already has 8 GiB` (un volumen solo puede crecer, y db-data ya tiene 8 GiB) | El tamaño nuevo no es mayor | Escribe uno mayor. Para uno menor, crea otro volumen y copia los archivos |
| `The volume is being backed up: wait until it ends` (se está haciendo una copia de seguridad del volumen: espera a que termine) | No puede crecer en medio de una copia de seguridad. Con el contenedor parado dice `The container is …` (el contenedor está …) | Prueba otra vez cuando termine la copia |

Cuatro fallos sin mensaje:

- **Está en marcha y no responde desde fuera.** Mira el puerto: con **This node**, solo llega a él el propio nodo. Después mira si el programa escucha en el puerto que
  escribiste.
- **No llega a otro contenedor.** Con NAT no se ven entre sí. En una red, usa **Why does this not arrive?**, que dice en qué paso se para, y qué regla lo deja pasar o que no lo hace ninguna.
- **Se restauró, y nadie llega a él.** Está fuera de sus grupos. **Networks** ofrece devolverlo. Con una copia de seguridad anterior a ese ofrecimiento, o si el original
  sigue ahí, hazlo a mano en el menú del grupo, con **Edit…** (editar).
- **NAT no lleva a ningún sitio.** Docker o `ufw` en el mismo nodo descartan lo que se reenvía, también lo de estos contenedores. Deja el nodo solo para Oxhive.

## Pruébalo

**1.** Borras por error el contenedor `web`, y no sus volúmenes. ¿Qué se pierde de esto: las fotografías, lo que se escribió, la
contraseña de `admin` que cambiaste?

<details>
<summary>Respuesta</summary>

Nada. Las fotografías están en `web-uploads`, y lo que se escribió, con sus usuarios, está en la base de datos. Crea otro contenedor con la misma imagen. En el segundo paso, quita
las marcas de **Keep … in a volume**, porque esos volúmenes ya existen, y créalo sin arrancarlo. Después, en **Settings…**, usa `web-data` y `web-uploads` en las mismas carpetas, escribe los
secretos, ponlo en su grupo, y arráncalo.

</details>

**2.** Quieres ver lo que tenía ayer la base de datos, sin parar la de hoy. ¿Cómo?

<details>
<summary>Respuesta</summary>

Restaura la copia de seguridad de ayer. El original está ahí, así que el nuevo se llama `db-restored` y un número. Escribe su secreto y quítale la red
en **Settings…**, porque su dirección es la del original. Arráncalo, y mira con su **Terminal**. Después bórralo, y borra su volumen en **Container images**.

</details>

**3.** Un contenedor tiene **Start again if it ends by itself**, y su programa termina en cuanto arranca. ¿Qué ves, y qué pulsas?

<details>
<summary>Respuesta</summary>

Arranca y se cae, cada vez después de una espera más larga, y la página dice que se volverá a arrancar. Lee su **Output**. Si no quieres más intentos mientras tanto,
pulsa **Leave it stopped** en su menú.

</details>

## Todos los ajustes

| Ajuste | Valores | Cuándo cambia | Dónde |
|---|---|---|---|
| **Name** | Hasta 63 letras, cifras, puntos y guiones. Uno de cada en un nodo | En el próximo arranque, dentro | [Cómo](#2-la-base-de-datos) |
| **Tags** | Hasta 16 | Al momento | [Quién puede hacer qué](#quién-puede-hacer-qué) |
| **Processor** | De 0.1 a 256 núcleos | Al momento | [Cuánto puede usar](#cuánto-puede-usar) |
| **Memory** | De 16 MiB a 1 TiB | Al momento | [Cuánto puede usar](#cuánto-puede-usar) |
| **Disk** | De 1 a 16384 GiB, solo más | En el próximo arranque | [Cuánto puede usar](#cuánto-puede-usar) |
| **Processes** | De 16 a 32768, con sus hilos. 2048 si no se dice | Al momento | [Cuánto puede usar](#cuánto-puede-usar) |
| **Open connections of each card, at most** | De 100 a 4000000. La octava parte de las que el nodo puede seguir si no se dice | Al momento | [Cuánto puede usar](#cuánto-puede-usar) |
| **Protocols** | **TCP, UDP and ping** o **Any, and programs of 32 bits** | En el próximo arranque | [Cuánto puede usar](#cuánto-puede-usar) |
| **Command**, en aplicaciones | Vacío: lo que dice la imagen | En el próximo arranque | [Su orden](#su-orden-y-sus-variables) |
| **Variables**, **Secret** | Hasta 256, 96 KiB en total | En el próximo arranque | [Su orden](#su-orden-y-sus-variables) |
| **Volumes**, **Read only** | Hasta 16, fuera de `/proc`, `/sys` y `/dev` | En el próximo arranque | [Volúmenes](#volúmenes) |
| Tamaño de un volumen | De 1 a 16384 GiB, solo más. **Grow…**, en **Container images** | Al momento | [Volúmenes](#volúmenes) |
| **Connection**, **Address** | Hasta 4 tarjetas: una con NAT, una en cada red | En el próximo arranque | [Redes](#redes) |
| **Published ports** | Hasta 64, para **This node** o **Everybody** | En el próximo arranque | [Redes](#redes) |
| **Start** | **By hand** o **Together with the node** | En el próximo arranque del nodo | [Cuándo arranca](#cuándo-arranca-y-cuándo-termina) |
| **Order**, **Then wait** | De 0 a 9999, antes el más bajo. De 0 a 3600 segundos | En el próximo arranque del nodo | [Cuándo arranca](#cuándo-arranca-y-cuándo-termina) |
| **Start again if it ends by itself**, en aplicaciones | Sí o no | Al momento | [Cuándo arranca](#cuándo-arranca-y-cuándo-termina) |

## Para saber más

- [Contenedores](../../CONTAINERS.md): cómo están hechos, qué los mantiene separados del nodo, y sus límites conocidos. En inglés, como la siguiente.
- [La API](../../API.md), para todas las órdenes sobre contenedores.
- Capítulo siguiente: [Un contenedor o una máquina](19-container-or-machine.md).
