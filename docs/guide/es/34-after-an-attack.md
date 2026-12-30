<!-- made from aa65ed4d, text 11767088b356 -->
# Después de un ataque

[English](../34-after-an-attack.md)

Al final de este capítulo sabrás qué hacer cuando alguien ha cifrado tus archivos y pide dinero, en qué orden, y de qué copia fiarte. Léelo antes de que pase. Necesitas [Copias de
seguridad](30-backups.md) y [Restaurar](31-restore.md).

## Si está pasando ahora

Haz estas cuatro cosas, en este orden, y después lee el resto.

1. **Para el contagio.** Saca la máquina de la red, o apágala. Si hay varias atacadas, apágalas todas. Si quieres que alguien lo investigue, no borres nada y apunta las horas.
2. **No vuelvas a encender nada**, y no restaures todavía nada encima.
3. **Mira las copias**, en **Backups** (copias de seguridad). Si están en su sitio, protege las buenas: **Protect…** (proteger), 30 días. Si el atacante puede tener tu usuario de
   Oxhive, cambia antes su contraseña, desde un ordenador limpio: [Personas y roles](50-people-and-roles.md).
4. **Avisa a quien tenga que saberlo.** En muchos países, si había datos de personas, hay un plazo corto para avisar a la autoridad. Quien te asesore sobre ello debería saberlo
   hoy.

No tienes que decidir ahora sobre el dinero. Con una copia buena no los necesitas.

## Dos momentos

![Alguien entra, y días después cifra. Las copias de antes de entrar están limpias, las de en medio tienen buenos los archivos y al intruso, y las últimas están cifradas](img/34-when.svg)

Lo que ves es el final. Alguien entró días o semanas antes: con una contraseña robada, por un programa sin actualizar, o con un archivo que llegó por correo. Miró por ahí, se llevó
copias de lo que quería, y una noche cifró.

Así que hay tres tipos de copia:

| | Los archivos | El sistema |
|---|---|---|
| De antes de que entrara | Buenos | Limpio |
| De cuando estaba dentro | Buenos | Tiene al intruso, o la puerta que dejó abierta |
| De después de cifrar | Perdidos | Tiene al intruso |

Una herramienta puede encontrar el segundo momento, porque cifrar deja marcas. El primero no te lo puede encontrar: alguien que solo mira no cambia casi nada.

## Desde cuándo

1. En **Backups**, en el menú de cualquier copia de la máquina, elige **Signs of an attack** (señales de un ataque).
2. Pulsa **Look at all its backups** (mirar todas sus copias). Tarda de segundos a minutos con cada una.
3. La lista tiene arriba la más nueva. Busca **The signs begin here** (las señales empiezan aquí) y, debajo, **The last one before the signs** (la última antes de las señales).

![La página de las señales, con dos copias que parecen un ataque y la última anterior a ellas](../img/34-signs.png)

La captura es de una máquina con miles de documentos. Nuestra prueba fue más pequeña. Ciframos cien archivos de su disco de datos, añadimos `.locked` a sus nombres, y dejamos una
nota en cada carpeta, como hacen esos programas. Esto es lo que dijo la página de la copia siguiente: que parece un ataque, que 3 archivos tienen el nombre de una nota de rescate
conocida, y que 60 documentos y otros archivos tienen ".locked" añadido a sus nombres:

```text
Looks like an attack
3 files in Disk 1 have the name of a known ransom note, "how_to_decrypt.txt".
60 documents and other files of Disk 1 have ".locked" added to their names.
```

Dice 60 y no 100 porque un final añadido solo se cuenta en los tipos de archivo que conoce, como PDF, fotos, vídeos, ZIP y documentos de oficina. Los archivos de texto no están
entre ellos.

Y de la anterior, de medio minuto antes: **No signs in what was looked at** (sin señales en lo que se miró).

Mira tres cosas: cuánto cambió desde la copia anterior, y si ahora parece aleatorio, como los datos cifrados; si los archivos son lo que dicen sus nombres, porque un PDF que no
empieza como un PDF es sospechoso; y los nombres, con el mismo final añadido a muchos, o los de notas conocidas.

