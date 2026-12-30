<!-- made from 436c6f2b, text bab2111c873c -->
# Cómo debería estar el nodo

[English](../74-how-the-node-should-be.md)

Al final de este capítulo sabrás si el sistema que hay debajo de Oxhive está bien puesto: su reloj, quién entra por SSH, qué responde a la red. Lo corregirás desde la página, viendo antes el cambio exacto, y sin quedarte fuera. Necesitas
[Oxhive instalado](01-install.md), y saber qué son [una dirección y un puerto](40-network-ideas.md). [Proteger el nodo](55-hardening.md) hace a mano una parte de esto, y dice por qué.

Las imágenes son de un nodo con dos cosas que no están bien. Una [prueba](../../../packaging/trial/setup.py) hace los cambios de SSH, del cortafuegos y de la zona horaria con el servicio real y un SSH real, también cuando nadie los confirma. Las dos tarjetas tienen [su propia prueba](../../../packaging/trial/way.py). Los servidores de nombres, KSM y la definición se leyeron en el programa.

## La idea

Un nodo es un ordenador con Linux, y Oxhive funciona encima. Si su reloj va mal, o cualquiera puede probar contraseñas por SSH, las máquinas están en peligro aunque el propio Oxhive esté bien. Nadie vuelve a mirar esas cosas después del primer día.

La página **How it should be** (cómo debería estar) las mira por ti. De cada una dice cómo está, cómo debería estar, desde cuándo es distinta y por qué importa. No hay una nota sobre cien. Y **no repara nada sola**: quizá alguien la cambió a propósito.

Cuando sí quieres reparar algo, esto es lo que pasa:

![Ves el cambio exacto y lo aceptas. El nodo apunta cómo estaba, lo hace y espera. Si confirmas que funciona, se queda. Si no lo hace nadie en 3 minutos, se deshace](img/74-change.svg)

La espera es para los cambios que pueden cerrar la puerta detrás de ti: SSH, el cortafuegos, los servidores de nombres y las tarjetas. Si te quedas fuera, no puedes confirmar. Así que no haces nada, y la puerta se abre otra vez sola.

## Un caso real: un nodo con dos cosas que corregir

### 1. Mira

Tienes que ser administrador de todo. Abre **Nodes** (nodos), y su pestaña **How it should be**.

![Dos cosas son distintas: se puede entrar por SSH con una contraseña, y el programa old-shop está abierto a la red. Las actualizaciones no se saben, y el resto está como debería](../img/74-page.png)

Lo que es distinto está arriba. **Overview** (resumen) también lo dice: "2 things of the node are not as they should be" (2 cosas del nodo no están como deberían).

| Estado | Qué significa |
|---|---|
| **Differs** (es distinto) | No está como debería. **Since** (desde) es desde que se vio así por primera vez |
| **Not known** (no se sabe) | No se pudo leer, y **Details** (detalles) dice por qué. No es ni bueno ni malo. En la imagen son las actualizaciones: solo se miran si el sistema es Debian |
| **Kept so** (se deja así) | Es distinto, y alguien decidió que se queda, con un motivo |
| **As it should** (como debería) | Nada que hacer |

**Details** tiene el porqué de cada cosa. Léelo antes de reparar: quizá descubras que está así a propósito.

### 2. Desactiva las contraseñas de SSH

Primero comprueba que entras con tu clave, desde tu ordenador. Deja abierta esa conexión. Después pulsa **Repair…** (reparar) en "Entering by SSH with a password" (entrar por SSH con una contraseña):

![La reparación: un archivo nuevo de tres líneas, SSH vuelve a leer sus ajustes, ana tiene una clave y puede ser root, y 3 minutos para confirmarlo](../img/74-repair.png)

- En verde está lo que se escribe, línea a línea. Aquí es un archivo nuevo. No se cambia ningún archivo tuyo.
- Debajo está lo que hay que saber antes. La primera línea dice quién puede seguir entrando con una clave y cuidar del nodo. Si no estás ahí, para.
- **Time to confirm it** (tiempo para confirmarlo) va de 3 a 15 minutos.

