<!-- made from 7dff64ec, text 2d5c1b033115 -->
# Proteger el nodo

[English](../55-hardening.md)

Al final de este capítulo solo estará abierto lo que tiene que estarlo, y sabrás qué protege a tus máquinas unas de otras y qué no. Necesitas [Oxhive instalado](01-install.md), y saber qué son [una dirección, un puerto](40-network-ideas.md) y [un cortafuegos](43-firewall.md).

## La idea

Quien tiene el nodo lo tiene todo: cada máquina, sus discos, los usuarios, las copias de seguridad que hay en él. Hay tres caminos para llegar ahí, y cada uno se cierra de una manera distinta:

| El camino | Lo que lo cierra |
|---|---|
| Por la red, hasta algo que escucha en el nodo | Pocos puertos abiertos, y solo para quien los necesita |
| Con la contraseña de una persona | [Un segundo factor](53-second-factor-and-passkeys.md), y [poco permiso para cada una](50-people-and-roles.md) |
| Desde dentro de una máquina que ya ha caído | Las paredes entre la máquina y el nodo |

El último es lo que aquí es distinto de cualquier otro servidor. Un servidor web al que atacan todos los días es una máquina tuya, en el mismo ordenador que tus facturas.

![Entre alguien dentro de una máquina y el nodo están la máquina, QEMU y las paredes de Oxhive](img/55-walls.svg)

### Lo que Oxhive cierra solo

- **La página solo escucha dentro del nodo** hasta que digas otra cosa, y lo que abres a los demás va cifrado.
- **Oxhive no funciona como root.** Es el usuario `oxhive`, sin privilegios, y solo puede escribir en su propia carpeta. Unos pocos servicios pequeños sí necesitan root, cada uno para una cosa: redes, contenedores, la salud de las unidades, actualizaciones. Los que solo necesitan algunas personas vienen desactivados.
- **Cada máquina está encerrada.** Su QEMU solo puede tocar sus propios discos. No puede abrir el archivo de otra máquina, ni arrancar un programa, ni ver los usuarios y las claves de Oxhive.

### Lo que no cierra

Es mejor saberlo que creer lo contrario:

