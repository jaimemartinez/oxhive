<!-- made from d022208b, text ecdc255986e7 -->
# Un plan de copias de seguridad

[English](../35-a-plan-of-backups.md)

Al final de este capítulo tendrás un plan escrito en una hoja: qué se copia, cada cuánto, dónde, cuánto espacio ocupa y quién hace qué el día malo. Hacemos uno
entero, con sus cifras, y tú pones las tuyas en su lugar. Necesitas [Copias de seguridad](30-backups.md), [Restaurar](31-restore.md) y [Copias
lejos](32-far-copies.md).

## Dos preguntas

![Desde la última copia hasta que se rompe es lo que pierdes. Desde que se rompe hasta que vuelve a funcionar es el tiempo que estás sin ello](img/35-two-questions.svg)

Para cada máquina, antes de tocar ningún botón:

1. **¿Cuánto trabajo puedo perder?** ¿Una hora de pedidos? ¿Un día? Decide cada cuánto haces copias.
2. **¿Cuánto tiempo puedo estar sin ella?** Decide cómo vas a restaurar, y si necesitas algo más que copias.

Tienen que responder las personas que usan la máquina, no quien la cuida. "Nada" y "nunca" también son respuestas, y son caras: diles lo que cuesta cada una.

## El ejemplo

La tienda de Ana tiene tres máquinas en un nodo:

| Máquina | Qué es | Puede perder | Puede estar apagada |
|---|---|---|---|
| `shop` | La web y su base de datos | 4 horas de pedidos | 1 hora |
| `files` | Fotos y documentos | 1 día | 1 día |
| `test` | Donde Ana prueba cosas | Todo | Una semana |

### Paso 1. Cada cuánto

La frecuencia es la misma para todas las máquinas de un nodo. Así que decide la más exigente: **cada 4 horas**. Cuesta menos de lo que parece, porque solo se
guarda lo que cambió.

Si la tienda solo pudiera perder cinco minutos, el camino no sería una copia de seguridad. Para eso está [copiarla a otro sitio todo el
tiempo](33-another-site.md).

### Paso 2. Cuánto cambian

No tienes que adivinarlo. Activa las copias, espera una semana y mira la columna **Space added** (espacio añadido) en **Backups** (copias de seguridad). Ana vio
esto:

| | Datos | En un día | En una semana | En un mes |
|---|---|---|---|---|
| `shop` | 40 GiB | 1 GiB | 4 GiB | 10 GiB |
| `files` | 200 GiB | 0.5 GiB | 2 GiB | 8 GiB |
| `test` | 20 GiB | 2 GiB | | |

Una semana de la tienda es menos que siete días de ella, porque una base de datos escribe muchas veces en los mismos lugares. El mes es una estimación hasta que haya
pasado un mes. Corrígelo entonces.

### Paso 3. Cuáles se quedan

- Las **12 más nuevas**: dos días enteros, una cada 4 horas. Para "lo borré esta mañana".
- **Una al día durante 7** días, **una a la semana durante 4** semanas y **una al mes durante 6** meses. Para lo que se nota tarde.
- Para `test`, una regla propia: la más nueva. En el menú de una de sus copias, **How long they stay…** (cuánto se quedan).

Quedan unas 24 copias de cada máquina y no 29, porque la misma puede ser la última de su día y de su semana.

### Paso 4. Cuánto espacio

Todo se guarda entero una vez. Después, cada copia más antigua solo necesita lo que cambió entre ella y la siguiente que se queda. Los números son los del paso 2,
`shop` y `files` juntas:

| | La cuenta | GiB |
|---|---|---|
| Todo, una vez | 40 + 200 + 20 | 260 |
| Las 12 más nuevas, que son 2 días | 2 × (1 + 0.5) | 3 |
| 5 días más | 5 × (1 + 0.5) | 7.5 |
| 3 semanas más | 3 × (4 + 2) | 18 |
| 5 meses más | 5 × (10 + 8) | 90 |
| **En total** | | **379** |

![Todo una vez ocupa 260 GiB, y los meses 90. Las copias cada cuatro horas de dos días ocupan 3](img/35-where-it-goes.svg)

Mira el dibujo. Las copias cada 4 horas son las más baratas de todas. Lo que cuesta son los meses. Y esos 90 GiB salen de la columna que es una estimación, así que son
la primera cifra que hay que corregir pasado un mes.

