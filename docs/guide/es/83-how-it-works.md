<!-- made from e8b879ee, text 1a264da405e5 -->
# Cómo funciona por dentro

[English](../83-how-it-works.md)

Al final de este capítulo sabrás qué procesos forman Oxhive, qué hace cada uno, y qué sigue cuando muere uno de ellos. Sirve para reiniciar cosas sin miedo, y para saber dónde mirar cuando falta algo en la página.
Necesitas saber qué son una [máquina y un nodo](00-ideas.md). La prueba que termina cada proceso, en servidores virtuales y con dos máquinas que se hablan, no se ha hecho todavía. Hasta entonces, lo que se dice de `oxhive-volumes`, `oxhive-folders` y `virtiofsd` es lo que dicen sus páginas técnicas ([almacenamiento](../../STORAGE.md), [carpetas](../../FOLDERS.md), en inglés), y nadie lo ha visto para este capítulo.

## La idea: las máquinas no cuelgan de Oxhive

Una máquina es un proceso del nodo, que se llama QEMU. Oxhive lo arranca, y desde entonces vive solo. Un contenedor es lo mismo con sus propios procesos. La página, las copias de seguridad o los avisos pueden pararse, y lo que tienes en marcha sigue.

![Oxhive arranca sus servicios y da órdenes a las máquinas, que están debajo, sobre el kernel, y no terminan cuando él termina](img/83-processes.svg)

Esto tiene un precio: los servicios tienen que volver a encontrar lo que estaba en marcha cuando arrancan. Lo hacen preguntando a cada máquina, y no fiándose de una lista.

Hay tres grupos de servicios:

- Los que van **sin privilegios**. Funcionan como el usuario `oxhive`, y un proceso, `oxhive`, los arranca y los vigila.
- Los que van **con privilegios**. Cada uno hace una cosa que solo puede hacer root, como crear una red, y solo responde a Oxhive en el propio nodo. Los arranca `systemd`.
- Los **de cada máquina y cada contenedor**.

## Míralo en tu nodo

```sh
oxhive status
systemctl list-units 'oxhive*'
ps -eo user:12,pid,args | grep -E '[o]xhive|[q]emu-system'
```

La primera cuenta los servicios sin privilegios, con cuántas veces se reinició cada uno. La segunda, los de `systemd`. En la tercera está todo, también las máquinas: la de la máquina 100 tiene `-name oxhive-100`.
En la página, lo mismo está en **Nodes** (nodos), **Services** (servicios).

Ahora reinicia Oxhive, y mira el número del proceso de una máquina antes y después. Es el mismo:

```sh
pgrep -f 'name oxhive-100'
systemctl restart oxhive
pgrep -f 'name oxhive-100'
```

## Qué hace cada uno, y qué falta sin él

### Los servicios sin privilegios

| Proceso | Qué hace | Mientras no está |
|---|---|---|
| `oxhive` | Arranca los demás, y vuelve a arrancar el que termina o no responde | Se cierran solos, y `systemd` vuelve a arrancarlo todo |
| `oxhive-vm` | La página, la API, las máquinas, sus copias de seguridad y sus movimientos | No hay página. No se arranca, no se mueve y no se copia nada. De una máquina que se apaga se entera más tarde |
| `oxhive-watch` | Mide cada 15 segundos, y los [avisos](70-every-day.md) | No vigila nadie, y la página lo dice |
| `oxhive-advice` | **Capacity** (capacidad): qué se va a agotar y qué no se usa | Esa página dice que no está |
| `oxhive-far` | Guarda las [copias de otros servidores](32-far-copies.md) | Sus copias fallan, y se vuelven a intentar |
| `oxhive-cluster` | Lo que acuerdan los nodos, por mayoría | Este nodo no cuenta en la mayoría |
| `oxhive-ha` | La [alta disponibilidad](62-high-availability.md) | Si dura más de unos segundos, sus máquinas protegidas terminan |

### Los servicios con privilegios

| Proceso | Qué hace | Mientras no está |
|---|---|---|
| `oxhive-net` | Las [redes](40-network-ideas.md), sus direcciones y sus reglas | Lo que estaba permitido sigue. No se da ninguna dirección, y no se puede cambiar ninguna red |
| `oxhive-box` | Los [contenedores](18-containers.md) | Los que están en marcha siguen. No se puede arrancar ni parar ninguno |
| `oxhive-shares` | Conecta las [unidades de red](21-locations.md) | Las que están conectadas siguen. No se conecta ninguna |
| `oxhive-volumes` | Los volúmenes de LVM y de ZFS | Los discos siguen. No se crea, no crece y no se borra ninguno |
| `oxhive-node` | Lee la salud de las unidades y los mensajes del sistema | Faltan en la página |
| `oxhive-folders` | Da [carpetas del nodo](17-folders-of-the-node.md) a las máquinas | Las que las tienen siguen |
| `oxhive-update` | Instala las [actualizaciones](71-updates.md) | No hay actualizaciones |

No están todos en todos los nodos: algunos solo arrancan cuando hacen falta.

### Los de cada máquina