- **Un fallo en el kernel o en KVM.** Las paredes las hace el kernel. Si falla, no hay ninguna. Es raro, existe en todos los hipervisores, y se corrige con actualizaciones.
- **Una máquina que se traduce.** La que es para otro procesador, o cualquiera en un nodo sin KVM. QEMU [no garantiza](https://www.qemu.org/docs/master/system/security.html) que su sistema se quede dentro. El confinamiento sigue sujetando su programa, pero es una pared menos: no pongas en ella algo de lo que no te fías.
- **Una máquina con NAT llega a lo que llega el nodo**, también a lo que solo escucha dentro del nodo. El paso 6 dice qué hacer.
- **El cortafuegos del nodo.** Quién puede entrar lo escribes tú. Oxhive solo puede cerrar programas enteros, de uno en uno y cuando tú lo dices, en [Cómo debería estar](74-how-the-node-should-be.md).
- **Quien es root en el nodo** puede hacerlo todo, y leer todo lo que no está cifrado.

### Lo que Oxhive cambia en el kernel

Un solo ajuste, y solo en un nodo donde una máquina se traduce o puede traducirse: uno sin KVM, o con el QEMU para otro procesador instalado. Cuando Oxhive arranca, deja que los programas que las piden tengan páginas grandes en su memoria compartida. Con eso, el QEMU de una máquina traducida nunca tiene memoria que escribe y ejecuta por la misma dirección, y no va más lento. El ajuste es de todo el ordenador, así que otros programas que pidan esas páginas también las tienen. `journalctl -u oxhive` dice cuándo se cambió, y esto enseña lo que hay ahora:

```sh
cat /sys/kernel/mm/transparent_hugepage/shmem_enabled
```

La palabra entre corchetes es la que está en uso. Si habías elegido otra que no fuera `never`, o tu configuración nombra este ajuste, Oxhive no lo toca. Para dejarlo como estaba y que siga así:

```sh
echo 'w /sys/kernel/mm/transparent_hugepage/shmem_enabled - - - - never' >/etc/tmpfiles.d/shared-pages.conf
systemd-tmpfiles --create /etc/tmpfiles.d/shared-pages.conf
```

Las máquinas traducidas siguen entonces igual de rápidas que antes, con un obstáculo menos para quien tome el control de su QEMU. Cuenta para cada una desde su próximo arranque.

## Un caso real: el nodo de la tienda

Hay un nodo en `192.0.2.10`. Quienes lo administran están en la oficina, `192.0.2.0/24`. Ten a mano un teclado y una pantalla la primera vez: un error en el cortafuegos o en SSH cierra la puerta detrás de ti.

### 1. Mira qué está abierto

En el nodo:

```sh
ss -ltnup
```

Mira la columna **Local Address:Port** (dirección local y puerto). `127.0.0.1` significa que solo llega el propio nodo. `0.0.0.0`, `*` y `[::]` significan todo el mundo. Estas son las puertas que Oxhive puede abrir a los demás, y ninguna está hasta que la pides:

| Puerto | Para qué es | Quién lo necesita |
|---|---|---|
| 22 TCP | SSH. Es del sistema, no de Oxhive | Quien administra el nodo |
| 8443 TCP | La página | Las personas |
| 8445 TCP | [Otros nodos](60-several-nodes.md) | Solo los otros nodos |
| 14790 UDP | [Redes entre nodos](42-networks-between-nodes.md) | Solo los otros nodos |
| 14794 UDP | [Acceso remoto](45-remote-access.md) | Internet |
| 8190 TCP | [Guardar las copias de otro servidor](32-far-copies.md) | Solo ese servidor |
| 80 TCP | La autoridad del [certificado](01-install.md#qué-certificado), si comprueba así | La autoridad |
| Los que publiques | Una [máquina](02-first-machine.md) o un [contenedor](18-containers.md) con NAT | Quien lo use |

En un nodo recién instalado solo está el 8443, y el puerto 68 de UDP si el nodo pide su dirección (DHCP). Cualquier otra cosa que escuche a todo el mundo no es de Oxhive. Pregúntate qué es, y si no la necesitas, quítala.

> **Conviene saber.** Con una máquina con NAT, `qemu-system-x86` aparece con muchos puertos UDP. Son las conversaciones de esa máquina con el exterior, y van y vienen.

### 2. Un cortafuegos en el nodo

`ufw` es el más sencillo. El orden importa: primero lo que se permite, y después activarlo.

```sh
apt update
apt install -y ufw
ufw default allow routed
ufw allow from 192.0.2.0/24 to any port 22,8443 proto tcp
ufw --force enable
ufw status verbose
```

La línea de `routed` deja pasar lo que **atraviesa** el nodo, que es el tráfico de tus máquinas. Quién puede hablar con quién ahí lo decide [el cortafuegos de Oxhive](43-firewall.md). Sin esa línea, `ufw` corta los contenedores con NAT y el [acceso remoto](45-remote-access.md).

Con otros nodos, escribe una línea más para cada uno, con su dirección, y con acceso remoto una para todo el mundo:

```sh
ufw allow from 192.0.2.11 to any port 8445 proto tcp
ufw allow from 192.0.2.11 to any port 14790 proto udp
ufw allow 14794/udp
```

Ahora pruébalo desde otro ordenador: la página se abre. Y desde uno que no es de la oficina, no.

### 3. SSH solo con clave

SSH está apagado hasta que lo [activas](01-install.md#una-terminal-en-el-nodo), y entonces `root` solo entra con una clave. Las contraseñas las prueban máquinas, de día y de noche. Una clave no se puede adivinar. Si alguien añade más usuarios al
nodo, cierra las contraseñas también para ellos. Primero comprueba que entras **con tu clave**, y mantén abierta esa sesión. Después:

```sh
printf 'PasswordAuthentication no\nPermitRootLogin prohibit-password\n' > /etc/ssh/sshd_config.d/10-keys.conf
sshd -t && systemctl reload ssh
sshd -T | grep -E '^(passwordauthentication|permitrootlogin)'
```

La última orden dice lo que SSH hace de verdad. `without-password` es que root necesita una clave:

```text
permitrootlogin without-password
passwordauthentication no
```

[How it should be](74-how-the-node-should-be.md) (cómo debería estar) hace lo mismo desde la página.

Entra desde otra ventana antes de cerrar la primera.

### 4. Actualizaciones del sistema

El kernel, QEMU y las bibliotecas son de Debian, y sus correcciones también. El nodo las instala solo, una vez al día: las de seguridad, y las de las revisiones de la misma versión, que traen las de QEMU. Mira que sea así:

```sh
apt-config dump | grep Periodic
```

```text
APT::Periodic "";
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
```

Te quedan dos cosas a ti. Un **kernel** nuevo cuenta desde el siguiente reinicio del nodo: [Mantenimiento](63-maintenance.md) dice cómo hacerlo sin parar las máquinas. Y un **QEMU** nuevo cuenta para cada máquina cuando se apaga y se arranca. Reiniciarla desde dentro no basta.

Oxhive se actualiza aparte: [Actualizaciones](71-updates.md).

### 5. Las paredes de las máquinas

Abre una máquina que esté en marcha. En su hardware hay una línea, **Confinement** (confinamiento):

| Dice | Significa |
|---|---|
| Full (completo) | Están todas las paredes |
| Partial (parcial) | Falta algo, y dice qué. Normalmente el kernel es anterior a Linux 6.2 |
| None (ninguno) | Está desactivado, o a esa máquina la arrancó una versión que no lo tenía |

Dice cómo estaba la máquina **cuando arrancó**. Después de cambiar algo, apágala y arráncala.

Por defecto Oxhive pone todas las paredes que ofrece el sistema. Si prefieres que una máquina no arranque a que arranque con menos, dilo. En `/etc/oxhive/oxhive.toml`, en el módulo `vm`:

```toml
args = ["serve", "--confinement", "required"]
```

```sh
systemctl restart oxhive
```

Las máquinas que están en marcha no lo notan.

Dos paredes dependen de cada máquina. **Virtual machines inside it** (máquinas virtuales dentro de ella), en **Edit**, está en **No** en una nueva: actívalo solo donde
un sistema tenga las suyas, porque abre a ese sistema una parte más del kernel del nodo. Solo puede activarlo
un administrador del nodo entero, y lo que copia o restaura otra persona llega con ello desactivado. Las máquinas de antes lo conservan activado, así que míralas. Y lo que tenía una
máquina al crearla no se puede sacar mientras está en marcha, de modo que su sistema no tiene nada que soltar. Lo que añades en marcha, sí: si una máquina es de alguien
de quien no te fías, ponle sus discos y sus tarjetas al crearla.

### 6. Máquinas que usan desconocidos

Una máquina con **NAT** sale a través de su QEMU, como si fuera un programa del nodo. Por eso llega también a lo que solo escucha dentro del nodo, en la dirección `10.0.2.2`.

Ahí está también la página de Oxhive. Nadie entra en ella sin una contraseña. Pero es una puerta que no debería estar para una máquina que visita todo Internet. Para esas:

1. Dales una tarjeta en [una red de Oxhive](41-networks-of-a-node.md), y ninguna con NAT.
2. En [el cortafuegos](43-firewall.md), deja que los demás lleguen solo al puerto que sirven, y no dejes que esa red llegue a las otras.
3. No pongas en ellas las contraseñas de las demás.
4. Si el procesador tiene Hyper-Threading, evita que dos máquinas usen a la vez las dos mitades de un núcleo: apágalo en la configuración del servidor, donde puede llamarse SMT. Un nodo lleno va más lento. También existe `"--cores-apart"`, pero el núcleo de Debian 13 no puede hacerlo: con el paso 5, las máquinas no arrancarían.

A los [contenedores](18-containers.md) los separa menos que a una máquina: comparten el kernel del nodo. Aquello de lo que no te fías va en una máquina.

### 7. Copias que quien entre no pueda borrar

Si alguien se hace con el nodo, se hace con las copias de seguridad que hay en él. Una copia [en otro ordenador](32-far-copies.md), con una clave que solo puede añadir, es lo único que no puede borrar. Es la línea más importante de este capítulo. [Después de un ataque](34-after-an-attack.md) dice qué hacer ese día.

### 8. Una unidad que alguien se lleva

Los discos de las máquinas son archivos. Si roban el ordenador o una unidad, o se tira sin borrarla, se pueden leer, salvo que estén cifrados. Hay dos maneras, y cada una cubre lo que no cubre la otra:

| | Qué cubre | Después de un reinicio |
|---|---|---|
| Cifrar una segunda unidad con LUKS, a mano, y poner en ella una [ubicación](21-locations.md). El instalador no cifra la del nodo | Todo lo que hay en esa unidad | Alguien escribe la contraseña cada vez que arranca el nodo |
| Cifrar los discos de una máquina, en Oxhive | Los discos de esa máquina, también en una [unidad de red](22-network-drives.md) que otros puedan leer | Lo que elijas aquí |

La segunda la hace desde la página un administrador de todo. Esta parte no se pulsó para el capítulo. Se leyó en el programa.

Primero, una vez en cada nodo, en su propia página:

1. En **Storage** (almacenamiento), debajo de las ubicaciones, en **Encrypted disks** (discos cifrados), pulsa **Set up…** (preparar).
2. En **What opens the disks after a restart** (qué abre los discos después de un reinicio), elige:

   | Los abre | Después de un reinicio | No protege de |
   |---|---|---|
   | **The TPM of this node** (el TPM de este nodo) | Sus máquinas arrancan solas | Quien se lleve el servidor entero |
   | **A passphrase** (una frase de contraseña) | Las máquinas con discos cifrados esperan hasta que alguien pulsa ahí **Open…** (abrir) y la escribe. Las demás arrancan | Quien se lleve el servidor mientras está encendido |
   | **A file** (un archivo) | Arrancan solas si el archivo está ahí, por ejemplo en una unidad USB | Quien se lleve también el archivo |

3. Pulsa **Show the recovery key** (mostrar la clave de recuperación). Imprímela o escríbela, guárdala lejos del nodo, y tecléala desde tu copia. No se vuelve a mostrar. Después, **Prepare** (preparar).

Todavía no se cifra nada. Eso se elige en cada máquina:

- **Una nueva**: marca **Encrypt the disk** (cifrar el disco) al crearla.
- **Una que ya tienes**: en su página, debajo de **Disks** (discos), pulsa **Encrypt…** (cifrar). Puede seguir en marcha. Tiene que haber sitio para otra copia de su disco más grande. No se puede cifrar una plantilla, ni una máquina que dependa de una, que tenga instantáneas o que tenga discos separados.

**Cómo saber que salió bien.** En la página de la máquina, cada disco dice "encrypted" (cifrado).

> **Cuidado.** Sin lo que abre el nodo y sin la clave de recuperación, los discos se pierden: nadie puede recuperarlos. No es la clave de recuperación de las copias de seguridad. **Check the recovery key…** (comprobar la clave de recuperación) prueba tu papel: hazlo hoy, y no el día en que la necesites.

A lo que renuncias, en esta versión:

- Una máquina cifrada no se puede mover a otro nodo, ni proteger con la [alta disponibilidad](62-high-availability.md), ni copiar a [otro sitio](33-another-site.md).
- No se puede suspender, ni tener una instantánea con su memoria, ni exportar, ni copiar mientras está en marcha. Con ella no se puede hacer una plantilla ni una copia enlazada.
- No hay un botón para volver atrás.
- Lo que había antes se quita, y no se borra de verdad. Puede que en esa unidad todavía se lean partes. Si eso importa, cifra la máquina, mueve sus discos a una unidad que nunca los tuvo abiertos, y destruye la antigua o bórrala por completo.
- **Sus copias de seguridad están abiertas si su carpeta no está cifrada.** La página avisa de ello. [Cífralas](30-backups.md#cifradas) también.
- Los nombres y los ajustes de las máquinas, su TPM, y lo que el nodo escribe en su memoria de intercambio no se cifran. El instalador no cifra la unidad del nodo.

## La lista

Para el primer día, y para volver a leerla dos veces al año:

| | Cómo verlo |
|---|---|
| Solo están abiertos los puertos necesarios, y solo para quien los necesita | `ss -ltnup` y `ufw status` |
| La página no está abierta a Internet. Desde fuera, [acceso remoto](45-remote-access.md) | Desde un teléfono sin wifi |
| Las redes propias y los contenedores están desactivados, si nadie los usa | [Los tres puntos](18-containers.md#prepara-el-nodo) de **Networks** (redes) y de **Container images** (imágenes de contenedor) los desactivan |
| SSH está apagado, o solo entra con clave | `systemctl is-active ssh`, y `sshd -T` |
| Cada persona tiene su propio usuario, y nadie tiene más de lo que necesita | **Users** (usuarios), y **Access from** (acceso desde) |
| Todos los administradores tienen un segundo factor | **Users**, columna **Second factor** (segundo factor). [**Sign-in rules…**](53-second-factor-and-passkeys.md#exigirlo) lo exige |
| Una sesión que nadie usa termina | **Users**, **Sign-in rules…**. Un nodo de antes de que existieran tiene **Never** (nunca) |
| Los tokens tienen un final, y lo mínimo que necesitan | **My account** (mi cuenta) de cada uno |
| El sistema se actualiza solo, y el nodo se ha reiniciado desde el último kernel | **How it should be** (cómo debería estar), **Kernel in use** y **QEMU of the machines** |
| Las máquinas dicen **Confinement** Full | En el hardware de cada una |
| Las máquinas que visitan desconocidos están en su propia red, sin NAT | **Networks** (redes), y la tarjeta de cada una |
| Hay una copia de las copias de seguridad en otro ordenador, con una clave que solo añade, y está cifrada | **Backups** (copias de seguridad) |
| La clave de recuperación de las copias no está en el nodo | En papel, o en tu gestor de contraseñas |
| [El registro de auditoría](54-audit.md#enviarlo-a-otro-ordenador) se envía a otro ordenador, o se guarda fuera del nodo [una línea de él](54-audit.md#demostrarlo-más-tarde) | **Audit** dice a dónde se envía |
| Los discos de las máquinas que importan están cifrados, si alguien pudiera llevarse el ordenador o una unidad | En la página de una máquina, sus discos dicen "encrypted" |
| La clave de recuperación de los discos cifrados se ha probado, y no está en el nodo | **Storage**, **Encrypted disks** |

## Todos los ajustes

| Opción del módulo `vm` | Qué hace | Si no dices nada |
|---|---|---|
| `--confinement available` | Pone todas las paredes que ofrece el sistema | Esta |
| `--confinement required` | Una máquina no arranca si falta una. Las que están en marcha siguen | |
| `--confinement off` | Ninguna. Solo para averiguar si las paredes son la causa de un fallo | |
| `--cores-apart` | Dos máquinas nunca usan a la vez las dos mitades de un núcleo. El núcleo de Debian 13 no puede hacerlo | Pueden hacerlo |

Para los discos cifrados, en **Storage**, **Encrypted disks**:

| Botón | Qué hace |
|---|---|
| **Set up…** | Prepara el nodo. Una vez |
| **Open…** | Abre los discos después de un reinicio, con la frase de contraseña o con la clave de recuperación |
| **How they are opened…** (cómo se abren) | Cambia entre el TPM, una frase de contraseña y un archivo. Las máquinas siguen en marcha |
| **Check the recovery key…** | Dice si tu copia es correcta |
| **Another recovery key…** (otra clave de recuperación) | Crea una nueva. La de antes sigue abriendo las copias de una unidad que alguien hiciera antes |
| **A drive of another node…** (una unidad de otro nodo) | Lee los discos de una unidad cuyo nodo se perdió, con la clave de recuperación de ese nodo. Añádela antes como ubicación. Después se importan en **Images** (imágenes) |

Lo demás está en su propio capítulo: `--https` y los certificados en [Instalarlo](01-install.md), `--audit-mib` y `--audit-days` en [Auditoría](54-audit.md), el proxy de delante en [quién puede hacer qué](../../ACCESS.md#behind-a-proxy), el puerto para los otros nodos en [Varios nodos](60-several-nodes.md).

En la API, `GET /vms/{id}` dice en `confinement` el `level` (`full`, `partial` o `none`) y en `missing` lo que falta.

## Qué puede ir mal

| Lo que ves | Qué significa | Qué hacer |
|---|---|---|
| Después de `ufw enable`, la página no se abre | Tu ordenador no está en la red que escribiste | Desde el teclado del nodo, `ufw allow from YOUR_ADDRESS to any port 22,8443 proto tcp`, con tu dirección |
| Después de `ufw enable`, los contenedores no tienen Internet | `ufw` corta lo que atraviesa el nodo | `ufw default allow routed` |
| `ufw` está activado, y no se oye a otro nodo | Falta 8445 TCP o 14790 UDP | Las líneas del paso 2, en los dos nodos |
| "Permission denied (publickey)" (permiso denegado) | SSH ya no acepta contraseñas, y tu clave no está en el nodo | Desde el teclado, añade tu clave pública a `/root/.ssh/authorized_keys` |
| **Confinement** Partial | Un kernel anterior, o un QEMU que se compiló sin su propio filtro | Actualiza el sistema, reinicia el nodo, y apaga y arranca la máquina |
| **The encrypted disks are closed** (los discos cifrados están cerrados) | El nodo se reinició, y nadie los ha abierto, o no está su TPM o su archivo | **Storage**, **Open…**. La clave de recuperación también los abre |
| Una máquina no arranca con `required` | Falta una pared, y el mensaje dice cuál | Lo mismo. Mientras tanto, `available` |

## Pruébalo

**1.** La página está en el puerto 8443 de todas las direcciones del nodo, y delante hay un router. ¿Está abierta a Internet?

<details><summary>Respuesta</summary>

Solo si el router envía ese puerto al nodo, o si el nodo tiene una dirección de IPv6 a la que se llega desde fuera. No lo supongas: pruébalo con un teléfono sin wifi.

</details>

**2.** Alguien entra en el servidor web de la tienda, que tiene una tarjeta con NAT, y se hace su administrador. ¿Qué tiene, y qué no tiene?

<details><summary>Respuesta</summary>

Tiene esa máquina y lo que hay en ella. No tiene los discos de las demás ni el nodo. Pero por NAT llega a todo lo que llega el nodo: la impresora, los otros ordenadores de la oficina, la página de Oxhive. En una red propia, con reglas, no llegaría a nada.

</details>

**3.** Haz el paso 1 en tu nodo. ¿Hay una línea con `0.0.0.0` que no sabes explicar?

<details><summary>Respuesta</summary>

La última columna dice el programa. `dpkg -S` con la ruta de ese programa dice de qué paquete viene.

</details>

## Para saber más

- [Confinamiento de las máquinas](../../CONFINEMENT.md): cada pared, y lo que se prueba contra ella. En inglés.
- [El paquete](../../../packaging/README.md), con lo que puede hacer cada servicio. En inglés.
- [Protección de los datos](../../PROTECTION.md), para copias que no se pueden borrar. En inglés.
- [Cómo debería estar el nodo](74-how-the-node-should-be.md): la página que mira SSH, las actualizaciones y los programas abiertos, y los repara.
