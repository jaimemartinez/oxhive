<!-- made from c68f7143, text e40a236ebf5d -->
# Ha fallado una unidad del sistema

[English](../28-the-drives-of-the-system.md)

Al final de este capítulo sabrás qué hace un nodo con dos unidades cuando falla una de ellas, la cambiarás sin parar las máquinas, y añadirás la segunda a un nodo que solo tiene
una. Necesitas un nodo [instalado con la imagen](01-install.md), y ayuda conocer [la salud de las unidades](23-health-of-the-drives.md).

## Dos unidades con lo mismo

Las unidades del sistema son aquellas donde se instaló el nodo. Tienen el propio nodo y, si no añadiste otras [ubicaciones](21-locations.md), los discos de las máquinas. Si elegiste
dos al instalar, son un **espejo**: todo se escribe en las dos, y cualquiera de ellas basta para seguir y para arrancar.

Cada una tiene también su propia parte para arrancar, con su propia línea en el menú del firmware, como "Oxhive on A7F2". Los cuatro últimos caracteres son los de su número de serie. El nodo mantiene
iguales las dos partes después de cada actualización, y las mira cada hora.

Un espejo es para una unidad que se rompe. Lo que se borra por error se borra en las dos, así que necesitas [copias de seguridad](30-backups.md) de todos modos.

## Cómo te enteras

Hay una [alerta](70-every-day.md) que dice **The system is on only one drive** (el sistema está en una sola unidad). Es crítica y puede llegarte por correo. Las máquinas siguen en marcha, y no se pierde nada. Pero si la unidad que queda
también falla, se pierde todo lo que hay en ella. No lo dejes para la semana que viene.

En **Storage** (almacenamiento), abre la pestaña **Drives** (unidades). La parte **Drives of the system** (unidades del sistema) está arriba, para los administradores.

![Unidades del sistema: solo queda una unidad. La que no está tiene su modelo, su número de serie, su tamaño, su lugar y desde cuándo](../img/28-gone.png)

## Cámbiala

Necesitas otra unidad del mismo tamaño o mayor. Sirve una de otro fabricante que diga el mismo tamaño en su etiqueta, aunque sea un poco más pequeña: el nodo deja algo de sitio libre para eso. Sus sectores tienen que ser del
mismo tamaño que los de la otra, 512 o 4096 bytes. Si no lo son, la página lo dice.

**1. Encuentra la que falló.** Apunta su número de serie y su lugar. No te guíes nunca por un nombre como `sda`: cambia. Pulsa **Blink** (parpadear) junto a la **buena**, y su luz se enciende y se apaga durante medio minuto. Esa es la
que no debes tocar.

**2. Sácala y pon la nueva.** En un servidor que deja meter y sacar unidades encendido, hazlo ahora, con las máquinas en marcha. En cualquier otro ordenador, apaga antes el nodo, en el menú del nodo. Arranca con
una unidad por sí mismo, y no pregunta nada. La primera vez espera a la otra hasta un minuto.

**3. Pulsa Replace…** (sustituir) junto a la que falló. Si la unidad nueva no está en la lista, espera unos segundos y ábrela otra vez.

![La unidad nueva, con lo que tiene, y el campo para los cuatro últimos caracteres de su número de serie](../img/28-replace.png)

Si la unidad nueva tiene algo, la página dice qué, y pide los cuatro últimos caracteres de su número de serie. Mira la etiqueta de la unidad, no solo la pantalla: **se borra todo lo que hay en ella**. Si tienes
segundo factor, también lo pide.

**4. Espera.** El nodo mira si la unidad guarda lo que se le da, la divide, copia todo en ella, y la deja lista para arrancar.

![La unidad nueva se está llenando, con cuánto lleva, a qué velocidad y cuánto le queda](../img/28-filling.png)

Va despacio cuando las máquinas necesitan las unidades. Ellas siguen, pero lo que escriben espera más. **Go as fast as it can** (ir lo más rápido posible) acaba antes y casi detiene lo que escriben las máquinas: úsalo cuando nadie
las necesite. Puedes cerrar la página. Si se va la corriente, sigue donde estaba.

**5. Mira el final.** Es seguro cuando dice **Either drive can fail** (puede fallar cualquiera de las dos), y no antes. La alerta termina sola.

![Las dos unidades están bien, puede fallar cualquiera de ellas, y la nueva lo tiene todo](../img/28-safe.png)

> **Cuidado.** Mientras se llena la unidad nueva, solo la otra lo tiene todo. No la saques, aunque la nueva ya aparezca en la lista.

## Cambia una que todavía funciona

Si una unidad se está [desgastando](23-health-of-the-drives.md), o quieres unas más grandes, no la saques antes. Conecta la nueva como tercera unidad, y pulsa **Replace…** junto a la vieja. La vieja se usa hasta que
la nueva lo tiene todo, así que en ningún momento hay solo una. Después se suelta, y puedes sacarla.

Con las dos unidades cambiadas por otras más grandes, el sistema sigue con el tamaño de las primeras. El resto queda libre.

## Un nodo con una unidad

Dice **On one drive** (en una unidad), y no es un fallo. Puedes poner la segunda cualquier día, con las máquinas en marcha:

1. Conecta una unidad tan grande como la primera, o mayor.
2. Pulsa **Add a second drive…** (añadir una segunda unidad), elígela, y acepta que se borre.
3. Espera a **Either drive can fail**.

## Cuando una vuelve

Una unidad que se soltó por un cable flojo, y vuelve, se pone al día sola. Solo se copia lo que cambió, y siempre gana la mitad más nueva. Si vuelve a ocurrir, cambia el cable, y después la unidad.