| Proceso | Qué hace | Si termina |
|---|---|---|
| `qemu-system-…` | Es la máquina | Está apagada, como cuando se va la luz. Nada la vuelve a arrancar, salvo que esté protegida |
| `swtpm` | Su TPM, si tiene uno | El sistema de dentro pierde su TPM hasta que la máquina se apaga y se arranca |
| `oxhive-vm tpm-keeper` | Dos procesos que guardan lo que su TPM tiene que recordar, antes de que se le diga al sistema de dentro que está guardado | Si termina el que escribe, otro ocupa su sitio y no se nota nada. Si es el otro, lo mismo que con `swtpm` |
| `oxhive-vm guard` | Solo en las máquinas protegidas: termina la máquina si nadie renueva su permiso | La máquina termina con él, y arranca otra vez donde haya sitio |
| `virtiofsd` | Uno por cada carpeta del nodo que ve | La máquina sigue sin esa carpeta hasta que se apaga y se arranca |

Un contenedor tiene un proceso propio, `oxhive-box keep`, que guarda lo que escribe.

## Quién cuida de quién

Cuando termina un servicio, quien lo arrancó lo vuelve a arrancar. Si falla una y otra vez, la espera crece, y al final se marca como **failed** (falló) y solo se intenta de vez en cuando. A uno que no termina, pero tampoco responde, se le cambia por otro.

![Un servicio que termina se vuelve a arrancar en un momento. Si Oxhive se queda cerrado, una máquina corriente sigue, y una protegida termina](img/83-closed.svg)

Merece la pena recordar la excepción: una [máquina protegida](62-high-availability.md) tiene un permiso que su nodo renueva cada pocos segundos. Si no lo renueva nadie, la máquina termina antes de que otro nodo pueda arrancarla. Así que cerrar Oxhive un momento no le hace nada, y cerrarlo más tiempo lleva sus máquinas
a otro nodo, con un reinicio. Para un trabajo que dura más, usa el [mantenimiento](63-maintenance.md).

### Cuando se apaga el nodo

Entonces sí tienen que terminar las máquinas. Oxhive pide a cada una que se apague, como haría su botón de encendido, y la espera hasta 90 segundos, y 5 minutos a todas. Después, a las que quedan se les corta la corriente.
Cuando arranca el nodo, vuelven a arrancar las que se eligieron para arrancar con él.

## Dónde están las cosas

| Carpeta | Qué tiene |
|---|---|
| `/etc/oxhive` | Qué servicios arrancan, y sus opciones |
| `/var/lib/oxhive` | Los datos: usuarios, ajustes, las máquinas en `vms/`, los registros en `logs/` |
| `/var/lib/oxhive-net`, `/var/lib/oxhive-box`, `/var/lib/oxhive-shares` | Las redes, los contenedores y las unidades de red |
| `/usr/lib/oxhive` | Los programas |

No edites los archivos de `/var/lib/oxhive` con Oxhive en marcha. [Desastres](81-disasters.md) dice cuáles copiar.

## Qué puede ir mal

| Lo que se ve | Qué es | Qué hacer |
|---|---|---|
| La página no se abre, y las máquinas funcionan | `oxhive-vm` u `oxhive` | [La página no se abre](80-find-a-fault.md#1-la-página-no-se-abre) |
| Una página dice que su servicio no está | Ese proceso | **Nodes**, **Services**, y su registro en **Logs** (registros) |
| Un servicio se reinicia todo el tiempo | Falla en cada arranque | Las últimas líneas de su registro: `tail /var/lib/oxhive/logs/NAME.log` |
| `kill` o `killall` terminó una máquina | Era su QEMU | Arráncala. Lo que su sistema no había escrito se ha perdido |

> **Cuidado.** No cambies `KillMode=process` en el servicio de Oxhive. Con otro valor, `systemd` termina las máquinas cada vez que se reinicia el servicio.

## Pruébalo

**1.** Con una máquina de prueba en marcha, para Oxhive un minuto. ¿Qué funciona y qué no?

<details><summary>Respuesta</summary>

`systemctl stop oxhive`. La máquina responde, y su red también. La página no se abre, y nadie te avisaría de un fallo. Después de `systemctl start oxhive` la máquina está en la lista, en marcha, con el tiempo que llevaba. No lo hagas en un nodo con máquinas protegidas: arrancarían en otro.

</details>

**2.** La lista de quién está conectado a una red está vacía, y las máquinas se hablan. ¿Qué proceso miras?

<details><summary>Respuesta</summary>

`oxhive-net`. El switch y las reglas están en el kernel y siguen sin él. Lo que falta es quien da las direcciones y cuenta quién está: `systemctl status oxhive-net`.

</details>

**3.** Quieres actualizar QEMU, que viene con la distribución. ¿Reciben las máquinas el nuevo cuando se reinicia Oxhive?

<details><summary>Respuesta</summary>

No. Cada máquina sigue con el QEMU con el que arrancó. Recibe el nuevo cuando se apaga y se arranca, o cuando se mueve a un nodo que ya lo tiene, si los dos son compatibles: mira [Actualizaciones](71-updates.md).

</details>

## Para saber más

- [El proceso que vigila a los demás](../../../crates/oxhive-supervisor/README.md): sus esperas y sus opciones. En inglés.
- [Confinamiento](../../CONFINEMENT.md): a qué puede llegar del nodo una máquina, y a qué no. En inglés.
- [Registros](../../LOGS.md): quién escribe cada uno. En inglés.
- El capítulo siguiente, [Desde Proxmox y VMware](90-from-proxmox-and-vmware.md).
