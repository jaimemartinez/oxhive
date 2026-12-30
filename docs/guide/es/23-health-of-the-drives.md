<!-- made from 82b1d4fd, text a28479f1b003 -->
# La salud de las unidades

[English](../23-health-of-the-drives.md)

Al final de este capítulo sabrás cómo está cada unidad del nodo, recibirás un aviso cuando una empiece a fallar, y la cambiarás sin perder ninguna máquina. Necesitas
[Ubicaciones](21-locations.md), y [copias de seguridad](30-backups.md) en otro lugar.

## Lo que cuenta una unidad

Las unidades no siempre se rompen en un instante. Un disco duro encuentra un sector que ya no puede leer, y usa uno de repuesto. Una unidad de estado sólido cuenta lo que se ha escrito en ella, y sabe para cuánto se fabricó.
Casi todas anotan estas cosas, y se las dicen a quien pregunta. En las unidades SATA y SAS esto se llama **SMART**, y NVMe tiene su propia página.

También dan un veredicto sobre sí mismas, "pasa" o "falla". Por sí solo sirve de poco: hay unidades con sectores que nadie puede leer y que siguen pasando. Por eso Oxhive solo dice que una unidad está bien si da su veredicto **y** sus contadores, y ninguno de ellos dice lo contrario.

![Cuatro estados: bien, nada que hacer. Desgastada, compra otra. A punto de fallar, haz ahora una copia y cámbiala. No se sabe, lee el motivo](img/23-states.svg)

El cuarto estado es el más importante de entender. **Not known** (no se sabe) no es ni bueno ni malo. Significa que nadie pudo preguntarle a la unidad, y dice por qué.

> **Cuidado.** Una unidad también puede morir sin decir nada. Esto te da tiempo en muchos casos, no en todos. Lo que protege tus datos es una [copia de seguridad](30-backups.md) en otra unidad.

## Quién las mira

Oxhive no tiene permiso para preguntar a las unidades. Lo hace un pequeño servicio, que solo las lee, y está en marcha desde el primer día. Si la página dice **Nobody looks at the drives** (nadie mira las unidades), está parado. Arráncalo:

```sh
systemctl enable --now oxhive-node
```

Las unidades se leen cada diez minutos, así que dale ese tiempo.

## Míralas

1. En **Storage** (almacenamiento), abre la pestaña **Drives** (unidades). Arriba están las que te necesitan.
2. **On it** (en ella) dice qué almacenamiento hay en cada unidad. Es lo que está en juego.
3. **Details** (detalles) tiene su número de serie, su temperatura, su edad y sus contadores.

![La página Drives, con una unidad a punto de fallar, una desgastada, una de la que no se sabe y una bien, y lo que hay en cada una](../img/23-drives.png)

En la imagen, las columnas **Life used**, **Running for** y **Size** son la vida gastada, el tiempo en marcha y el tamaño.

Apunta hoy el número de serie de cada unidad, y en qué bahía de la caja está. El día que falle una puedes tener varias iguales delante, y es fácil sacar la que no es.

### Qué pone a una unidad en cada estado

| Estado | Cuándo |
|---|---|
| **Wearing out** (desgastada) | Tiene sectores que no puede leer, o errores que no pudo corregir. Sustituyó 50 sectores o más. Gastó el 90% de su vida. La temperatura de una NVMe está fuera de sus límites |
| **About to fail** (a punto de fallar) | Lo dice ella. Un contador está por debajo del límite de su fabricante. A una NVMe casi no le queda espacio de repuesto, ya no es fiable, solo se deja leer, o su memoria ya no está protegida de los cortes de luz |

Menos de 50 sectores sustituidos se muestran y no son una alarma: muchas unidades viven años con algunos. Lo que importa es si siguen creciendo. Apunta el número, y vuelve a mirarlo dentro de una semana.

## Cuando una empieza a fallar

Lo ves en la parte de arriba de la página, y entre los [avisos](70-every-day.md), que pueden llegarte por correo.