Ahora suma lo que va a crecer. Los archivos crecen 8 GiB cada mes, 96 en un año. Y deja libre una quinta parte, para que una mala semana no llene la unidad:

```text
(379 + 96) / 0.8 = 594 GiB
```

Basta con una unidad de 1 TB, y queda sitio para otra máquina. La cuenta tira por lo alto, porque Oxhive además comprime, y guarda una sola vez lo que es igual en dos
máquinas. En la tienda de esta guía, unos 3 GiB de datos con una docena de copias ocuparon 1.8.

### Paso 5. La segunda copia

Va a la oficina de alguien de confianza, en otra calle, a un servidor de Oxhive, con una clave que solo añade. Allí nada se borra solo, así que es otra cuenta:

```text
Cada día:       1 + 0.5 + 2 (test)    =    3.5 GiB
En un año:      260 + 365 × 3.5       = 1537.5 GiB
```

Casi la mitad de eso es de `test`, que no importa. Vale la pena descubrirlo en el papel. Se copian todas las copias del nodo, así que Ana lleva `test` a otro nodo, un
ordenador viejo sin segunda copia:

```text
En un año:      240 + 365 × 1.5       =  787.5 GiB
```

En **It can take at most** (puede ocupar como mucho), 1000 GiB. Una nota en el calendario para cada enero: borrar allí las antiguas.

¿Y cabrá por la línea? Envía 20 Mbit/s, unos 2.4 MiB cada segundo:

```text
La primera vez:  240 × 1024 / 2.4  = 102 400 s = 28 horas
Cada día:        1.5 × 1024 / 2.4  =     640 s = 11 minutos
```

La primera tarda un fin de semana, y cada día cabe muchas veces.

### Paso 6. Lo que nadie puede borrar

**Protect new ones** (proteger las nuevas) durante 14 días. Si alguien entra el primer día de las vacaciones, hay copias que no puede borrar desde Oxhive. El espacio no
cambia mucho: la regla borraría una parte de las de la segunda semana, y ahora esperan.

Para la cuenta: 12 días más con 6 copias cada uno, que en el peor caso necesitan los 1.5 GiB de su día. Son 18 GiB más, así que cambia la cuenta del paso 4:

```text
(379 + 18 + 96) / 0.8 = 616 GiB
```

Caben en la unidad de 1 TB.

### Paso 7. Cuánto se tarda en volver