**The two drives of the system were used one without the other** (las dos unidades se usaron una sin la otra). El nodo se arrancó solo con una, y después solo con la otra. Cada una tiene cosas que la otra no tiene, y nadie puede unirlas. El nodo sigue con la
que se usó la última, y no toca la otra. Si necesitas algo de la otra, sácala, arranca otro ordenador solo con ella, y cópialo. Cuando ya no la necesites, pulsa **Replace…** junto a ella, y se
borra y se llena otra vez.

## Lo que hace por sí mismo

- Cada mes compara las dos unidades de punta a punta, poco a poco. Así se encuentra un sitio que ya no se puede leer mientras la otra unidad todavía lo tiene. **Compare both now** (comparar las dos ahora) lo hace al momento.
- Si no son iguales, lo dice. Mira antes la salud de las dos. Si una tiene errores, sustitúyela. Si las dos están bien, **Make them the same…** (igualarlas). El nodo no puede saber cuál de las dos tenía razón.
- Mira si cada unidad puede arrancar el nodo, y vuelve a escribir lo que no está como debe.

## Qué puede salir mal

**It is too small** (es demasiado pequeña), o **its sectors are of 4096 bytes, and those of the other one of 512** (sus sectores son de otro tamaño). Esa unidad no sirve aquí. Busca una como la otra.

**It is in use** (está en uso). Tiene una ubicación de este nodo, u otra cosa montada. Quítala de ahí antes.

**It is connected by USB, which lets go of a drive now and then** (está conectada por USB, que suelta la unidad de vez en cuando). Para el espejo tiene que estar conectada dentro.

**That drive is not as it was shown: what is on it has changed** (esa unidad no está como se mostró). Alguien escribió en ella mientras tanto. Abre la ventana otra vez, y mira lo que tiene ahora.

**The node may not start from** una de ellas (el nodo quizá no arranque con ella), o **The firmware of the server has no entry for it** (el firmware no tiene una entrada para ella). El nodo intenta corregirlo cada vez que mira. Si sigue igual, puede que la unidad esté fallando, o que el firmware no guarde
sus entradas. Entonces elige la unidad a mano en el menú del firmware, si un día falta la otra.

**Something of the system can no longer be read** (algo del sistema ya no se puede leer). Mientras se llenaba la nueva, la vieja tenía sitios que no se podían leer. Todo lo demás está copiado. Esos sitios dan un error cuando una máquina los lee, en vez
de un dato equivocado. Mira tus máquinas, y [restaura](31-restore.md) la que se queje.

**A drive of the system does not take all that is written to it** (una unidad del sistema no guarda todo lo que se le escribe). Lo que no pudo guardar está solo en la otra. Todavía no se ha perdido nada: cámbiala por otra, como se explica arriba.

**It is not known how the drives of the system are** (no se sabe cómo están). El servicio que se ocupa de ellas no contesta. `journalctl -u oxhive-mirror -n 50 --no-pager` dice por qué.

## Pruébalo

Puedes hacerlo con un nodo en una máquina virtual con dos discos, y no pierdes nada.

**1.** Apaga el nodo, quítale uno de sus dos discos, y arráncalo. ¿Qué ves en **Drives**, y qué tienen las máquinas?

<details><summary>Respuesta</summary>

Arranca por sí mismo, después de esperar hasta un minuto. Dice **Only one drive is left** (solo queda una unidad), y cuál es la que no está. Las máquinas lo tienen todo.

</details>

**2.** Vuelve a poner el mismo disco y arranca otra vez. ¿Tienes que hacer algo?

<details><summary>Respuesta</summary>

No. Se pone al día solo, con lo que cambió mientras tanto.

</details>

**3.** Falló una unidad, y tienes una de repuesto que estuvo en otro ordenador. La página pide cuatro caracteres. ¿Por qué no te deja aceptar sin más?

<details><summary>Respuesta</summary>

Porque tiene algo, y se borra. Los cuatro caracteres están en la etiqueta de la unidad. Si los copias de ahí, sabes que estás mirando la que es.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Drives of the system** | **Drives**, pestaña de **Storage** | Cómo está cada una, qué se está haciendo y cuánto queda | Administrador de todo |
| **Replace…** | Cada unidad | Pone una nueva en su lugar. Borra la nueva | El mismo, con el segundo factor. No con un token |
| **Add a second drive…** | Un nodo con una unidad | Hace el espejo, con las máquinas en marcha | El mismo |
| **Stop using…** (dejar de usar) | Cada unidad, con las dos bien | Suelta una, para sacarla. El nodo se queda solo con una | El mismo |
| **Compare both now** | Debajo de las unidades | Lee las dos de punta a punta. **Leave it for later** (dejarlo para después) lo para, y sigue otro día | Administrador de todo |
| **Make them the same…** | Cuando no lo eran | Vuelve a escribir los sitios que difieren | El mismo, con el segundo factor. No con un token |
| **Go as fast as it can**, **Go slowly, for the machines** (ir despacio, por las máquinas) | Mientras copia o compara | Cuánto de las unidades ocupa | Administrador de todo |
| **Blink** | Cada unidad | Su luz se enciende y se apaga durante medio minuto | El mismo |

Todas menos **Blink** quedan en el [registro de auditoría](54-audit.md).

## Para saber más

- [El espejo del sistema](../../ISO.md#the-mirror-of-the-system): cómo está hecho, cómo arranca, y qué se probó. En inglés.
- Siguiente: [Copias de seguridad](30-backups.md).