Si tienes un [segundo factor](53-second-factor-and-passkeys.md), se pide aquí. Pulsa **Make this change** (hacer este cambio).

### 3. Demuestra que puedes entrar, y confirma

![Un cambio espera: se deshace solo en 2:59. Debajo, los botones It works: keep it, y Undo it now](../img/74-waiting.png)

La página sigue respondiendo, pero eso no dice nada de SSH. Abre **otra** conexión por SSH, sin cerrar la primera. Si te deja entrar, pulsa **It works: keep it** (funciona: dejarlo). Si no, pulsa **Undo it now** (deshacerlo ahora), o espera.

No se puede cambiar nada más mientras un cambio espera.

**Cómo saber que salió bien.** La línea dice **As it should**, y "Not possible: only with a key" (no es posible: solo con una clave). Debajo de **Changed from here** (cambiado desde aquí) hay una línea, SSH, con **Undo…** (deshacer).

### 4. Cierra un programa que nadie usa desde fuera

`old-shop` es un programa de este nodo que alguien dejó ahí hace años. Responde a toda la red en el puerto 8099. Pulsa **Repair…**. Dice lo que se pierde: nadie llega ya a él desde fuera del nodo, ni desde sus máquinas y contenedores. Dentro del nodo sigue respondiendo, y lo que ya está conectado sigue conectado.

Este cambio también te espera. Antes de confirmar, prueba todo lo demás que uses de este nodo.

Lo que se cierra es ese programa en ese puerto, y no el puerto para todos. Si mañana otro programa toma el puerto 8099, no está cerrado, y la página te lo dice.

