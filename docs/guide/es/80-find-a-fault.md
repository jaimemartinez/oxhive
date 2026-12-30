<!-- made from 0a6f35c2, text 43a552fcb7a5 -->
# Encontrar un fallo

[English](../80-find-a-fault.md)

Al final de este capítulo podrás partir de lo que alguien te cuenta ("la web está caída", "va lento",
"no puedo entrar"), llegar a la causa sin adivinar, y saber qué se puede tocar por el camino y qué no.
Necesitas saber qué son un nodo, una máquina, una ubicación y una copia de seguridad ([las ideas](00-ideas.md)). Las partes sobre varios
nodos piden [varios nodos](60-several-nodes.md) y [alta disponibilidad](62-high-availability.md).

Si hay algo roto ahora mismo, ve a [Empieza aquí](#empieza-aquí) y deja el resto para un día tranquilo.

Para este capítulo se probó Oxhive en un nodo de pruebas. Lo que no se probó allí lo dice al principio de su parte. Se leyó en el programa y en sus [páginas técnicas](../../) (en inglés).

## La idea: encuentra antes la capa

Entre una persona y los datos de una máquina hay varias capas. Cada una se apoya en la de debajo, y un fallo
en una de ellas se ve en todas las de encima. La mayor parte del tiempo que se pierde con un fallo se va en reparar una capa que estaba bien.

![Seis capas desde ti hasta el nodo, con una flecha que sube: un fallo de abajo se ve en todas las de encima](img/80-layers.svg)

Dos hechos sobre Oxhive evitan muchos errores:

- Las máquinas no necesitan a Oxhive para seguir en marcha. La página, los avisos y las copias de seguridad los hacen programas
  separados, los *servicios*. Si se paran todos, las máquinas que estaban encendidas siguen encendidas. Así que "la página no se abre" y
  "las máquinas están caídas" son dos fallos distintos hasta que has comprobado los dos. Hay una excepción, y la elegiste tú: a una máquina
  [protegida por la alta disponibilidad](62-high-availability.md) se la termina cuando nadie puede decir ya que es la única copia.
- No saberlo no es lo mismo que estar roto. Cuando Oxhive no puede ver algo, lo dice: *Not reachable* (no se llega a ella), *Not
  known* (no se sabe), *There is no news of it* (no hay noticias). Una máquina en un nodo que no responde puede estar funcionando perfectamente. No arranques una copia suya
  en otro sitio hasta que estés seguro de que está apagada: dos copias que escriben en el mismo disco lo destruyen.

### Cinco preguntas, siempre en el mismo orden

1. ¿Qué es exactamente lo que no funciona, y para quién? "La web está caída" puede ser la web, el nombre, la red de una oficina o
   un navegador. Pruébalo tú, desde otro sitio si puedes.
2. ¿Qué dice ya Oxhive? La primera página pone arriba lo que va mal, con su motivo y un botón que suele ser la
   cura. Lee la frase entera. Muchos fallos terminan aquí.
3. ¿Qué sigue funcionando? Otra máquina del mismo nodo, de la misma ubicación, de la misma red. Si la vecina funciona, la
   capa que comparten seguramente está bien.
4. ¿Qué cambió, y cuándo? **Tasks** (tareas) tiene las últimas 200 cosas que se hicieron en cada nodo, y **Audit** (auditoría), en **Users** (usuarios), quién hizo qué antes de eso. Las
   gráficas de la máquina muestran el minuto en que empezó.
5. ¿Qué única cosa distinguiría dos causas? Haz eso, mira, y solo entonces lo siguiente. Si cambias
   tres cosas y funciona, no sabes qué iba mal, y volverá.

Apunta la hora y lo que haces. A las tres de la mañana no se acuerda nadie, y en el siguiente fallo vale más que cualquier manual.

### Lo que no hay que hacer mientras tanto

| Tentación | Por qué no |
|---|---|
| **Force stop** (forzar la parada) de una máquina en pausa porque su ubicación está llena | Está en pausa para que no se pierda nada. Lo que su sistema todavía no había escrito se va con una parada forzada. Haz sitio y reanúdala. Solo si su unidad devolvió un error hay que pararla así |
| Borrar copias de seguridad o instantáneas viejas para hacer sitio | Puede ser lo que necesites dentro de una hora. Mueve algo, o añade espacio |
| Reiniciar el nodo "a ver" | Borra las huellas, y convierte una máquina que falla en todas paradas |
| Arrancar la máquina desde su copia en otro nodo mientras el primero no responde | Puede seguir en marcha. Mira [Alta disponibilidad](62-high-availability.md) |
| `systemctl kill oxhive` | Llega a todos los procesos, también a las máquinas. Para reiniciar los servicios usa `systemctl restart oxhive`: las máquinas siguen encendidas. Las protegidas por la alta disponibilidad terminan solo si tarda más de unos 15 segundos en volver |
| Borrar archivos de la carpeta de datos | Oxhive limpia solo lo que sobra. Un archivo que parece perdido puede ser la única copia de un disco |

## Empieza aquí

![Cuatro preguntas, sobre la página, la entrada, la primera página y la máquina, que llevan a las partes de este capítulo](img/80-start.svg)

| Lo que ves | Ve a |
|---|---|
| La página no se abre, o dice *No connection to Oxhive* (sin conexión con Oxhive) | [1. La página no se abre](#1-la-página-no-se-abre) |
| Se abre, pero no te deja entrar | [2. No puedo entrar](#2-no-puedo-entrar) |
| Una máquina está apagada, o no arranca | [3. La máquina está apagada](#3-la-máquina-está-apagada-o-no-arranca) |
| Una máquina está en pausa y no la pausaste tú | [4. La máquina está en pausa](#4-la-máquina-se-ha-pausado-sola) |
| Está encendida, pero la pantalla no muestra ningún sistema | [5. Está encendida y su sistema no arranca](#5-está-encendida-y-su-sistema-no-arranca) |
| Está encendida, y nadie llega a ella | [6. Nadie llega a la máquina](#6-nadie-llega-a-la-máquina) |
| Está encendida, y va lenta | [7. Va lenta](#7-va-lenta) |
| Una ubicación está llena, o no disponible | [8. Almacenamiento](#8-almacenamiento) |
| Una copia de seguridad falló, o no hay ninguna | [9. Copias de seguridad](#9-copias-de-seguridad) |
| Una máquina no se mueve a otro nodo | [10. Un movimiento que no sale](#10-un-movimiento-que-no-sale) |
| Un nodo no responde, o el clúster no tiene mayoría | [11. Nodos y clúster](#11-nodos-y-clúster) |
| Algo dice que un servicio no funciona | [12. Un servicio que falla](#12-un-servicio-que-falla) |

![La primera página, con un problema arriba, su motivo y un botón](../img/80-problem.png)

### Dónde mirar

| Dónde | Qué cuenta | Cuánto se guarda |
|---|---|---|
| Primera página | Lo que va mal ahora, lo peor primero | Ahora |
| Página de la máquina | Por qué está apagada o en pausa, cuándo estuvo encendida por última vez, su última copia de seguridad | El motivo, mientras su último arranque o parada esté entre las últimas 200 acciones |
| **Tasks** (Alt+A) | Cada cosa que se hizo, si falló y con qué palabras | Las últimas 200 de cada nodo |
| **Audit**, en **Users** | Quién hizo qué, también hace mucho | Mira [el registro de auditoría](54-audit.md) |
| **Use** (uso) de una máquina o de un nodo | Procesador, memoria, disco y red: la media y el máximo | Un año |
| **Nodes** (nodos), **Services** (servicios) | Si funciona cada servicio, cuántas veces se reinició y cómo terminó la última vez | Ahora |
| **Nodes**, **Logs** (registros) | Lo que dijeron cada servicio, cada máquina y el sistema, junto y por horas | 10 MiB por cada servicio, y 3 copias anteriores |
| **Alerts** (avisos) | Qué empezó, cuándo, y qué no vigila nadie | Mientras dura |

En **Logs**, elige primero la máquina o el servicio, y después **Only problems** (solo los problemas). Ese filtro va por las palabras de cada línea y puede
dejarse alguna, así que quítalo antes de decidir que no hay nada. Si no se pudo leer una parte de los registros, se dice encima de la
lista: una lista vacía solo es una buena noticia sin esa línea.

Cuando la página no se abre, lo mismo está en el nodo:

| En una terminal del nodo | Qué cuenta |
|---|---|
| `systemctl status oxhive` | Si los servicios están arrancados |
| `oxhive status` | El estado de cada servicio, cuántas veces se reinició y su última salida |
| `tail -n 50 /var/lib/oxhive/logs/vm.log` | Lo último que dijo el servicio de las máquinas. Cada servicio tiene ahí su propio archivo |
| `journalctl -u oxhive -n 50 --no-pager` | Lo que dijo el que arranca los servicios |
| `cat /var/lib/oxhive/vms/100/qemu.log` | Lo que dijo QEMU, el programa que ejecuta una máquina, de la máquina 100. Empieza de nuevo en cada arranque |

Estos son los sitios de un nodo [instalado desde la imagen](01-install.md#dónde-está-todo). Con otra carpeta de datos, los registros están dentro de ella.

## 1. La página no se abre

![Tres preguntas, del nodo a tu navegador, que dicen si falla el servicio, HTTPS o el camino entre los dos](img/80-no-page.svg)

Pregunta en el propio nodo, y así la red queda fuera de la cuestión:

```sh
python3 -c "import urllib.request as u; print(u.urlopen('http://127.0.0.1:8080/healthz').read().decode())"
```

```text
ok
```

Si responde `ok`, Oxhive funciona. Si termina con `Connection refused` (conexión rechazada), no. Lo que falla es el camino desde ti hasta él:

- Usas el puerto 8080 desde otro ordenador. Ese puerto solo responde en el nodo. Desde fuera es HTTPS, en el puerto 8443
  ([dos puertas](01-install.md#dos-puertas)), y la dirección empieza por `https://`.
- El navegador espera y se rinde. Algo por el camino lo tira: el cortafuegos del nodo o el de la red. `ss -ltnp` en el nodo muestra en qué
  puertos se escucha. Si el 8443 no está, alguien lo cambió. Si está con `*` o la dirección del nodo, el fallo está fuera de Oxhive.
- El navegador dice que el certificado no es de confianza. El certificado que Oxhive se hace a sí mismo da esa advertencia la primera vez, y otra vez
  cuando se cambia, un mes antes de que termine. Compara la huella con la de la pantalla del nodo. Si es otra, no
  sigas: puede haber alguien en medio.

Si no hay respuesta, mira `systemctl status oxhive`:

- *inactive* (parado): alguien lo paró. `systemctl start oxhive`.
- *active* (en marcha): el que arranca los servicios funciona, y el servicio de las máquinas no. `oxhive status` dice cómo terminó, y las últimas líneas de `vm.log` dicen
  por qué. Ve a [12. Un servicio que falla](#12-un-servicio-que-falla).

Si estaba abierta y ahora hay una línea arriba, dice *No connection to Oxhive since 10:42. This is how it was then. Machines do not need this connection to run.* (sin conexión con Oxhive desde las 10:42; así estaba entonces; las máquinas no necesitan esta conexión para funcionar).
Lo que ves es viejo y dice de cuándo. La página se vuelve a conectar sola. *The server is taking long to answer* (el servidor tarda en responder) es otra cosa: responde, pero
el nodo está ocupado, o lo está una de sus unidades. Ve a [7. Va lenta](#7-va-lenta), para el nodo.

## 2. No puedo entrar

Se probó: la contraseña equivocada, la espera después de ocho, y el cambio de contraseña. El resto de la tabla se leyó en el programa.

| Lo que dice | Causa | Qué hacer |
|---|---|---|
| *Wrong user or password* (usuario o contraseña incorrectos) | Es eso, o el usuario está desactivado. No dice cuál, para que nadie pueda averiguar desde fuera quién tiene aquí un usuario | Pide a otro administrador que mire tu usuario en **Users** |
| *Too many attempts; wait a few minutes* (demasiados intentos; espera unos minutos) | 8 fallos desde la misma dirección en 5 minutos. Detrás de un proxy todos tienen la misma dirección, salvo que esté en [la lista](../../ACCESS.md#behind-a-proxy) | Espera 5 minutos. Si no lo intentaba nadie, mira en **Audit** quién era |
| *Wrong code, or already used* (código incorrecto, o ya usado) | El código del segundo factor. Cada uno sirve una vez, y depende de la hora | Espera al siguiente. Si no sirve ninguno, compara los relojes del teléfono y del nodo: `timedatectl` |
| *Passkeys work only over HTTPS and at a name, not at an address like 192.0.2.1* (las llaves de acceso solo sirven por HTTPS y en un nombre, no en una dirección como esa) | Abriste la página por su dirección | Ábrela por su nombre |
| *Session expired* (la sesión ha caducado) | La sesión terminó, o tu usuario cambió | Vuelve a entrar |
| *Your account of the directory has no access here. Ask an administrator* (tu cuenta del directorio no tiene acceso aquí; pide ayuda a un administrador) | El directorio de la empresa te conoce, pero ninguna regla te da acceso | Un administrador añade la regla en **Users**, **Directory** (directorio) |

Si la cuenta de la empresa falla para todos a la vez, el fallo casi nunca es tuyo: es el proveedor, su certificado o el reloj del
nodo. Un administrador con contraseña siempre puede entrar, y **Check** (comprobar), en **Company account** (cuenta de la empresa) y en **Directory**, dice con palabras qué va mal.

La página donde se entra tiene lo mismo en **I cannot log in** (no puedo entrar).

Si no puede entrar nadie: con root en el nodo se puede cambiar la contraseña de un usuario. Mientras tanto Oxhive tiene que estar parado. Las máquinas siguen en marcha,
salvo las protegidas por la alta disponibilidad: pon antes el nodo en mantenimiento, o acepta que esas arranquen en otro.

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin
systemctl start oxhive
```

Pide la contraseña nueva dos veces, y no muestra nada mientras escribes. `--drop-second-factor` también desactiva el segundo factor de ese usuario, para quien perdió el teléfono y
los códigos de recuperación. Los tokens de la API de ese usuario dejan de servir. Queda escrito en el registro de auditoría.

## 3. La máquina está apagada, o no arranca

Abre la máquina. Lo primero de su página es por qué está apagada:

| Título | Qué significa | Lo siguiente |
|---|---|---|
| *Shut down* (apagada) | Alguien lo pidió. Dice quién y cuándo | Pregunta a esa persona antes de arrancarla |
| *Stopped by force* (parada por la fuerza) | Lo mismo, sin dar tiempo al sistema a cerrar sus archivos | Arráncala, y mira si su sistema repara algo |
| *It stopped by itself* (se paró sola) | Aquí no lo pidió nadie. Se apagó desde dentro, o falló QEMU | Abajo, *Se paró sola* |
| **The node ran out of memory** (el nodo se quedó sin memoria), **It took too much memory** (tomó demasiada memoria) u otro parecido | La terminó el sistema, casi siempre por su memoria | Abajo, *La terminó el sistema* |
| *It could not start* (no pudo arrancar) | El arranque falló, y ahí está el motivo | La tabla de mensajes |
| *It starts by itself soon* (arranca sola pronto) | El nodo arrancó hace un momento, y no le ha llegado el turno | Espera |
| *Off in this site* (apagada en este sitio) | Es una copia de una máquina de otro sitio | [Otro sitio](33-another-site.md). No la arranques sin leer eso |
| *It is a template* (es una plantilla) | Las plantillas no arrancan | [Plantillas](11-templates-and-cloud-init.md) |
| *Off* (apagada) | Oxhive guarda las últimas 200 acciones, y la que la paró es más antigua | **Audit** llega más atrás |

### No pudo arrancar: qué significa cada mensaje

Se probó: el puerto en uso, el disco de instalación que no existe, la ubicación que no está conectada, el disco que falta, y la falta de memoria. El resto se leyó en el programa.

| Mensaje | Causa | Qué hacer |
|---|---|---|
| *Host port 2222 is in use* (el puerto 2222 del nodo está en uso) | Un puerto que publica esta máquina está ocupado en el nodo, por otra máquina o por otro programa | `ss -ltnp` dice por quién. Cambia uno de los dos |
| *Another running machine has the same network address, …* (otra máquina en marcha tiene la misma dirección de red) | Dos máquinas con la misma dirección de tarjeta, normalmente una copia hecha con la dirección de la original | Apaga la otra, o restaura la copia con una dirección nueva |
| *ISO debian.iso does not exist* (la ISO no existe) | El disco de su lector no está en este nodo. También se dice al guardar sus ajustes | Saca el disco en sus ajustes, o vuelve a subirlo |
| *X is not connected: it is expected in …* (X no está conectada: se espera en …) | La unidad de la ubicación no está montada, o hay otra en su lugar | [8. Almacenamiento](#8-almacenamiento) |
| *X does not answer. If it is a network drive, check the connection and the server that shares it* (X no responde; si es una unidad de red, comprueba la conexión y el servidor que la comparte) | El servidor de la unidad, o la red hasta él | [8. Almacenamiento](#8-almacenamiento) |
| *Disk 0 is missing. It was expected at …* (falta el disco 0; se esperaba en …) | El archivo no está en su sitio, y la ubicación está conectada | No crees uno vacío con ese nombre. Busca quién lo movió; si no lo sabe nadie, [restaura](31-restore.md) |
| *Disk 0 needs the disk of its template, which is missing* (el disco 0 necesita el disco de su plantilla, que falta) | Es una copia enlazada, y su base no está | El registro de `vm` dice dónde se esperaba. Vuelve a ponerlo: sin él, el disco de la copia no sirve de nada |
| *Disk 0 is still arriving from a backup: wait until it is here* (el disco 0 todavía está llegando de una copia: espera a que esté aquí) | Se está restaurando | Espera. **Tasks** muestra por dónde va |
| *Other machines are linked to this one and use its disks* (otras máquinas están enlazadas a esta y usan sus discos) | Si arrancara, cambiaría la base de las otras | Haz una copia completa suya y arranca esa |
| *The settings that were waiting for this start cannot be used: …* (los ajustes que esperaban este arranque no se pueden usar) | Alguien dejó para el siguiente arranque un cambio que no es posible | Corrígelo en sus ajustes, o usa **Forget the change** (olvidar el cambio) |
| *The network module (oxhive-net) is not running on this node* (el módulo de red no está en marcha en este nodo) | La máquina está en una red del nodo, y el servicio de las redes está parado | `systemctl start oxhive-net` |
| *This machine was handed over to another node and it is not known whether it runs there* (esta máquina se entregó a otro nodo y no se sabe si funciona allí) | Un movimiento se cortó en el peor momento | No busques otra manera de arrancarla. [10. Un movimiento que no sale](#10-un-movimiento-que-no-sale) |
| *QEMU exited on startup: …* (QEMU se cerró al arrancar) | QEMU no aceptó algo. Lo que sigue son sus propias palabras | Abajo |
| *QEMU did not answer after starting* (QEMU no respondió después de arrancar) | 20 segundos sin respuesta. El nodo está sobrecargado, o una unidad se queda colgada | [7. Va lenta](#7-va-lenta), para el nodo |

Después de *QEMU exited on startup*, *The confinement of Oxhive refused it memory that is written to and run at once* (el confinamiento de Oxhive le negó memoria en la que se escribe y se ejecuta a la vez) significa que QEMU o una de sus bibliotecas cambió, normalmente con una actualización, y ahora pide algo que las [paredes de una máquina](55-hardening.md) no dejan. Deshaz esa actualización.

Si no es eso, lo que cuenta es el final de la frase. *cannot set up guest memory: Cannot allocate memory* (no se puede reservar la memoria) significa que el nodo no tiene lo que pide la máquina: apaga
algo o dale menos a esta. *Failed to get "write" lock* (no se consiguió el bloqueo de escritura) significa que otro proceso tiene abierto el disco. Si es una unidad de red, puede ser otro
nodo: no quites el bloqueo, averigua quién lo tiene. Cuando muere un nodo, un servidor NFS mantiene sus bloqueos un rato (90 segundos en Linux, si no se cambia), y el arranque funciona cuando ha pasado.

### Se paró sola

La primera página lo dice, con **Start** (arrancar) al lado, durante un día o hasta que se arranque.

1. Mira la pantalla de la máquina después de arrancarla. Un sistema que se apagó solo por una actualización o por un horario lo deja en su propio registro.
2. Mira el registro de la máquina en **Logs**. Si falló QEMU, ahí están sus últimas palabras. Mira antes de volver a arrancarla si puedes, porque el registro
   empieza de nuevo en cada arranque.
3. Mira la gráfica del nodo en ese minuto. La memoria al máximo apunta al caso siguiente.
4. Si vuelve a pasar sin motivo, mira las unidades (**Storage** (almacenamiento), **Drives** (unidades)) y la memoria del nodo. Los fallos que saltan de una máquina
   a otra sin orden suelen ser del hardware.

Si tiene que estar apagada, pulsa **It is meant to be stopped** (tiene que estar parada) en su aviso, y no se volverá a avisar hasta que haya estado encendida.

### La terminó el sistema

Cuando a un nodo no le queda memoria, su sistema termina el programa que más le conviene, y casi siempre es una máquina. La página de la máquina dice cuál de estos fue, y los motivos piden cosas distintas:

| La página dice | Qué pasó | Qué hacer |
|---|---|---|
| **The node ran out of memory** | No quedaba nada, y el kernel del nodo eligió esta máquina. Puede no ser la culpable | Abajo |
| **The node was running out of memory** (al nodo se le acababa la memoria) | Lo mismo, un poco antes: `systemd-oomd`, un servicio que tienen algunos sistemas, no esperó a que no hubiera nada | Abajo |
| **It took too much memory** | Solo esta pasó de su propio techo, que está bastante por encima de su memoria. Las demás no se tocaron. Una máquina sana no lo hace nunca | Guarda su registro, arráncala, y si vuelve a pasar, comunícalo como un fallo |
| **There was no memory left for it** (no quedaba memoria para ella) | Alguien puso a todo Oxhive un límite en `systemd`, y se alcanzó | Sube ese límite, o apaga algo |
| **It was ended from outside** (se terminó desde fuera) | Algo que no es Oxhive terminó su proceso, y nada dice que fuera por la memoria | ¿Quién estaba en el nodo a esa hora? `journalctl --since` con la hora cuenta qué más pasó |

Si fue la memoria del nodo:

1. Sigue leyendo en el mismo sitio. Dice cuánta se usaba justo antes, las máquinas que tenían más, y cuánta tenía todo lo demás del nodo. Si la grande es esa última cifra, el fallo no está en las máquinas:
   busca ese programa con `top`.
2. Haz sitio antes de volver a arrancarla: apaga o mueve una máquina, o da menos memoria a una. Si solo la arrancas, volverá a pasar.
3. Marca como [críticas](13-priorities-and-limits.md) las máquinas que tienen que ser las últimas en caer.

El aviso es *The system stopped machine web for lack of memory* (el sistema paró la máquina web por falta de memoria). No termina cuando la máquina vuelve, porque una que cae cada hora y arranca otra vez en segundos pasaría sin que nadie lo notara. Dice cuántas veces ocurrió.
Cuando sepas por qué, elige **I have seen it** (lo he visto) en su menú.

### El sistema terminó Oxhive

`systemd-oomd` termina grupos enteros de programas, y el de los servicios de Oxhive es uno más. La imagen no lo trae, así que esto solo pasa si alguien lo instaló. Entonces la página deja de responder, el sistema vuelve a arrancar los servicios, y tienes que iniciar sesión otra vez. Las máquinas siguen: no
están en ese grupo. Esto dice si fue eso:

```sh
journalctl -u systemd-oomd --since -1h | grep Killed
```

Una línea con `/oxhive.service/manager` es Oxhive, y una con `/oxhive.service/machine-100` es la máquina 100. Busca quién tenía la memoria, como arriba.

Esto no se ha probado todavía, y tampoco las frases de *La terminó el sistema* sobre la memoria del nodo.

## 4. La máquina se ha pausado sola

El caso de la ubicación llena se probó, y se [cuenta más abajo](#un-caso-real-paso-a-paso). Los demás no.

Una máquina que no puede escribir en su disco se pone en pausa, a propósito. Su sistema no ve un error, así que no sigue con archivos a medio escribir.
Mientras está en pausa no se pierde nada más, y no hay prisa por hacer algo precipitado. Lee el motivo: una ubicación llena y una unidad que falló tienen curas distintas.

| La página dice | Causa | Qué hacer |
|---|---|---|
| *there is no space left in … for disk 0* (no queda espacio en … para el disco 0) | La ubicación está llena | **Move the disk…** (mover el disco), o haz sitio, y después **Resume** (reanudar). La página ofrece **Free space…** (liberar espacio) cuando ninguna otra ubicación tiene sitio para el disco. Se repite la escritura que estaba pendiente. El sitio que tenía el disco movido puede no quedar libre hasta que se apague la máquina |
| *the drive of disk 0, in …, returned an error* (la unidad del disco 0, en …, devolvió un error) | Falló la unidad o su conexión. La máquina no se reanuda, porque la unidad puede haber olvidado algo que su sistema cree guardado | Mira que la unidad funcione ([8. Almacenamiento](#8-almacenamiento)), y después **Force stop and start…** (forzar la parada y arrancar). Lo que su sistema guardaba en los últimos momentos puede perderse, como en un corte de luz. Una máquina protegida lo hace sola |
| *disk 0, in location …, did not answer for more than 5 minutes, or gave an error* (el disco 0, en la ubicación …, no respondió durante más de 5 minutos, o dio un error) | El servicio que guarda los discos de una ubicación replicada estuvo fuera más tiempo del que espera la máquina. No se perdió nada | Cuando **Storage** (almacenamiento) diga que la ubicación vuelve a funcionar, **Resume** (reanudar). La máquina sigue donde estaba. Si lo rechaza, dice por qué: todavía no ha vuelto, o hay que forzar la parada y arrancarla. Una máquina protegida se para y arranca sola |
| *disk 0 gave an error, and it is not known which one* (el disco 0 dio un error, y no se sabe cuál) | Oxhive no estaba escuchando cuando se dijo, como cuando está arrancando de nuevo. Fue falta de sitio, o la unidad | Si solo estaba llena, haz sitio y después **Resume**. Si fue la unidad, o no lo sabes, **Force stop and start…** |
| *one of its drives returned an error* (uno de sus lectores devolvió un error) | Es su lector de discos, que solo se lee. No se pierde nada | Mira que funcione la unidad donde está el disco, y después **Resume** |
| *it is still running from its backup, which cannot be read now* (todavía funciona desde su copia, que ahora no se puede leer) | Se arrancó directamente desde una copia de seguridad, y ese repositorio no responde | Conecta el repositorio. Sigue sola |
| *a person has to settle its migration* (una persona tiene que resolver su movimiento) | [10. Un movimiento que no sale](#10-un-movimiento-que-no-sale) | |

El servicio de avisos te lo dice antes de que ocurra: sale una advertencia cuando queda menos del 10% libre, o cuando al ritmo actual la unidad estará llena en menos de un día.

## 5. Está encendida y su sistema no arranca

De esta parte solo se probó el primer caso.

Abre **Screen** (pantalla). Lo que muestra dice hasta dónde llegó:

| En la pantalla | Causa | Qué hacer |
|---|---|---|
| *No bootable device.* (no hay nada desde donde arrancar), o una línea como `Shell>` | El firmware buscó algo que arrancar y no encontró nada: no hay ningún sistema en el disco, o no está donde se busca | ¿Hay un disco en su lector? ¿Está el disco antes que la red en el orden de arranque? Una máquina nueva sin disco de instalación no tiene nada que arrancar |
| Vino de otra plataforma, y el firmware no encuentra nada | Se instaló con el otro firmware | Cambia entre BIOS y UEFI en sus ajustes, con la máquina apagada ([importar](16-import.md)) |
| Empieza a arrancar y dice que no encuentra su disco (*unable to mount root*, *INACCESSIBLE_BOOT_DEVICE*) | El sistema no tiene controlador para ese tipo de disco | Si vino de una imagen, impórtala otra vez con **Disk bus** (bus del disco) en *SATA, most compatible* (el más compatible), que es lo que ofrece el diálogo. Un disco que ya existe también se puede cambiar, con la máquina apagada: **Change to SATA…** (cambiar a SATA) en su menú. Para Windows, [su capítulo](15-windows.md#pasa-el-sistema-a-virtio) dice cómo pasar a VirtIO. Si nada de eso ayuda, arranca con el disco de instalación de ese sistema y añade el controlador VirtIO con sus herramientas de reparación |
| *Secure Boot* lo rechaza | Lo que arranca no está firmado por alguien en quien confíe el firmware | Desactiva Secure Boot para ese sistema, o usa uno firmado |
| Pide la clave de recuperación de BitLocker | El TPM de la máquina no es el que cerró el disco: es una copia, o se restauró con otro | Necesita la clave de recuperación. No se puede evitar, y para eso está |
| Una pantalla negra, y el procesador trabaja | Puede estar reparando su disco, o perdió su controlador de vídeo | Espera unos minutos y mira la gráfica del disco. **Text console** (consola de texto), si se arrancó con ella, puede mostrar más |

Si no ayuda nada, arranca otra máquina desde su última copia sin tocar esta ([restaurar](31-restore.md)). Si esa arranca, la diferencia es
lo que cambió desde entonces.

## 6. Nadie llega a la máquina

![Cuatro preguntas desde dentro de la máquina hacia fuera: su dirección, su puerta de enlace, su servicio y las reglas de Networks](img/80-no-network.svg)

Con el [agente](10-machines.md#el-agente-invitado), la página de una máquina dice en **Addresses** (direcciones) cuándo una tarjeta no tiene ninguna: quién tenía que dársela y dónde mirar. Si tiene una y no responde, sigue aquí. Esta parte no se probó aquí.

Trabaja de dentro hacia fuera, con **Screen**, que no necesita la red de la máquina:

1. ¿Tiene una dirección? `ip address` en Linux, `ipconfig` en Windows. Si no hay ninguna, o empieza por `169.254.`, no se la dio nadie:
   mira si la tarjeta está conectada a la red que crees, y si esa red da direcciones (**Networks** (redes)). Si alguien cambió su tarjeta o se copió la máquina, un sistema puede estar
   esperando una tarjeta que ya no existe.
2. ¿Llega a su puerta de enlace? `ping` a la dirección que muestra `ip route` después de `default via`. Si no llega, el fallo está en esa red: otra VLAN, la red equivocada, una dirección repetida.
3. ¿Escucha el servicio? `ss -ltn` en Linux. Un servicio en `127.0.0.1` solo se responde a sí mismo: eso se cambia en el servicio, no en Oxhive.
4. ¿Le deja entrar el sistema de la máquina? Su propio cortafuegos es aparte del de Oxhive.
5. ¿Le deja pasar la red de Oxhive? No leas reglas: pregunta. **Networks** tiene la pregunta, en **Why does this not arrive?** (¿por qué no llega esto?), con quién, a quién y por dónde (`tcp/443`). Responde con cada paso, hasta el que lo para.

Lo que es normal depende de cómo está conectada la máquina:

| Conectada por | Lo que es normal |
|---|---|
| NAT | Sale, y nadie entra salvo por sus puertos publicados. Esos solo responden en el propio nodo (`127.0.0.1`), y no desde otros ordenadores |
| Puente | Es un ordenador más de tu red. Oxhive no lo filtra: mira tu router y la máquina |
| Una red de Oxhive | Nadie puede empezar una conversación con una máquina hasta que lo dice una regla. La máquina puede salir |

| La respuesta en **Networks** | Qué hacer |
|---|---|
| *No rule allows it and inbound traffic is denied by default* (ninguna regla lo permite, y lo que entra se niega si no se dice otra cosa) | Añade la regla: de qué grupo, a cuál y por dónde |
| *They share no network, and Oxhive does not take anything from one to another* (no comparten ninguna red, y Oxhive no lleva nada de una a otra) | Conecta las dos a una común, o pon un router entre ellas |
| *The network X is not connected to anything outside, so nobody gets in from there* (la red X no está conectada a nada de fuera, así que desde allí no entra nadie) | Es una red privada. Necesita una VLAN de una tarjeta física, u otra tarjeta para la máquina |
| *The protection of the card stops it (this machine may not serve DHCP)* (lo para la protección de la tarjeta: esta máquina no puede servir DHCP) | Preguntaste por `udp/68`, con el que se dan las direcciones. Si ese es el trabajo de la máquina, elige **Allowed** (permitido) en **Serving DHCP** (servir DHCP), en su tarjeta. En una red donde Oxhive da las direcciones se niega: habría dos que las dan |
| *Not known*: *Rule 'X' covers only some of the IPs the machine may use; give it fixed IPs* (la regla X solo cubre algunas de las IP que puede usar la máquina; dale IP fijas) | Fija su dirección en la tarjeta |
| *Not stopped by Oxhive* (no lo para Oxhive) | Oxhive lo deja pasar. El fallo está en la máquina, o más allá del nodo |

**Networks** responde por las direcciones que debería tener la máquina. Si usa otra, la respuesta puede ser *Not stopped by Oxhive* y no pasa nada de lo que envía. Si la máquina es un router o tiene máquinas dentro, elige **Off, it is a router** (desactivada, es un router) en **Spoofing protection** (protección contra la suplantación), en su tarjeta.

Arriba en **Networks**, *The node is not as it was decided* (el nodo no está como se decidió) significa que alguien o algo cambió la red del nodo por otro camino. **Repair** (reparar) lo vuelve a poner.
Si un cambio de redes salió mal y no lo confirmó nadie, se deshace solo en menos de un minuto. Espera a eso antes de ir a la sala de los servidores.

A veces solo falla de vez en cuando, o solo con cosas grandes. Páginas que empiezan y no terminan, un SSH que conecta y se cuelga cuando una lista es larga: sospecha de la MTU, el paquete más grande
que cabe. Pasa en las redes entre nodos y en los túneles. Prueba `ping -M do -s 1472 ADDRESS` y baja hasta que pase ([MTU](40-network-ideas.md)).

## 7. Va lenta

La página de una máquina dice sola qué la frena, si dura más de 15 segundos: todo su procesador en uso, un límite que alguien puso, las demás máquinas del nodo o poca memoria. Debajo está el botón para eso. No mira los discos ni la red: para eso, sigue aquí. Esta parte no se probó aquí.

"Lento" es casi siempre una de cuatro cosas que se agotó: procesador, memoria, disco o red. Las gráficas de la máquina dicen cuál en un minuto. Abre su página y elige el día,
para ver también cómo estaba antes.

![Cuatro preguntas, sobre procesador, memoria, disco y red, que llevan a quien agota cada uno](img/80-slow.svg)

- Procesador al máximo. Mira dentro qué programa es (`top`, el Administrador de tareas). Si el trabajo es de verdad, dale más núcleos. En **Priority, guarantees and limits** (prioridad, garantías y límites), dos líneas te dicen si
  el fallo está dentro o fuera:
  - *At its limit* (en su límite): la para un límite que puso alguien. Súbelo o quítalo.
  - *Waiting for the processor* (esperando al procesador): quería trabajar y el nodo estaba ocupado con otras. Más núcleos no la ayudarán, y pueden empeorarlo. Mueve algo a otro nodo,
    o da más prioridad a la importante.
- Memoria. La gráfica muestra lo que la máquina toma del nodo, no lo que usan sus programas, y Linux toma todo lo que se le da para sus cachés. Así que mira dentro: `free -h`, columna *available* (disponible), y si usa memoria de intercambio. Si la
  usa, la gráfica del disco también estará alta: el disco no es la causa sino la consecuencia.
- Disco. Mira **Latency** (latencia), y no la velocidad. Poco tráfico con una latencia alta significa que la unidad no puede más. Compárala con otra máquina de la misma ubicación: si sufren las dos, es la
  unidad. **Storage**, **Drives**, dice si se está gastando, y **Tasks** si hay ahora en marcha una copia de seguridad o de otro tipo.
- Lenta por un motivo que Oxhive sabe. Mientras se mueve, a una máquina que escribe más deprisa de lo que copia la red se la frena, y su página dice cuánto. Un disco que cambia de ubicación pone un
  límite a sus escrituras. Una máquina que se arrancó desde su copia va más lenta hasta que llegan sus discos.
- Todo va lento en el nodo. Mira la página del nodo, las mismas cuatro cosas. Un procesador que no puede virtualizar por hardware, o un nodo que no lo tiene activado en su firmware, también hace que todo vaya lento desde
  el primer día: `ls -l /dev/kvm` tiene que mostrar un archivo. Sin él, QEMU imita el procesador por software. Oxhive arranca la máquina de todos modos.

Antes de llamar lento a algo, ten una cifra de cuando iba bien. Para eso está la gráfica del año.

## 8. Almacenamiento

**Storage** lo dice arriba, con la ubicación y el motivo. Se probó: la ubicación llena, y la que tiene su unidad sin montar.

| Lo que dice | Causa | Qué hacer |
|---|---|---|
| *Location fast is not connected: it is expected in /mnt/fast, and its mark is not there. Mount its drive and try again* (la ubicación fast no está conectada: se espera en /mnt/fast, y su marca no está ahí; monta su unidad y prueba otra vez) | La carpeta está y la marca de la ubicación no: la unidad no está montada, o es otra | `findmnt /mnt/fast` no dice nada si no está montada. Móntala y espera unos segundos. No copies la marca de otro sitio: es lo que impide escribir en la carpeta vacía de una unidad que falta |
| *X does not answer. If it is a network drive, check the connection and the server that shares it* | El servidor o la red | Prueba desde el nodo: `ping`, y después el propio servidor. La ubicación vuelve sola |
| *… is running out of space* (a … se le acaba el espacio) | Menos del 10% libre, o llena en menos de un día al ritmo actual | **Free space…**: devuelve lo que borraron las máquinas, mueve un disco, borra instantáneas que no necesite nadie |
| *… is running out of files* (a … se le acaban los archivos) | Tiene espacio, pero su sistema de archivos se hizo para menos archivos de los que hay. Suelen ser muchos pequeños, de otra cosa que usa la misma unidad | `df -i` dice cuántos quedan. Busca la carpeta que los tiene, borra o lleva a otro sitio lo que no haga falta, o haz otra vez el sistema de archivos con más |
| **Volumes without a machine** (volúmenes sin máquina) | Hay volúmenes que no usa ninguna máquina de este servidor | Mira qué son antes de borrar. Pueden ser de una copia de la carpeta de datos |

Los discos pueden sumar más de lo que hay, porque ocupan espacio a medida que se escriben. **If disks fill up** (si se llenan los discos) dice cuánto no cabría. Si esa cifra no es cero, el
aviso de espacio es parte de la instalación: asegúrate de que llega a alguien.

Una unidad *About to fail* (a punto de fallar) es el caso en que importa el orden: primero una copia de seguridad, después llévate los discos, y después cámbiala. *Not known* no es ni bueno ni malo, y
dice por qué. Una unidad también puede morir sin ningún aviso ([la salud de las unidades](23-health-of-the-drives.md)).

## 9. Copias de seguridad

Si falla una copia de seguridad, la máquina sigue: *The backup failed; the machine was not affected* (la copia falló; a la máquina no le afectó). Lo que importa es de cuándo es la última buena. Se probó: el repositorio que no está, y la copia dañada.

| Lo que dice | Causa | Qué hacer |
|---|---|---|
| *The backups are not in …: is that drive connected?* (las copias no están en …: ¿está conectada esa unidad?) | La unidad del repositorio | Conéctala. No crees un repositorio nuevo en la carpeta vacía |
| *Its drive has not answered since …* (su unidad no responde desde …), *The drive of … does not answer* (la unidad de … no responde) | La unidad está ahí, pero quien le pide algo no recibe nada: un ordenador apagado, un cable, o un disco que se muere | Mira el otro ordenador y la red. Las copias siguen solas cuando responde ([qué puede ir mal](32-far-copies.md#qué-puede-ir-mal)) |
| *The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the backup* (la máquina escribió como siempre y no perdió nada, pero lo que sobrescribió no se pudo guardar para la copia) | La máquina escribió más de lo que había sitio para apartar, o a la carpeta de datos le falta espacio | Libera espacio en la carpeta de datos, o hazlo a una hora más tranquila |
| *The backup is damaged in N places …* (la copia está dañada en N sitios) | Lo que se volvió a leer no es lo que se escribió | Mira primero la unidad. Lo que se podía reparar ya se reparó, y el mensaje dice dónde se buscó. Haz otra copia, y solo entonces borra la dañada |
| *Machine X has no recent backup* (la máquina X no tiene una copia reciente) | Las copias automáticas no han hecho una buena en un intervalo y medio | **Tasks**, filtra por la máquina y *Failed* (falló) |
| *A disk of this machine is being moved: wait for it or cancel it* (se está moviendo un disco de esta máquina: espera o cancélalo) | Dos cosas a la vez con los mismos discos | Espera. La siguiente ronda lo intenta otra vez |
| *Consistent as after a power cut: the guest agent does not answer* (coherente como después de un corte de luz: el agente invitado no responde) | La máquina no dejó quietos sus archivos para la copia | La copia sirve para la mayoría de los sistemas. Para una base de datos, [haz que funcione el agente](30-backups.md) |
| *The last backup of machine X looks like an attack* (la última copia de la máquina X parece un ataque) | Muchos archivos se convirtieron en algo que parece cifrado | Para y lee [después de un ataque](34-after-an-attack.md). Mientras tanto no se borra ninguna copia de esa máquina |

Una copia de seguridad que nadie ha restaurado es una esperanza. **Test restores** (probar restauraciones), en **Backups** (copias de seguridad), arranca la última sin red y dice hasta dónde llegó.

## 10. Un movimiento que no sale

Esta parte no se probó aquí.

Antes de mover nada, cada nodo dice todos los motivos por los que no se puede, y no se toca nada. Los habituales:

| Motivo | Qué hacer |
|---|---|
| *It has snapshots, which would be lost: …* (tiene instantáneas, que se perderían) | Bórralas, o deja los discos donde los vean los dos nodos |
| *The processors are different: … here and … at the source* (los procesadores son distintos: … aquí y … en el origen) | La máquina tiene todo lo que tiene su nodo, así que en marcha necesita exactamente el mismo. Muévela apagada, o elige [otra clase de procesador](10-machines.md#clase-de-procesador) y apágala y enciéndela una vez |
| *It has an older version of Oxhive …* (tiene una versión más antigua de Oxhive) | Actualiza antes ese nodo |
| *Not enough memory* (no hay bastante memoria) o *Not enough space* (no hay bastante espacio) | Otro nodo, o haz sitio |
| *Bridge br0 does not exist* (el puente br0 no existe), *ISO … is missing* (falta la ISO …) | El otro nodo no tiene lo que usa la máquina. Créalo allí, o saca el disco |
| *The machine is protected here by high availability* (la máquina está protegida aquí por la alta disponibilidad) | La mueve el [mantenimiento](63-maintenance.md), y no se hace a mano |

Si empezó y falló, la máquina está donde estaba: *The machine changes its memory faster than the network copies it* (la máquina cambia su memoria más deprisa de lo que la red la copia) pide una hora más tranquila, una pausa más larga o moverla apagada.

*A person has to settle its migration.* Este es el único caso en que Oxhive no sabe dónde está la máquina, y lo dice en vez de adivinar: los nodos dejaron de oírse
justo cuando la máquina cambiaba de manos.

1. Si puedes hacer que vuelva el otro nodo, haz eso y nada más. Los dos nodos hablan, y se resuelve solo.
2. Si no, ve a ese nodo, o a su encendido remoto, y asegúrate de que está apagado y de que nadie lo va a arrancar con esa máquina dentro.
3. Solo entonces pulsa **Decide** (decidir), en la página de la máquina.

> **Cuidado.** Traer aquí la máquina mientras funciona allí te da dos máquinas con los mismos datos que siguen caminos distintos, y ningún programa puede volver a unirlas.

## 11. Nodos y clúster

Esta parte no se probó aquí.

Cuando un nodo no responde, sus máquinas se muestran como *Not reachable*, como estaban y desde cuándo.

1. ¿Es solo la página? Intenta llegar a una de sus máquinas. Si funcionan, el nodo funciona, y lo que falla es la conexión entre los nodos o su Oxhive: árbol 1, allí.
2. ¿Es la red? `ping` desde otro nodo, y desde un tercero si lo tienes. Si solo uno no lo ve, el fallo está entre esos dos.
3. ¿Está apagado o colgado? Te lo dice su consola remota o su pantalla. Si está colgado, apunta lo que hay en la pantalla antes de reiniciarlo.

*The cluster has no majority. Too many of its nodes do not answer, so it cannot decide anything. Machines keep running.* (El clúster no tiene mayoría; demasiados de sus nodos no responden, así que no puede decidir nada; las máquinas siguen en marcha.) Las que no están protegidas no lo notan, y se pueden arrancar y parar.
Las protegidas se paran, porque desde dentro nadie puede distinguir un corte de un fallo, y arrancan otra vez cuando hay mayoría. La cura es que
vuelvan bastantes nodos: dos de tres, tres de cinco. En los que funcionan no hay nada que reparar.

*The disk of X is too slow for the cluster* (el disco de X es demasiado lento para el clúster), o *The cluster does not save changes.* (el clúster no guarda los cambios). Cada decisión tiene que escribirse en los discos de los nodos que votan. El aviso llega cuando una escritura tarda 0.25 segundos o más, durante un minuto. Hasta 0.4 segundos el clúster sigue funcionando. Averigua qué
tiene ocupado ese disco, o pon los datos del clúster en otro.

Cuando una máquina no arrancó en otro nodo, **Availability** (disponibilidad) tiene el motivo al lado de cada máquina, también antes de que falle nada:

| Motivo | Qué hacer |
|---|---|
| *Disk 0 is in the data folder of this node, which no other node sees* (el disco 0 está en la carpeta de datos de este nodo, que no ve ningún otro) | Muévelo a una ubicación que tengan también otros |
| *It has a TPM, and its keys are only on this node* (tiene un TPM, y sus claves están solo en este nodo) | Se puede mover a mano, pero no arranca sola en otro sitio |
| *This node does not have the storage location of disk 0* (este nodo no tiene la ubicación del disco 0) | Conéctala también allí |
| *Disk 0 cannot be opened to write: …* (el disco 0 no se puede abrir para escribir) | Oxhive tiene que funcionar con el mismo número de usuario en todos los nodos |
| *This node and X have the same host name for the NFS server* (este nodo y X tienen el mismo nombre de equipo para el servidor NFS) | Dale a cada uno su nombre, y reinícialos |
| *Too few nodes would be left to decide it* (quedarían muy pocos nodos para decidirlo) | Con lo que está encendido ahora, un fallo más deja sin mayoría. Haz que vuelva el nodo que falta |
| No está en la lista de máquinas protegidas | Un clúster no protege por sí solo. Cada máquina se [protege de una en una](62-high-availability.md) |

## 12. Un servicio que falla

**Nodes**, **Services**, u `oxhive status` en el nodo. A uno que termina se le vuelve a arrancar solo, esperando un poco más cada vez. Después de cinco fallos en diez minutos está *Failed*, y se
vuelve a intentar cada cinco minutos.

Esto es lo que se ve cuando `vm` termina de golpe. En un nodo de pruebas se mató su proceso, y se preguntó a `oxhive status` enseguida y otra vez seis segundos después. Primero espera para arrancar (`backoff`), y después está arrancando (`starting`):

```text
MODULE               STATE          PID   RESTARTS  LAST EXIT
vm                   backoff          -          0  exited by itself (signal: 9 (SIGKILL))

MODULE               STATE          PID   RESTARTS  LAST EXIT
vm                   starting    361838          1  exited by itself (signal: 9 (SIGKILL))
```

La máquina que estaba encendida no lo notó, porque no estaba protegida por la alta disponibilidad: dentro de ella, `uptime` siguió contando. Lo que merece la pena mirar en esta tabla es **Restarts** (reinicios). Un servicio que está *Running* (en marcha) y se ha reiniciado cuarenta
veces tiene un fallo, aunque parezca bien cuando miras.

| Servicio | Qué deja de funcionar sin él | Qué sigue |
|---|---|---|
| `vm` | La página, la API, las copias de seguridad, arrancar y parar | Las máquinas que están encendidas, salvo las protegidas |
| `watch` | Los avisos y los mensajes. No se avisa a nadie de nada | Todo lo demás |
| `advice` | Las previsiones y los costes | Todo lo demás |
| `cluster`, `ha` | Arrancar máquinas en otro sitio. Las máquinas protegidas de ese nodo terminan en menos de 20 segundos | Las máquinas que no están protegidas |
| `oxhive-net` | Los cambios de redes, las direcciones nuevas, y arrancar máquinas en esas redes | El tráfico de las máquinas que están encendidas, con las reglas que había. Después de un día pueden perder su dirección |
| `oxhive-node` | La salud de las unidades y los mensajes del sistema | Todo lo demás |
| `oxhive-shares` | Conectar unidades de red | Lo que estaba conectado |

`cluster` y `ha` son servicios de un clúster. Los tres últimos son servicios del sistema: `systemctl status` de cada uno.

Si el que no arranca es `vm`, las últimas líneas de su registro dicen una de estas cosas:

| Dice | Causa | Qué hacer |
|---|---|---|
| *another Oxhive is already using this data folder* (otro Oxhive ya usa esta carpeta de datos) | Hay dos, normalmente uno arrancado a mano | Cierra ese |
| *Address already in use* (la dirección ya está en uso) | Otro programa tiene su puerto | `ss -ltnp` dice cuál |
| El nombre de un archivo, como `users.json` o `locations.json`, que no se puede leer | Está dañado, o es de una versión posterior. No arranca porque no sabría quién puede entrar, o qué discos son suyos | No lo borres. Recupéralo de una copia del nodo, o instala la versión que lo escribió |
| *No space left on device* (no queda espacio en el dispositivo) | La unidad de la carpeta de datos | Haz sitio fuera de `vms`: paquetes viejos, registros del sistema |

Una máquina con un archivo dañado no para a las demás: se queda en la lista como *cannot be read* (no se puede leer), con el archivo y lo que se puede hacer.

## Todos los avisos, y a dónde llevan

Estos son todos los avisos que da el servicio `watch`. Algo tiene que durar un rato antes de que se avise, para que lo que va y viene no despierte a nadie. La página puede mostrar un problema antes de que se envíe su aviso.

| El aviso dice | Ha durado | Ve a |
|---|---|---|
| *Machine X stopped by itself* (la máquina X se paró sola) | 30 segundos | [Parte 3](#3-la-máquina-está-apagada-o-no-arranca) |
| *Machine X was ended by the system or from outside* (a la máquina X la terminó el sistema o algo de fuera) | 30 segundos | [Parte 3](#3-la-máquina-está-apagada-o-no-arranca), *La terminó el sistema* |
| *Machine X is halted by a disk error* (la máquina X está detenida por un error de disco) | 30 segundos | [Parte 4](#4-la-máquina-se-ha-pausado-sola) |
| *Machine X is halted* (la máquina X está detenida) | 30 segundos | Falló su sistema. Mira **Screen**, apunta lo que dice, y reiníciala |
| *The drive of … is running out of space* (a la unidad de … se le acaba el espacio), *… is not available* (no está disponible) | 5 minutos | [Parte 8](#8-almacenamiento) |
| *… is running out of files* (a … se le acaban los archivos) | 5 minutos | [Parte 8](#8-almacenamiento). Tiene espacio, pero no se puede crear nada nuevo ahí |
| *Drive X is about to fail* (la unidad X está a punto de fallar) | Enseguida | [Parte 8](#8-almacenamiento). Primero una copia de seguridad |
| *Drive X is wearing out* (la unidad X se está gastando) | 1 minuto | [Parte 8](#8-almacenamiento). Ten otra unidad preparada |
| *Machine X has no recent backup*, *Machine X has a damaged backup* (la máquina X tiene una copia dañada) | 1 minuto | [Parte 9](#9-copias-de-seguridad) |
| *Some backups are unreadable* (algunas copias no se pueden leer), *The backups cannot be read* (las copias no se pueden leer) | 10 minutos | [Parte 9](#9-copias-de-seguridad) |
| *The last backup of machine X looks like an attack* | Enseguida | [Después de un ataque](34-after-an-attack.md) |
| *Module X keeps failing* (el módulo X falla una y otra vez) | 1 minuto | [Parte 12](#12-un-servicio-que-falla) |
| *Node X does not answer* (el nodo X no responde) | 2 minutos | [Parte 11](#11-nodos-y-clúster) |
| *The cluster does not save changes*, *The disk of X is too slow for the cluster* | 1 minuto | [Parte 11](#11-nodos-y-clúster) |
| *The certificate of the page ends in … days* (el certificado de la página termina en … días), *… has expired* (ha caducado) | 1 minuto | Los navegadores rechazan la página cuando termina. El aviso dice quién tiene que renovarlo: tú, o el nodo por su cuenta. Mira [qué certificado](01-install.md#qué-certificado) |
| *Nothing keeps the clock of this node in time* (nada mantiene en hora el reloj de este nodo) | 30 minutos | [Cómo debe estar el nodo](74-how-the-node-should-be.md), que dice por qué. Con una hora equivocada fallan los códigos del segundo paso, los certificados y las reglas por horas |
| *The audit log cannot be written* (no se puede escribir el registro de auditoría) | 1 minuto | Normalmente su unidad está llena: [parte 8](#8-almacenamiento). Hasta que se pueda escribir, no se puede borrar nada ni cambiar ningún permiso |
| Un aviso que dice *There is no news of it* | 2 minutos | No responde quien lo mide. No se sabe si sigue: [parte 12](#12-un-servicio-que-falla) |

Si no funciona el propio `watch`, no hay ningún aviso, y el silencio parece lo mismo que la paz. Por eso **Alerts** también dice lo que no vigila nadie.

## Un caso real, paso a paso

La máquina `db` guarda sus datos en un segundo disco, en una ubicación llamada `fast`, en una unidad propia que era demasiado pequeña. Alguien carga 600 MB de
pedidos a las once de la noche y llama: "la base de datos se cuelga". Esto se hizo en un nodo de pruebas, y lo que sigue es lo que respondió. Solo tenía otro nombre la carpeta de la unidad. Las órdenes que empiezan por `curl` van por la [API](72-automation.md); en la página
cada una es un botón, y su nombre está al lado.

Primero, qué es exactamente lo que no funciona. La página se abre y puedes entrar, así que los servicios están bien. La máquina no está apagada: está en pausa, y nadie pulsó nada. Su página da el motivo:

![La página de db, en pausa porque la ubicación fast está llena, con el motivo y los botones Resume y Move the disk](../img/80-paused.png)

```text
Paused: there is no space left in location fast for disk 1. Nothing was lost. Free some space there, or move the disk to another location, and then resume the machine
```

Dice que está en pausa porque no queda espacio en la ubicación fast para el disco 1, que no se perdió nada, y que liberes espacio ahí o muevas el disco a otra ubicación, y después reanudes la máquina.

Estás en la parte 4. Antes de tocar nada, comprueba que es verdad, que cuesta una mirada. **Storage** lo dice, y el nodo también:

```sh
df -h /mnt/fast
```

```text
Filesystem      Size  Used Avail Use% Mounted on
/dev/loop3      359M  351M     0 100% /mnt/fast
```

Y ahora, ¿qué pasa si solo pulsas **Resume**, porque es tarde?

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" $OXHIVE/api/vms/100/power/resume
```

La acción termina bien, y tres segundos después la máquina está otra vez en pausa con la misma frase. Repitió la escritura, y sigue sin haber sitio. No se hizo ningún daño, pero la causa sigue ahí.

En `fast` no hay nada que borrar, así que la cura es llevar el disco a un sitio con espacio: **Move the disk…**. Se puede hacer con la máquina en pausa. Aquí va a la carpeta de datos, que tenía 26 GiB libres:

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  $OXHIVE/api/vms/100/disks/1/move -d '{"location": null}'
curl -H "Authorization: Bearer $TOKEN" $OXHIVE/api/tasks/7
```

Tardó 68 segundos en ese nodo, que estaba ocupado con otras cosas. La frase de la pausa sigue en la página, porque la máquina todavía no lo ha intentado otra vez. Pulsa **Resume**, y ahora sigue:
la frase desaparece y la carga de los pedidos termina, como si no hubiera pasado nada.

"Funciona" no es el final. Quedan tres cosas por comprobar:

1. Que no se perdió nada. Quien cargó los pedidos había apuntado la suma de comprobación de lo que se envió. Dentro de la máquina, `sha256sum /srv/db/orders.dat` dio la misma, y `df -h /srv/db` mostró los 601 MB escritos. En tu caso lo dirá la
   base de datos: que responde, y que está el último pedido.
2. Que `fast` tiene sitio otra vez. En este caso no: `df` seguía diciendo 100%, aunque el disco ya no estaba ahí. La máquina retuvo el espacio hasta que se apagó, y entonces volvió enseguida.
   Si otra máquina usa la misma ubicación, apaga esta cuando no la necesite nadie, a una hora más tranquila.
3. Que no vuelve a pasar. El registro de `vm` lo había dicho desde el día en que se añadió la ubicación: *Only … are free. When it fills up, the machines that write there are paused until there is space* (solo hay … libres; cuando se llene, las máquinas que escriben ahí se pausan hasta que haya espacio). No lo leyó
   nadie. Así que el último paso es hacer que los avisos lleguen a alguien ([cada día](70-every-day.md)), y mirar **If disks fill up** en las demás ubicaciones.

## Cuando pides ayuda

**Nodes**, **Logs**, **Report…** (informe) hace un solo texto con el estado del nodo, sus servicios, sus unidades y los últimos mensajes. Se quitan las contraseñas, y los nombres y las direcciones se
cambian por otros que son siempre los mismos, para que todavía se pueda seguir. Se hace con reglas, así que puede dejarse algo: léelo antes de enviarlo. Oxhive no se lo envía a nadie.

Escribe con él: qué debería pasar, qué pasa en su lugar, desde cuándo, qué cambió antes, y qué has probado ya. Con eso, alguien puede ayudarte en una respuesta en vez de diez.

## Pruébalo

**1.** A las nueve, tres personas dicen que "el servidor está caído". A ti tampoco se te abre la página de Oxhive. La web de la empresa, que es una máquina de ese nodo, funciona. ¿Qué está caído, y qué haces primero?

<details><summary>Respuesta</summary>

La página, y no las máquinas. La web es una máquina y responde, así que el nodo, su red y esa máquina están bien. Reiniciar el nodo convertiría un fallo que
nadie nota fuera en un corte para todos. Entra en el nodo por SSH y [pregúntale ahí](#1-la-página-no-se-abre): separa "Oxhive no funciona" de "yo no llego a él".

</details>

**2.** La máquina `db` está en pausa. Su página dice que no queda espacio en `fast`. Alguien del equipo propone forzar la parada, y después borrar sus instantáneas. ¿Qué respondes?

<details><summary>Respuesta</summary>

Que no se pierde nada mientras está en pausa, y que una parada forzada perdería lo que la base de datos no había escrito todavía. Primero haz sitio en `fast`: devuelve el espacio sin usar de otras máquinas, o mueve el disco a otra ubicación, que se puede hacer con la
máquina en pausa. Después reanúdala, y se repite la escritura que estaba pendiente. Las instantáneas se borran cuando sabes que no las necesita nadie, y no por las prisas.

</details>

**3.** `web` no llega a `db` por el puerto 5432. Las dos están encendidas, en la misma red de Oxhive, y cada una llega a Internet. ¿Dónde miras, y en qué orden?

<details><summary>Respuesta</summary>

En **Networks**, pregunta si `web` puede llegar a `db` por `tcp/5432`. Si dice que ninguna regla lo permite, esa es la causa: en estas redes las máquinas pueden salir, y nadie puede entrar sin una regla. Añádela del grupo de
`web` al de `db`. Si dice *Yes* (sí), Oxhive lo deja pasar, y está dentro de `db`: si PostgreSQL escucha en su dirección o solo en `127.0.0.1` (`ss -ltn`), y su propio cortafuegos.

</details>

## Para saber más

- [Límites conocidos](../../LIMITS.md): algo que parece un fallo puede estar escrito ahí. En inglés.
- [Los registros en un solo sitio](../../LOGS.md), [la salud de las unidades](../../DRIVES.md) y [los avisos](../../../crates/oxhive-watch/README.md). En inglés.
- [Las ubicaciones](../../STORAGE.md#when-it-fills-up-or-fails), cuando se llenan o fallan. En inglés.
- [Mover una máquina](../../MIGRATION.md#when-a-person-decides), cuando decide una persona. En inglés.
- [La alta disponibilidad](../../HA.md#what-happens-when-something-fails), fallo por fallo. En inglés.
- El capítulo siguiente, [desastres](81-disasters.md), trata de lo que no vuelve.