**Se puede equivocar en los dos sentidos.** Una copia más antigua de la tienda dice **Something unusual** (algo inusual), por la [película](21-locations.md#una-unidad-que-se-llena)
que copiamos un día: cambiaron 983 MiB, y el 96 % parece aleatorio. Una película también parece aleatoria. Por el otro lado, un ataque lento, o un disco que cifra su propio
sistema, puede no mostrar nada. En **What was looked at, and what was not** (qué se miró, y qué no), cada copia dice lo que no se pudo ver.

> **Cuidado.** **No signs in what was looked at** no es una promesa de que una copia esté limpia.

## Mira antes de fiarte

1. Junto a la última copia antes de las señales, pulsa **Start without network…** (arrancar sin red). En segundos tienes la máquina de ese día, sin tarjeta de red. Si el intruso
   está en ella, no puede entrar nadie, y ella no puede salir.
2. Abre su pantalla: [La pantalla y el teclado](14-screen-and-keyboard.md).
3. Mira esto. Es para Linux; en Windows hay equivalentes.

   ```sh
   # Who has entered, and from where
   last -20

   # Users that can enter, and keys that open the door
   grep -v nologin /etc/passwd
   sudo sh -c 'cat /root/.ssh/authorized_keys /home/*/.ssh/authorized_keys'

   # What starts by itself
   systemctl list-unit-files --state=enabled
   sudo ls -la /etc/cron.d /etc/cron.daily /var/spool/cron/crontabs

   # What has changed in the system in the last 30 days
   sudo find /etc /usr/local /home -mtime -30 -type f | head -100
   ```

4. Si encuentras algo que no es tuyo, prueba con una copia más antigua.

Una persona que se dedica a esto verá más que tú. Si hay mucho en juego, llama a una antes de conectar nada.

## Volver

Tienes dos caminos, y cuál depende de lo seguro que estés.

**El sistema está limpio.** Encontraste cuándo entró, y tienes una copia de antes.

1. Apaga la máquina aislada, y pulsa **Connect to its networks…** (conectar a sus redes).
2. Antes de arrancarla, cierra la puerta: con su red todavía limitada por el [cortafuegos](43-firewall.md) solo a tu ordenador, arráncala, actualízala, y cambia todas las
   contraseñas y claves que había en ella.
3. Trae los archivos más nuevos de una copia posterior, con **Browse files** (explorar los archivos). Documentos, no programas.

**No lo sabes.** Es lo habitual, y hay un camino que no depende de saberlo.

1. Crea una máquina nueva, desde una [plantilla](11-templates-and-cloud-init.md) o un disco de instalación, actualizada y con contraseñas nuevas.
2. Instala otra vez los programas, desde donde los publican quienes los hacen.
3. Trae solo los datos, con **Browse files** o [restaurando solo el disco de los datos](31-restore.md#sobre-la-máquina) en otra máquina. Aquí merece la pena tener los datos en un
   disco propio.

En los dos casos, mira también lo que no era una máquina: los usuarios de Oxhive, el nodo, el router, el correo y los ordenadores de la gente. Si la puerta sigue abierta, vuelven
en una semana.

Conserva apagada la máquina atacada, o una copia de ella, hasta estar seguro de no necesitarla. Tiene la prueba de lo que pasó, y a veces archivos que no estaban en ninguna copia.

## Qué hace Oxhive por sí mismo

**Conserva las buenas.** Cada copia automática se mira cuando termina. Si parece un ataque, hay un aviso, y la regla deja de borrar las copias de esa máquina. Sin esto, un ataque
que nadie ve durante una semana iría echando las copias buenas una a una. Si no se puede hacer la comparación, esa vez tampoco se borra nada de esa máquina.

Sigue así hasta que decide un administrador. **Look** (mirar) te lleva a la página de las señales. Si era una película, o una actualización, pulsa **It is not an attack…** (no es
un ataque), y la regla sigue. Si dudas, déjalo: solo ocupa espacio.

**Te deja protegerlas.** [Copias que no puede borrar nadie](30-backups.md#copias-que-nadie-puede-borrar), desde Oxhive, ni siquiera con tu contraseña.

**Te deja tenerlas donde tu nodo no puede borrar.** Es lo que más cuenta, porque un atacante que controla el nodo puede hacer todo lo que puede el nodo: [Copias
lejos](32-far-copies.md#lo-que-puede-hacer-la-clave). Allí también puedes elegir que [nadie pueda borrarlas durante un tiempo](32-far-copies.md#copias-que-nadie-puede-borrar-durante-un-tiempo). Si alguien las borró o escribió encima, ahí dice cómo volver atrás.

### No te fíes solo del aviso

Estos son los límites que por sí solos hacen que una copia parezca un ataque:

- Cambiaron al menos 256 MiB **y** el 10 % de los datos, y de eso el 40 % antes se podía leer y ahora parece aleatorio, o el 80 % parece aleatorio y el cambio es más de cuatro
  veces el mayor de antes, y más del 20 % de los datos. Para eso necesita copias anteriores. Si más de la mitad de lo que cambió ya era aleatorio, no cuenta ninguna de las dos.
- 3 archivos con el mismo nombre de una nota de rescate conocida, el mismo final en 30 archivos o más que sean una quinta parte de los que se miraron, o 20 archivos abiertos o más,
  una cuarta parte de ellos, que no son lo que dicen sus nombres.

Un atacante paciente se queda por debajo. Lo que sirve contra él es tener copias antiguas: algunas de las últimas semanas y meses, y no solo de los últimos días.

## Antes de que pase

Cinco cosas, y ninguna es cara:

1. Una segunda copia en un sitio donde tu nodo solo pueda añadir.
2. Una regla con meses, y no solo días: [Un plan de copias de seguridad](35-a-plan-of-backups.md).
3. **Protect new ones** (proteger las nuevas), al menos durante los días que puedas tardar en darte cuenta. Dos semanas es un buen comienzo.
4. Un [segundo factor](53-second-factor-and-passkeys.md) para quien administra Oxhive, y una contraseña que no se use en ningún otro sitio.
5. La clave de recuperación, y este capítulo, en papel.

## Qué puede ir mal

**The backup of … looks like an attack. None of its backups is deleted by its rule until somebody decides.** (la copia de … parece un ataque; su regla no borra ninguna de sus
copias hasta que alguien decida) Pulsa **Look**. No pulses **It is not an attack…** solo para que desaparezca el aviso.

**No signs in what was looked at**, y los archivos están cifrados. La copia es de antes, o el disco es de un tipo que no se lee. Ábrela con **Browse files** y mira algunos
documentos.

**The files of … were not looked at.** (no se miraron los archivos de …) Su sistema de archivos no es de los que lee Oxhive, o lo cifra la máquina. Ahí los nombres y el contenido
no dicen nada; solo cuánto cambió.

**This machine has no verified backup.** (esta máquina no tiene ninguna copia verificada) No hay nada que comparar. Mira en la [segunda copia](32-far-copies.md).

**La unidad se está llenando**, semanas después de un aviso. La regla no borra nada de esa máquina porque no decidió nadie. Decide.

## Pruébalo

**1.** Ensáyalo con una máquina que puedas perder. Pon 50 fotos o archivos PDF en una carpeta, y haz una copia de seguridad. Después cámbiales el nombre a todos con `.locked` al
final, pon en la carpeta un archivo de texto llamado `HOW_TO_DECRYPT.txt`, y haz otra copia. ¿Qué dice la página de las señales?

<details><summary>Respuesta</summary>

**Looks like an attack** (parece un ataque), si están en un segundo disco casi vacío: 30 archivos o más tienen el mismo final, y son una quinta parte o más de los que conoce. En un
disco con miles de archivos, 50 pueden quedarse en **Something unusual**. También por eso es bueno tener los datos aparte. Una nota sola no basta. Y si hubieras usado archivos de
texto, su final no contaría.

</details>

**2.** Un aviso dice que la copia de anoche parece un ataque. Abres la máquina y todo está bien. Ayer alguien copió 40 GiB de vídeos. ¿Qué haces?

<details><summary>Respuesta</summary>

Mira los motivos. Si hablan solo de datos que parecen aleatorios, y no de archivos que no son lo que dicen, fueron los vídeos. Abre algunos documentos antiguos para asegurarte, y
pulsa **It is not an attack…**.

</details>

**3.** Cifraron el domingo. Las señales empiezan en la copia del domingo, y la del sábado no tiene ninguna. La restauras, la arrancas con su red, y el martes está cifrada otra vez.
¿Qué pasó?

<details><summary>Respuesta</summary>

La copia del sábado tenía buenos los archivos y al intruso dentro. **The last one before the signs** dice cuándo cifraron, no cuándo entraron. Usa sus archivos en una máquina
limpia, y cierra la puerta por la que entraron.

</details>

## Todas las funciones

| Función | Dónde | Para qué sirve, y sus límites | Quién puede usarla |
|---|---|---|---|
| **Signs of an attack** | Menú de una copia | La página de las señales de su máquina | Operador de la máquina |
| **Look at all its backups** | Esa página | Compara cada copia verificada con la anterior | Operador de la máquina |
| **Start without network…** | Esa página, y el menú de una copia | Verla sin peligro | Operador de todo |
| **Browse files** | Los mismos sitios | Mirar, y sacar archivos | Operador de la máquina |
| **It is not an attack…** | Esa página, si la regla está parada | La regla vuelve a borrar, después de la siguiente copia automática | Administrador de la máquina |
| **Look** | El aviso en **Backups** | Va a esa página | Quien ve la máquina |
| **Connect to its networks…** | Página de una máquina aislada | Le devuelve sus tarjetas. Tiene que estar apagada | Administrador de la máquina |

## Para saber más

- [Sala limpia](../../PROTECTION.md#clean-room): qué se mira, y sus límites. Se probó con archivos que ciframos nosotros, y no con un ataque de verdad.
- [Proteger el nodo](55-hardening.md): cerrar la puerta antes.
- Siguiente: [Un plan de copias de seguridad](35-a-plan-of-backups.md).