> **Cuidado.** Esto no dice quién puede entrar. Solo cierra programas enteros, y nunca ofrece los de Oxhive ni SSH. Para dejar entrar solo a la oficina, necesitas [un cortafuegos en el nodo](55-hardening.md#2-un-cortafuegos-en-el-nodo). Si está `ufw` u otro, los programas abiertos son aquí **Not known**, y no se ofrece nada: decídelo en ese cortafuegos.

### 5. O di que está así a propósito

Quizá la impresora de la oficina necesita `old-shop`. Entonces abre **Details**, pulsa **Keep it so…** (dejarlo así) y escribe el motivo. Ya no cuenta como distinto. Quien mira ve el motivo, y en **Details** quién lo decidió y cuándo.

Es solo para como está hoy. Si el programa abre otro puerto, se vuelve a decir. **Tell it again** (volver a decirlo) retira lo que decidiste.

## La zona horaria

Un sistema empieza en UTC, que no es la hora de ningún sitio. Si pediste las copias de seguridad a partir de las 22:00, pueden empezar a mitad de tu día. Por eso dice "UTC, chosen by nobody" (UTC, no la eligió nadie) hasta que eliges. Si tu sitio usa de verdad UTC, elige UTC.

1. En "Time zone" (zona horaria), pulsa **Change…** (cambiar).
2. En **City or country** (ciudad o país), escribe los tuyos. Cada respuesta tiene la hora que es allí ahora.
3. Lee lo que pasa con las copias de seguridad, y pulsa **Change the time zone** (cambiar la zona horaria).

No se para ninguna máquina, y este cambio no espera a que lo confirmen. Las máquinas mantienen su propia hora, y [cada regla](73-rules.md) la zona que se eligió para ella. La página muestra las demás horas según el reloj de tu ordenador.

El reloj en sí es otra línea, "The clock" (el reloj). Si ningún servidor lo mantiene en hora, **Overview** lo dice antes que lo demás. Con una hora equivocada, fallan los certificados y los códigos del segundo factor.

## Lo que decide tu sitio

La mayor parte es igual para todos. Tres cosas son tuyas, y están en **Definition…** (definición):

| | Qué es |
|---|---|
| **Servers of time** (servidores de hora) | Con los mismos en todos los nodos, están de acuerdo en la hora. Vacío son los que hay |
| **Servers of names (DNS)** (servidores de nombres) | A quién pregunta el nodo la dirección de un nombre. Vacío son los que hay |
| **Equal memory kept once (KSM)** (la memoria igual se guarda una vez) | Si dos máquinas tienen lo mismo en la memoria, el nodo lo guarda una vez. Ahorra memoria y cuesta procesador, y una máquina puede averiguar qué tiene otra. No lo actives si no confías en todas |

Debajo, marca los otros nodos que reciben lo mismo. **Save** (guardar) no cambia nada en el sistema. Cada nodo dice después qué es distinto, y se repara allí. Los motivos de lo que se deja así, y la zona horaria, son de cada nodo.

Después de cambiar los servidores de nombres, el nodo busca los nombres que necesita: de dónde vienen sus actualizaciones, sus servidores de hora y los nodos con los que está [emparejado](60-several-nodes.md). Si no encuentra uno que antes encontraba, todo se vuelve a poner como estaba enseguida.

## Dos tarjetas para el camino al nodo

Si se rompe la tarjeta o el cable por los que llegas al nodo, no llegas a él. Debajo de la lista, **The way to the node** (el camino al nodo) dice qué tarjeta es. Con otra tarjeta libre, **Use two cards…** (usar dos tarjetas) une las dos:

- **One, and the other waits** (una, y la otra espera). El switch no necesita ajustes. Conecta las dos a la misma red.
- **Both at once (LACP)** (las dos a la vez). El switch necesita los dos puertos en un grupo antes de que empieces.

La dirección del nodo no cambia. Esto se confirma desde otro ordenador, en la dirección del propio nodo. En un clúster, dice antes qué les pasaría a las máquinas protegidas, y ofrece **Empty this node first…** (vaciar antes este nodo). [La página técnica](../../NETWORKS-NODE.md) (en inglés) tiene cada caso. **Go back to one card…** (volver a una tarjeta) lo deshace.

## Vuelve atrás

**Undo…**, debajo de **Changed from here**, deja una cosa como estaba antes del **primer** cambio que se hizo desde aquí. También muestra el cambio exacto, y el botón es **Put it back** (volver a ponerlo). En los servidores de nombres y las dos tarjetas, la vuelta atrás también espera a que la confirmes. En el cortafuegos, abre todo lo que se cerró desde aquí, y no solo el último programa.

Y desde la consola del nodo, si no llegas a la página:

```sh
/usr/lib/oxhive/oxhive-keeper undo
/usr/lib/oxhive/oxhive-keeper look
/usr/lib/oxhive/oxhive-keeper log
```

La primera deshace el cambio que espera una confirmación. La segunda muestra cómo está el nodo. La tercera, todo lo que se cambió, con quién lo pidió.

Todo esto lo hace un servicio pequeño, `oxhive-keeper`. Está aparte del resto de Oxhive porque tiene los permisos de root. Solo puede hacer los cambios de esta página, reiniciar el nodo o apagarlo, y activar y desactivar las [redes](41-networks-of-a-node.md#la-primera-vez) y los [contenedores](18-containers.md#prepara-el-nodo). Cierra programas solo mientras funciona: si lo paras, lo que cerró está abierto otra vez.

## Todo lo que se mira

| Cosa | Debería | Desde aquí |
|---|---|---|
| **Time** (hora) | Estar en hora con un servidor, y con los servidores de tu definición | Se repara, si es `systemd-timesyncd` quien mantiene la hora. Con `chrony` u otro, solo se mira |
| **Time**, la zona | Ser la de tu sitio, elegida por alguien | Se cambia en cualquier momento |
| **Name and DNS** (nombre y DNS) | Tener el mismo nombre ahora y después de un reinicio. Al menos un servidor de nombres, o los de tu definición | Los servidores, si se usa `systemd-resolved`. El nombre no |
| **SSH** | No entrar nadie con una contraseña. Root solo con una clave, o de ninguna manera | Se repara |
| **Updates of Debian** (actualizaciones de Debian) | Instalarse solas las correcciones de tu versión de Debian: las de seguridad y las de sus revisiones, que traen las de QEMU. Nunca otra versión. El nodo no se reinicia solo | Se repara, si `unattended-upgrades` está instalado |
| **Kernel** | Estar listo KVM. KSM, como decidiste. El nodo usa el kernel más nuevo que está instalado, y cada máquina el QEMU que está instalado. Ningún fallo conocido del procesador está abierto. `runc`, que arranca los contenedores, es el último que ofrece tu versión de Debian | Solo KSM. Para lo demás, **Details** dice qué reiniciar, qué máquinas, o qué mirar en el firmware |
| **Certificate** (certificado) | Ser válido, y renovarse a tiempo | En su página, con **Open certificate** (abrir el certificado) |
| **Services** (servicios) | Estar activados tres de Oxhive: el que apaga las máquinas en orden, el que lee las unidades y el de las actualizaciones. Los antiguos sin cifrado, como `telnet`, desactivados | Se repara |
| **Firewall of the node** (cortafuegos del nodo) | Responder a la red solo Oxhive y SSH | Cada programa se cierra por separado |
| **Way to the node** (camino al nodo) | Si usas dos tarjetas, las dos con cable | **Use two cards…** |
| **Users of the system** (usuarios del sistema) | No haber nadie más que sea root con otro nombre, ni nadie sin contraseña. También dice quién puede ser root | No. Los usuarios del sistema son tuyos |

El nodo mira cada cuarto de hora, y cuando alguien abre la página.

Una actualización no se usa solo por estar instalada. **Kernel in use** (kernel en uso) sale distinto hasta que el nodo se reinicia, y **QEMU of the machines** (QEMU de las máquinas) hasta que cada máquina se apaga y se arranca desde
la página, o se lleva a un nodo que está al día. **Known faults of the processor** (fallos conocidos del procesador) repite lo que Linux dice de ellos. Sin el microcódigo del fabricante, o con un firmware antiguo del servidor, algunos
siguen abiertos.

**runc, which starts the containers** (runc, que arranca los contenedores) sale distinto cuando hay uno más nuevo para tu sistema y no está instalado. **Details** tiene la orden. No aparece si el nodo no tiene `runc`.

## Todas las funciones

| En la página | Qué hace | En la API |
|---|---|---|
| **Details** | Por qué importa, desde cuándo, y por qué no se puede reparar desde aquí | `GET /setup` |
| **Repair…**, **Make this change** | Muestra el cambio exacto, y lo hace | `POST /setup/show`, `POST /setup/make` |
| **It works: keep it** | Confirma el que espera | `POST /setup/confirm` |
| **Undo it now** | Deshace el que espera | `POST /setup/drop` |
| **Keep it so…** | Se queda como está hoy, con un motivo de hasta 300 letras | `PUT /setup/kept/{point}` |
| **Tell it again** | Lo retira | `DELETE /setup/kept/{point}` |
| **Change…** | La zona horaria | Lo mismo que **Repair…** |
| **Definition…** | Lo que decide tu sitio | `PUT /setup/definition` |
| **Undo…**, **Put it back** | Como estaba antes del primer cambio | `POST /setup/back/show`, `POST /setup/back` |

Todo es para un administrador de todo. Los cambios se hacen y se deshacen en el navegador: un token no puede. Para otro nodo, elígelo arriba, en **Node** (nodo). Todo está en [el registro de auditoría](54-audit.md).

## Cuando algo no va bien

| Dice | Qué significa, y qué hacer |
|---|---|
| "SSH: nobody confirmed the change in time, so it was undone" (SSH: nadie confirmó el cambio a tiempo, así que se deshizo) | Está como antes. Si podías entrar, hazlo otra vez y confírmalo. Si no podías, mira antes tu clave |
| "It is not repaired from here: only ana can enter and look after the node, with a password, and there is no key that sshd would accept. …" (no se repara desde aquí: solo ana puede entrar y cuidar del nodo, con una contraseña, y no hay ninguna clave que sshd aceptaría) | Sin contraseñas no entraría nadie. Añade tu clave pública a `~/.ssh/authorized_keys` en el nodo, entra con ella, y vuelve |
| "The node is not as when this change was shown. Look at it again" (el nodo no está como cuando se mostró este cambio; míralo otra vez) | Algo cambió desde que abriste la ventana. No se hizo nada |
| "… is still not as it should be (…): something else in the node decides it" (sigue sin estar como debería: lo decide otra cosa del nodo) | Otro archivo dice lo contrario y cuenta más. Todo se volvió a poner como estaba. Busca ese archivo |
| "Another change waits for somebody to confirm it. Confirm it or undo it first" (otro cambio espera a que alguien lo confirme; confírmalo o deshazlo antes) | De uno en uno |
| "… was written by somebody else, and it is where Oxhive would write" (lo escribió otra persona, y está donde escribiría Oxhive) | Hay un archivo con ese nombre que no es de Oxhive. Míralo, y muévelo si no lo necesita nadie |
| "Somebody changed … after Oxhive did, so it is not touched" (alguien cambió … después de Oxhive, así que no se toca) | Ya no se deshace desde aquí. Hazlo a mano |
| "it listens at TCP 8099, and the node has other rules (…) that may close it. Decide it there" (escucha en TCP 8099, y el nodo tiene otras reglas que quizá lo cierran; decídelo allí) | Hay otro cortafuegos, como `ufw`. Decídelo allí |
| "… cannot be written yet by the service that repairs" (el servicio que repara todavía no puede escribirlo) | Se instaló un programa hace un momento. Espera medio minuto y prueba otra vez |
| "Nobody looks at how the node is set up" (nadie mira cómo está puesto el nodo) | El servicio está desactivado. La página tiene la línea que lo arranca: `systemctl enable --now oxhive-keeper` |

## Pruébalo

**1.** Desactivas las contraseñas de SSH, y en ese momento se va la luz de tu casa. Nadie lo confirma. ¿Cómo está el nodo diez minutos después?

<details><summary>Respuesta</summary>

Como antes: con contraseñas. No depende de tu navegador. Pasados 3 minutos el nodo lo deshace solo. Si también se fue la luz del nodo, se deshace cuando el nodo vuelve.

</details>

**2.** La página dice que un programa llamado `cups` está abierto a la red. ¿Qué haces primero?

<details><summary>Respuesta</summary>

Averigua qué es, antes de pulsar nada. Es el que imprime. Si el nodo no imprime, lo mejor es quitarlo. Si solo lo necesitas dentro del nodo, **Repair…**. Si otros ordenadores imprimen a través de él, **Keep it so…**, con ese motivo.

</details>

**3.** Tienes tres nodos y quieres los mismos servidores de hora en todos. ¿Cuántas veces pulsas **Repair…**?

<details><summary>Respuesta</summary>

Tres, una en cada nodo. La definición se guarda una vez, con los otros dos marcados, pero solo dice cómo debería estar. Cada reparación se ve y se acepta en su nodo.

</details>

## Para saber más

- [Cómo debería estar el nodo](../../SETUP.md), en la página técnica: cómo se hace cada cambio, y qué puede hacer el servicio. En inglés.
- [Proteger el nodo](55-hardening.md): lo mismo con órdenes, y lo que esta página no mira.
- [El camino al nodo](../../NETWORKS-NODE.md), para las dos tarjetas. En inglés.
- Cuando algo ya ha fallado: [Encontrar un fallo](80-find-a-fault.md).