1. Mira **On it**, **Machines** (máquinas) y **Containers** (contenedores).
2. Haz una copia de esas máquinas con **Back up now** (hacer una copia ahora), en un lugar que no sea esa unidad.
3. **Move what is on it…** (mover lo que hay en ella) abre la lista de discos, para llevarlos a [otra ubicación](21-locations.md#mueve-un-disco). Las máquinas siguen en marcha. La lista tiene las 8 máquinas con los discos más grandes de ahí. Si hay más, ábrela otra vez cuando esos se hayan movido: las siguientes ocupan su lugar. Si hay varias ubicaciones en la unidad, abre la primera: las demás están en [Ubicaciones](21-locations.md). Los contenedores y sus volúmenes no se mueven desde ahí: [restáuralos desde su copia](18-containers.md#8-el-camino-de-vuelta) en otro lugar.
4. Si la carpeta de datos está en esa unidad, no basta con mover los discos. Tiene los ajustes de las máquinas, y a menudo el sistema del nodo. Prepara otro nodo, u otra unidad, y [restaura](31-restore.md) allí.
5. Cuando ya no quede nada en ella, cámbiala. Mira dos veces su número de serie.

Si es una de [las unidades del sistema](28-the-drives-of-the-system.md) y hay dos, el nodo sigue con la otra, y la página la cambia paso a paso. Si la unidad era la mitad de otro espejo, ese espejo también sigue. Cámbiala con las herramientas de quien hizo el espejo: `mdadm`, ZFS o la controladora.

No empieces pruebas largas en una unidad que está fallando. La hacen trabajar mucho, y puede que no lo aguante. Saca antes los datos.

## Qué puede ir mal

**It does not offer SMART, or something in between hides it, such as a RAID controller or a USB case.** (No ofrece SMART, o algo que hay en medio lo oculta, como una controladora RAID o una caja USB.) La unidad está detrás de algo que no deja pasar la pregunta. Mírala con el programa de la controladora. Oxhive no avisará de ella.

**It is a drive given by a hypervisor. The health of the real one is only known there.** (Es una unidad que da un hipervisor. La salud de la de verdad solo se sabe allí.) Tu nodo es a su vez una máquina virtual. Mira las unidades del ordenador que hay debajo.

**smartctl, which reads this kind of drive, is not installed. It is in the package smartmontools.** (smartctl, que lee este tipo de unidad, no está instalado. Está en el paquete smartmontools.) Instálalo, como arriba.

**Its SMART is turned off. Turn it on with smartctl --smart=on, or in the firmware of the node.** (Su SMART está desactivado. Actívalo con smartctl --smart=on, o en el firmware del nodo.) Oxhive no lo activa, porque no escribe nada en las unidades.

**It is asleep, and it is not woken up only to look at it.** (Está dormida, y no se la despierta solo para mirarla.) Se muestra como estaba la última vez. Es normal en una unidad para copias que se usa una vez al día.

**It does not answer. A drive that hangs is often about to fail.** (No responde. Una unidad que se cuelga suele estar a punto de fallar.) Tómalo como si dijera **About to fail**.

**It only says that it passes its own check, without its counters. That is not enough to call it good.** (Solo dice que pasa su propia comprobación, sin sus contadores. Eso no basta para decir que está bien.) Desde aquí no se puede saber más.

**It lost its power without notice 7 times** (perdió la corriente sin aviso 7 veces), u otro número. No es un fallo de la unidad. Mira el cable, y si el nodo se apaga como debe.

**The health of the drives is not known.** (No se sabe la salud de las unidades.) El servicio no responde. `journalctl -u oxhive-node -n 50 --no-pager` dice por qué.

Un aviso termina solo después de una hora sin el problema. También termina cuando la unidad ya no está: una que cambiaste y una que murió se ven igual desde aquí. La ubicación que estaba en ella tiene su propio aviso.

## Pruébalo

**1.** Mira tus unidades y haz una tabla con su nombre, su número de serie, su bahía y su edad. ¿Cuál cambiarías primero?

<details><summary>Respuesta</summary>

La que esté desgastada, si hay alguna. Si todas están bien, la más antigua. Dos unidades compradas juntas y con el mismo trabajo pueden fallar casi a la vez, así que en un espejo merece la pena tener dos de distinta edad.

</details>

**2.** Una unidad pasó de 8 a 30 sectores sustituidos en una semana. La página dice **Good** (bien). ¿Qué haces?

<details><summary>Respuesta</summary>

Tener otra preparada y mover lo que importa. El número sigue por debajo del límite, y crece deprisa, que es lo que cuenta.

</details>

**3.** Todas tus unidades dicen **Not known**, y el nodo es un ordenador con una controladora RAID. ¿Es malo?

<details><summary>Respuesta</summary>

No es malo: es que no se sabe. La controladora las oculta. Instala el programa de su fabricante, y haz que te avise por correo, porque Oxhive no puede.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Drives** | Pestaña de **Storage** | El estado de cada una. Se lee cada diez minutos | Quien ve el nodo entero |
| **Details** | Cada unidad | Todo lo que contó | El mismo |
| **Move what is on it…** | El aviso, y Details de una unidad desgastada o a punto de fallar | Las 8 máquinas con los discos más grandes de su primera ubicación, una a una. Con dos ubicaciones o más | Administrador de todo |
| Avisos | [Cada día](70-every-day.md) | Una advertencia por una unidad desgastada, y uno crítico por una unidad a punto de fallar | |

Lo que dice **Details**, si la unidad lo cuenta: **State** (estado), **On it**, **Machines**, **Containers**, **Folders** (carpetas), **Kind** (tipo), **Size** (tamaño), **Serial number** (número de serie), **Temperature** (temperatura), **Life used** (vida gastada), **Written** (escrito), **Running for** (tiempo en marcha), **Sectors replaced** (sectores sustituidos), **Sectors it cannot read** (sectores que no puede leer),
**Errors it could not correct** (errores que no pudo corregir) y cuándo se leyó, **Read** (leída).

Nada de este capítulo se probó en una unidad que falla. Los estados y los mensajes son los del programa, que según su [página técnica](../../DRIVES.md) se probó con unidades emuladas y todavía no con unidades de verdad.

## Para saber más

- [Unidades del nodo](../../DRIVES.md): cómo se leen, y con qué permisos. En inglés.
- [Ha fallado una unidad del sistema](28-the-drives-of-the-system.md): aquellas donde está el propio nodo.
- Siguiente: [Instantáneas](24-snapshots.md).