| Qué pasa | Qué hace Ana | Cuánto tarda |
|---|---|---|
| Se borra un documento | **Browse files** (explorar los archivos) | Minutos |
| Una actualización rompe la tienda | **Restore over the machine…** (restaurar sobre la máquina), con **Start it now** (arrancarla ahora) | Minutos. Pierde hasta 4 horas de pedidos |
| Se rompe la unidad de las máquinas | Una unidad nueva, y restaurar las máquinas, `shop` la primera, con **Start from the backup…** (arrancar desde la copia) | La tienda, en cuanto haya una unidad. El resto llega en horas |
| El nodo se quema | Otro ordenador, y [traerlo desde la oficina](32-far-copies.md#cuando-se-pierde-el-nodo) | 240 GiB con una línea que recibe 100 Mbit/s: 6 horas. O ir a la oficina con una unidad |
| Los archivos aparecen cifrados | [Después de un ataque](34-after-an-attack.md) | Un día o más. Limpiar tarda más que restaurar |

La tienda tiene que volver en 1 hora, y con el nodo quemado este plan no lo consigue. Ana tiene tres opciones: aceptarlo, y dejarlo escrito; preparar la máquina para
[seguir en la oficina](33-another-site.md); o tener un segundo nodo. Este año lo acepta. Un plan que dice lo que no cubre vale más que uno que no dice nada.

## Lo que no vuelve con una copia

Una copia tiene la máquina: sus discos, sus ajustes, su firmware y su TPM. No tiene lo que es del nodo:

- Los usuarios, roles y tokens de Oxhive.
- Las [redes](40-network-ideas.md), las direcciones y las reglas del [cortafuegos](43-firewall.md).
- Las ubicaciones, y cómo se monta cada unidad.
- Las reglas de las copias, y los avisos.
- La frase de contraseña del repositorio, y las claves de recuperación.
- Los valores de los secretos de los [contenedores](18-containers.md).

Así que apúntalo. Esta es la hoja. Imprímela rellena, con un ejemplar en casa y otro en la oficina. Vale tanto como las copias.

```text
PLAN DE COPIAS DE SEGURIDAD DE ______________________   Fecha: __________

Máquinas             Puede perder   Puede estar apagada   Se restaura en el puesto
  ________________   ____________   ___________________   ____
  ________________   ____________   ___________________   ____

Primera copia
  Unidad y carpeta:          ____________________
  Cada:  ____ horas   Más nuevas: ___  Días: ___  Semanas: ___  Meses: ___
  Protegidas:                ____ días
Segunda copia
  Dónde, y quién lo abre:    ____________________
  La clave puede borrar:     sí / no
  Limpiar las antiguas el:   ____________________

Claves de recuperación (las claves van en un sobre, no aquí)
  Primera copia, sobre en:   ____________________
  Segunda copia, sobre en:   ____________________

El nodo
  Procesador, memoria, unidades: ________________
  Versión de Oxhive:         ____________________
  Ubicaciones y /etc/fstab:  ____________________
  Redes y direcciones:       ____________________
  Usuarios y roles:          ____________________
  Puertos abiertos en el router: ________________

No cubre:                    ____________________
A quién llamar:              ____________________

Ensayos
  Fecha        Qué se restauró           Desde dónde   Tardó    ¿Estaba todo bien?
  __________   _______________________   ___________   ______   ________________
```

## Ensayar

Una copia que nadie ha restaurado es una esperanza. Es lo que más gente descubre el día malo.

- **Sola, cada semana**: activa **Test restores** (probar la restauración), en **Backups**. Cada máquina se arranca desde su copia, sin red, y se mira si arranca. No sabe si
  tus datos están bien.
- **Tú, cada tres meses**: una máquina, con **Start without network…** (arrancar sin red). Entra, y mira algo de ayer. Apunta en la hoja el tiempo que tardó.
- **Una vez al año, desde la segunda copia**, con la clave del sobre. Es la única manera de saber que lo que está escrito en ese papel es la clave.

## Qué puede ir mal

**La unidad se llena antes de lo que decía la cuenta.** Alguien hizo copias a mano, y ninguna regla las borra, o una máquina cambia mucho más de lo que parecía. Ordena la
lista por **Space added**.

**Nadie sabía que las copias llevaban un mes fallando.** Los avisos solo estaban en la página. Haz que [te lleguen](70-every-day.md): hay uno para una máquina sin una
copia reciente.

**La persona que sabía está de vacaciones.** Pide a otra que haga el próximo ensayo con la hoja, sin ayuda. Lo que te pregunte es lo que le falta a la hoja.

**La clave de recuperación estaba en la caja fuerte, y la caja fuerte junto al nodo.** Mira cada sobre y piensa en un incendio.

## Pruébalo

**1.** Una máquina tiene 80 GiB de datos. Cambia 3 GiB al día, 10 a la semana y 25 al mes. Con 7 días, 4 semanas y 3 meses, y una copia al día, ¿cuánto espacio necesita, sin
crecer?

<details><summary>Respuesta</summary>

Una vez entera, 80. Los otros 6 días, 6 × 3 = 18. 3 semanas más, 3 × 10 = 30. 2 meses más, 2 × 25 = 50. Son 178 GiB, y dejando libre una quinta parte, 178 / 0.8 = 222.5 GiB.

</details>

**2.** En el ejemplo, alguien te pide una copia cada hora en lugar de cada 4, conservando las 48 más nuevas. ¿Cuánto espacio más ocupa?

<details><summary>Respuesta</summary>

Casi nada. Las 48 más nuevas son los mismos 2 días que las 12 más nuevas, y como mucho cambian 1.5 GiB en cada uno. Lo que cuesta es que cada hora se leen y se escriben los
cambios, y que a una base de datos se le pide que se detenga un instante 24 veces al día en lugar de 6.

</details>

**3.** Rellena la hoja para una máquina tuya, y dásela a alguien. ¿Puede restaurarla delante de ti sin preguntar?

<details><summary>Respuesta</summary>

Casi nunca la primera vez. Apunta cada pregunta que te haga, corrige la hoja, y repítelo.

</details>

## Para saber más

- [Protección de los datos](../../PROTECTION.md). En inglés.
- Siguiente: [Las ideas de las redes](40-network-ideas.md).
