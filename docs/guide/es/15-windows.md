<!-- made from 6a599938, text e964ac45de6c -->
# Windows

[English](../15-windows.md)

Al final de este capítulo tendrás una máquina con Windows Server o Windows 11 cuya red, pantalla, portapapeles y copias de seguridad
funcionan como deben, y sabrás por qué hace falta cada pieza. Antes, lee [Máquinas](10-machines.md). También necesitas
dos discos, que Oxhive no incluye: el de Windows, con licencia o de evaluación, y el de los controladores de VirtIO.

## Qué tiene de distinto Windows

Un Linux de hoy ya sabe que puede funcionar en una máquina virtual. Lleva los controladores de los discos y las tarjetas de
red que un nodo crea para él. Windows no. Su instalador conoce el hardware de los ordenadores corrientes, y lo que
le falta se lo llevas tú, en un segundo disco.

Hay dos mitades, y de cada una se ocupa alguien distinto.

![Dentro de Windows van cuatro piezas: controlador de red, controlador de pantalla, agente SPICE y agente invitado. El nodo hace el resto](img/15-pieces.svg)

**Dentro de la máquina** instalas cuatro piezas. Todas están en el disco de VirtIO.

- El **controlador de red**. Windows se instala con una tarjeta de Intel, que conoce. Con este controlador puede tener la de VirtIO, que es más rápida.
- El **controlador de pantalla**, y un pequeño ayudante, `vgpusrv`. Con los dos, el escritorio toma el tamaño de tu ventana.
- El **agente SPICE**. Comparte el portapapeles y recibe los archivos que sueltas sobre la pantalla.
- El **agente invitado**. Dice al nodo el nombre del sistema y sus direcciones, y es a quien se pide que ponga los archivos en reposo antes de una copia de seguridad.

**Fuera de la máquina**, el nodo dice a Windows que funciona en una máquina virtual. Entonces Windows espera, lee el reloj y despierta a sus
procesadores de una manera que cuesta mucho menos al nodo. En Oxhive esto viene con elegir un Windows en **System** (sistema), y
una máquina nueva para Windows ya lo tiene.

![Preparado para Windows, un arranque usa 117 y 127 segundos de procesador. Sin preparar, 433 y 466](img/15-prepared.svg)

Son dos arranques de cada tipo, de Windows Server 2025 con 3 núcleos y 3 GiB, siempre desde el mismo disco. Tómalos como aproximados. El nodo era
a su vez una máquina virtual y había otras trabajando en él. El disco no se hizo más rápido, y la red no se
midió. [Máquinas con Windows](../../WINDOWS.md), en inglés, tiene todas las cifras.

## Consigue los dos discos

1. **Windows.** Descarga el archivo ISO de Microsoft. La evaluación de Windows Server y de Windows 11 Enterprise basta para aprender. Termina
   después de unos meses.
2. **VirtIO.** Descarga la ISO llamada `virtio-win` de [la página de sus autores](https://github.com/virtio-win/virtio-win-pkg-scripts).
   Oxhive ni la incluye ni la descarga: tiene sus propias licencias, y su página quiere personas y no programas.

Sube las dos en **Images** (imágenes), **Installation discs** (discos de instalación). Si el autor publica un SHA-256, escríbelo ahí: un archivo que llega con otro no se guarda.

## Crea la máquina

Pulsa **New machine…** (máquina nueva) y elige el disco de Windows en **Install from** (instalar desde). Mira **System** (sistema) antes de seguir. Oxhive lo adivina por el nombre del
archivo, y los nombres de algunos discos de evaluación no dicen qué sistema son. Si dice otro, escribe `windows` ahí y elige el correcto.

![El diálogo de una máquina nueva para Windows Server, con un disco SATA, UEFI y Secure Boot elegidos por el sistema](../img/15-new-machine.png)

**System** rellena lo demás:

| | Windows 11 | Windows Server | Windows 10 |
|---|---|---|---|
| Procesador | 4 núcleos | 4 núcleos | 2 núcleos |
| Memoria | 8 GiB | 8 GiB | 4 GiB |
| Disco | 80 GiB, SATA | 80 GiB, SATA | 64 GiB, SATA |
| Firmware | UEFI | UEFI | UEFI |
| Secure Boot | Activado | Activado | Desactivado |
| TPM 2.0 | Activado | Desactivado | Desactivado |
| Tarjeta de red | Intel e1000e | Intel e1000e | Intel e1000e |
| Tarjeta de sonido | Sí | No | Sí |

Si el nodo tiene menos que eso, el diálogo ofrece lo que hay. Son buenos valores para empezar, no lo mínimo que funciona. Microsoft pide
[2 núcleos, 4 GB de memoria, 64 GB de disco, Secure Boot y TPM 2.0](https://learn.microsoft.com/en-us/windows/whats-new/windows-11-requirements) para Windows 11, y
[2 GB de memoria y 32 GB de disco](https://learn.microsoft.com/en-us/windows-server/get-started/hardware-requirements) para Windows Server 2025, con 4 GB de memoria recomendados si tiene escritorio (las dos páginas se leyeron en diciembre de 2026).

### Por qué SATA, y lo que cuesta

El disco de una máquina se puede conectar de dos maneras. **VirtIO** es la rápida, hecha para máquinas virtuales. **SATA** es la de un ordenador corriente.
El instalador de Windows no tiene controlador para VirtIO, así que con un disco VirtIO no encuentra dónde instalarse. Con SATA funciona a la primera, y es
lo que propone el diálogo.

Para la mayoría de los usos, deja SATA para el sistema. [Puede pasar a VirtIO después](#pasa-el-sistema-a-virtio). Si la máquina va a trabajar mucho con su disco, como hace una base de datos, añade un segundo disco para los
datos, conectado como VirtIO, cuando los controladores estén instalados. Oxhive añade y saca discos así con la máquina en marcha: mira [Un disco de datos con la máquina en marcha](#un-disco-de-datos-con-la-máquina-en-marcha).

## Instala Windows

1. Pulsa **Create and start** (crear y arrancar). Se abre la pantalla de la máquina.
2. Haz clic en la pantalla y espera a esta línea. Entonces pulsa una tecla, una vez.

   ```text
   Press any key to boot from CD or DVD......
   ```

   Tienes unos segundos. Si pasan, la pantalla termina en `BdsDxe: No bootable option or device was found.` No hay nada roto: elige
   **Reset…** (reinicio forzado) en el menú de la máquina y estate preparado esta vez.

   Si pulsas más de una vez, puede aparecer un menú llamado **Windows Boot Manager**. Pulsa Enter en él.
3. El disco se carga. En un nodo ocupado puede tardar varios minutos, primero con una barra y después con un logotipo.
4. Elige el idioma y después el teclado. El teclado tiene que ser el de la máquina, y conviene que sea el que tienes en las manos: Oxhive envía
   qué tecla pulsaste, y Windows decide qué escribe.
5. En **Select setup option** (selecciona una opción de instalación) deja **Install Windows Server** (instalar Windows Server) y marca **I agree everything will be deleted** (acepto que se borre todo). Habla del disco de esta
   máquina, que está vacío. No puede llegar a las unidades del nodo, ni a las de otras máquinas.
6. Después vienen la edición, la licencia de Microsoft y el disco. Para un servidor con escritorio, elige una edición que diga **Desktop
   Experience** (experiencia de escritorio): sin esas palabras solo hay una línea de órdenes. En la lista de discos hay uno, con el tamaño que le diste.
7. Windows copia sus archivos y se reinicia solo. Sigue desde el disco, porque una máquina nueva prueba primero el disco y después el de instalación. Si vuelve a ofrecer
   arrancar desde el disco de instalación, no pulses nada.

Vimos los pasos 1 a 5 con Windows Server 2025, en una máquina que probaba primero el disco de instalación. Los pasos 6 y 7 no los hemos hecho a mano. Lo que viene después
se hizo con Windows 10 y 11 y con Windows Server 2016, 2019, 2022 y 2025, instalados desde sus discos de evaluación en un disco SATA, con un archivo de respuestas en lugar de una persona.
[Máquinas con Windows](../../WINDOWS.md#from-their-disc) dice qué se probó en cada uno.

### Windows 11 pide una red

El instalador de Windows 11 quiere estar conectado. Con la tarjeta que propone el diálogo, Intel e1000e, lo está: Windows trae su controlador. Si elegiste VirtIO, pulsa **Change or eject…** (cambiar o expulsar) en **Hardware**, junto a
**Disc in the drive** (disco en el lector), y pon el disco de VirtIO. En el instalador, elige instalar un controlador y busca en la carpeta `NetKVM\w11\amd64` del disco.

El Windows 11 que instalamos tenía un archivo de respuestas que le decía que no esperase a una red, así que no hemos visto esa pregunta.

## Instala las cuatro piezas

1. En la página de la máquina, en **Hardware**, pulsa **Change or eject…** y elige el disco `virtio-win`.

   También hay una manera que lo hace todo. Dos minutos después de arrancar, una línea debajo de la pantalla dice lo que le falta a la máquina. Cuando dice que el agente SPICE no
   responde, su botón **Get its tools** (conseguir sus herramientas) pide el disco, lo toma de tu ordenador si el nodo no lo tiene, y lo pone en el lector.
2. Dentro de Windows, abre el disco en el explorador de archivos y ejecuta `virtio-win-guest-tools`. Instala los controladores y los dos agentes.
3. En Oxhive, pulsa **Edit…** (editar) en **Hardware**. En **Screen** (pantalla), cambia **Video card** (tarjeta de vídeo) a **VirtIO, follows the size of the window** (VirtIO, sigue el tamaño de la ventana). Una máquina para Windows se crea con la tarjeta normal,
   porque Windows tiene un controlador para esa desde el primer momento.
4. La página dice que esto espera al próximo arranque. Pulsa **Restart now…** (reiniciar ahora). No basta con reiniciar desde dentro de Windows: la
   máquina tiene que apagarse y volver a arrancar para que cambie su hardware.

> **Cuidado.** Hazlo en este orden. Primero el controlador y después la tarjeta. Con la tarjeta cambiada y sin controlador, la pantalla puede quedarse en un solo tamaño, y
> tendrías que volver a poner la tarjeta de antes. La cambiamos en los dos sentidos en Windows 10 y 11 y en Windows Server 2016 a 2025, con los controladores del disco instalados.

### Cambia la tarjeta de red a VirtIO

Cuando los controladores están dentro, la página de la máquina dice que su tarjeta de red es de las lentas. Pulsa **See what would change…** (ver qué cambiaría) y **Apply** (aplicar). Si la máquina está en marcha, el cambio espera: apágala y arráncala desde
la página.

Para Windows es una tarjeta nueva. Con una dirección por DHCP no hace falta nada más. Una fija hay que volver a escribirla. Si después no hay red, elige en **Edit…** la tarjeta que tenía: Windows la recuerda.

El disco va aparte, porque [necesita un orden](#pasa-el-sistema-a-virtio).

### Haz que el escritorio siga a tu ventana

El instalador de los controladores se deja fuera el ayudante de la pantalla. Si al cabo de un rato la pantalla no toma el tamaño de tu ventana, Oxhive lo nota, y
debajo de la pantalla aparece una línea con un botón. Dice que aquí la pantalla no toma el tamaño de la ventana, porque el ayudante de su controlador, vgpusrv, no está en marcha:

```text
Here the screen does not take the size of the window: the helper of its driver, vgpusrv, is not running.
```

1. Deja el disco `virtio-win` en el lector.
2. Pulsa **Repair it** (repararla), y después **Send the file** (enviar el archivo). Un archivo, `screen-size.cmd`, aparece en el escritorio de Windows. **Read all that it does** (leer todo lo que hace) muestra su texto completo antes de enviarlo.
3. Ábrelo dentro de Windows con doble clic y acepta la pregunta sobre el administrador.
4. Termina con `Done. The screen follows the size of the window now.` (Hecho. Ahora la pantalla sigue el tamaño de la ventana.)

Cambia el tamaño de tu navegador. El escritorio lo sigue.

## Saber que salió bien

Mira estas cinco cosas. Juntas llevan un minuto.

| Dónde | Lo que deberías ver |
|---|---|
| **Guest** (invitado), en la página de la máquina | El nombre de Windows, sus direcciones, y **Guest agent: Answering** (agente invitado: responde) |
| **Hardware**, **Prepared for** (preparada para) | **Windows** |
| Debajo de la pantalla | Ninguna línea que empiece por "Here" (aquí) |
| El menú **Clipboard** (portapapeles), encima de la pantalla | **Copy mine to the machine** (copiar el mío a la máquina) funciona, y el texto se puede pegar dentro |
| La próxima copia de seguridad | No dice **Consistent as after a power cut** (coherente como después de un corte de luz). No lo dijo en ninguno de los seis que instalamos. Si lo dice con el agente respondiendo, [Copias de seguridad](30-backups.md) explica cuánto vale esa copia |

Después saca el disco: **Change or eject…**, **No disc** (ningún disco). Una máquina que depende de un disco no puede arrancar donde falta ese disco.

## Un Windows que ya tenías

Puede venir de otra plataforma ([Importar](16-import.md)), o haberse creado con un Oxhive más antiguo. Si su agente invitado responde, **Hardware** dice **Prepared for**, **Any system** (cualquier sistema), y debajo:
**It has Windows inside. Choose it in Edit, System, and it will cost the node less** (tiene Windows dentro; elígelo en Edit, System, y costará menos al nodo).

Pulsa **Edit…**, y en **System** elige qué Windows es. Si está en marcha, sigue como está y el cambio espera a su próximo arranque desde Oxhive.
Sus discos, sus tarjetas de red y su identidad no cambian.

No sabemos si Windows pide que se active otra vez después de este cambio. Solo se probó con una copia de evaluación. Si te importa la activación de esa máquina,
pruébalo antes con una copia que no tenga red, y ten la clave a mano.

Puedes volver atrás en el mismo lugar, con **Linux, BSD or another** (Linux, BSD u otro).

## Un disco de datos con la máquina en marcha

Lo hicimos con Windows Server 2025, con los controladores de VirtIO y el agente invitado, y Windows no se reinició ni una vez.

1. Añade un disco conectado como **VirtIO**, igual que en [Cambiar una máquina en marcha](12-change-while-running.md). Tardó hasta un minuto en aparecer dentro, en un nodo con una unidad lenta.
2. Windows Server deja un disco nuevo **Offline** (sin conexión), y eso es una regla suya y no un fallo. Como administrador, en PowerShell, mira su número y ponlo en línea. El número
   en estos ejemplos es el 1:

   ```powershell
   Get-Disk
   Set-Disk -Number 1 -IsOffline $false
   Initialize-Disk -Number 1 -PartitionStyle GPT
   New-Partition -DiskNumber 1 -UseMaximumSize -AssignDriveLetter | Format-Volume -FileSystem NTFS -NewFileSystemLabel DATA
   ```

   Para un disco que ya tiene algo, solo las dos primeras. Las dos últimas son para uno vacío.
3. Si lo haces más grande en Oxhive, Windows ve solo el tamaño nuevo, pero su partición se queda como estaba. Para la que tiene la letra T:

   ```powershell
   Resize-Partition -DriveLetter T -Size (Get-PartitionSupportedSize -DriveLetter T).SizeMax
   ```

Para sacarlo, primero déjalo sin conexión, y después sepáralo en Oxhive:

```powershell
Set-Disk -Number 1 -IsOffline $true
```

Si lo separas sin eso, Oxhive se niega: `Its system is using it in T:\. What it has not written yet would be lost: unmount it there first` (su sistema lo está usando en T:\; lo que todavía no ha escrito se perdería: desmóntalo antes ahí). Cuando lo vuelves a conectar,
Windows Server lo deja otra vez sin conexión: ponlo en línea, y sus archivos están ahí.

Si está sin conexión y Windows sigue sin soltarlo, algún programa está mirando el disco. En nuestro caso era el Administrador de tareas. El visor de eventos dice cuál: **Windows Logs** (registros de Windows), **System** (sistema), evento 225 de
**Kernel-PnP**. Ciérralo y separa el disco otra vez.

## Pasa el sistema a VirtIO

Windows solo carga el controlador de su primer disco lo bastante pronto si ya ha usado un disco VirtIO. Y si alguna vez tuvo uno y después arrancó sin él, deja de cargar
el controlador tan pronto y no vuelve a hacerlo por sí mismo. Así que enséñale antes uno pequeño, y deshaz eso:

1. Instala los controladores, como arriba, con el sistema todavía en SATA. Si el disco tiene BitLocker, ten a mano su clave de recuperación.
2. Apaga Windows desde dentro, con `shutdown /s /t 0`. El **Shut down** (apagar) de siempre puede dejarlo medio dormido.
3. Añade un disco de 1 GiB conectado como **VirtIO**, y arranca. En el administrador de dispositivos tiene que aparecer sin ningún aviso.
4. Con el disco pequeño puesto, abre una consola como administrador y ejecuta esto. Si dice que no encuentra la clave, no pasaba nada malo:

   ```text
   reg delete HKLM\SYSTEM\CurrentControlSet\Services\viostor\StartOverride /f
   ```

5. Apágalo otra vez de la misma manera. En el menú del primer disco, pulsa **Change to VirtIO…** (cambiar a VirtIO). El diálogo repite estos pasos, ofrece **Back up now** (hacer una copia de seguridad ahora) y dice si la máquina no tiene otro disco VirtIO. Confirma con **Change to VirtIO**, y arranca.
6. Cuando haya arrancado, saca el disco pequeño y bórralo.

Hecho así, Windows 10 y 11 y Windows Server 2016, 2019, 2022 y 2025 arrancaron desde VirtIO con todo lo que tenían, y también arrancaron después de volver a ponerlos en SATA. Sin el disco pequeño, un
Windows Server 2025 no arrancó: al cabo de unos minutos su pantalla dice **Choose an option** (elige una opción). Sin la orden, tres de los otros no arrancaron cuando ya habían tenido antes un disco VirtIO. Entonces no se pierde nada. Para la máquina, pulsa **Change to SATA…** (cambiar a SATA) en el menú del disco, confírmalo, y arranca como antes.

Estaban recién instalados, en SATA desde el principio. No se probó BitLocker.

Los pasos son los mismos para un Windows que [vino de VMware](16-import.md#directamente-desde-la-otra-plataforma) con su disco en **VMware PVSCSI**: donde dicen SATA, lee el que tenga. Si después no arranca, el menú del
disco lo devuelve a ese. Si sí arrancó y quieres volver más adelante, ejecuta antes dentro la orden que enseña el diálogo; sin ella, nuestro Windows Server 2022 no volvió a arrancar.

## Secure Boot, TPM y BitLocker

**Secure Boot** (arranque seguro) solo deja arrancar sistemas firmados. **TPM 2.0** es un chip que guarda claves; aquí es un archivo en la carpeta de la
máquina, y un programa del nodo hace de chip. Windows 11 pide los dos.

Mientras creas la máquina están en **More settings** (más ajustes). Cuando ha arrancado por primera vez pasan al menú de la máquina, **Firmware
security…** (seguridad del firmware), porque cambiarlos tiene consecuencias.

**BitLocker** cifra el disco desde dentro, con una clave que está en el TPM. Puede estar activado sin que lo hayas elegido, así que mira en la configuración de Windows. Tienes
que saber qué pasa con esa clave:

| Lo que haces | Qué le pasa al TPM | ¿Pedirá la clave de recuperación? |
|---|---|---|
| Restaurar una copia de seguridad | Vuelve con ella | No |
| Mover la máquina a otro nodo | Va con ella | No |
| Copiar la máquina, o crear una de una plantilla | La copia recibe uno vacío | Sí |
| Cambiar Secure Boot o el TPM | Se conserva su contenido, pero el arranque no es el mismo | Sí |

La tabla dice cómo trata Oxhive el TPM. No hemos cifrado un Windows con BitLocker para ver cada caso.

> **Cuidado.** Guarda la clave de recuperación de BitLocker fuera de la máquina antes de necesitarla. Sin ella, nadie puede abrir una copia.

Quien tiene la copia de seguridad también tiene el TPM, y con él puede abrir el disco. Si usas BitLocker para proteger los datos, [cifra también las copias de seguridad](30-backups.md).

## Diez máquinas iguales con Windows

Una plantilla funciona con Windows, con un paso más que con Linux. Cada Windows tiene una identidad propia, y Microsoft pide que se
[quite antes de hacer copias](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/sysprep--generalize--a-windows-installation).

1. Prepara una máquina con todo este capítulo hecho, sus actualizaciones y sus programas. Descifra BitLocker si está activado.
2. Dentro, como administrador, ejecuta lo que dice Microsoft. Windows olvida quién es y se apaga.

   ```text
   %WINDIR%\system32\sysprep\sysprep.exe /generalize /shutdown /oobe
   ```

3. No la vuelvas a arrancar. En su menú elige **Turn into template…** (convertir en plantilla).
4. Crea cada máquina a partir de ella con **New machine…**. En su primer arranque, cada Windows hace sus primeras preguntas.

**Initial configuration…** (configuración inicial), que da a un Linux su usuario y su dirección, la lee cloud-init. Windows no lo tiene, así que déjala vacía.
No hemos hecho este camino entero en Oxhive.

## Qué puede ir mal

**BdsDxe: No bootable option or device was found.** (No se encontró nada desde lo que arrancar.) Nadie pulsó una tecla a tiempo, o no se puede arrancar desde el disco de instalación. Haz un reinicio forzado de la máquina y pulsa una cuando lo pida.

**El instalador empieza otra vez después de haber terminado.** La máquina prueba el disco de instalación antes que el suyo, y alguien pulsó una tecla. Haz un reinicio forzado y no pulses ninguna. Después elige **Disk** (disco)
en **Boot first from** (arrancar primero desde), o saca el disco de instalación.

**The Windows 11 installer will refuse this machine: this node cannot provide Secure Boot or a TPM.** (El instalador de Windows 11 rechazará esta máquina: este nodo no puede dar Secure Boot o un TPM.) Al nodo le falta un paquete. **More settings** dice cuál; para el TPM es `swtpm`, y hay que
reiniciar Oxhive después de instalarlo.

**El instalador no encuentra ningún disco.** El disco está conectado como VirtIO. Mientras no haya nada instalado, lo más rápido es borrar la máquina y crearla con SATA. La otra manera es cambiar el disco de instalación por el de VirtIO
mientras el instalador espera y cargar el controlador de su carpeta `viostor\2k25\amd64`, o `viostor\w11\amd64` para Windows 11, y después volver a poner el disco de Windows. Esa no la hemos probado.

**Windows no tiene red.** Abre su administrador de dispositivos. Una tarjeta con una señal de aviso significa que el controlador no está instalado: mira [Instala las cuatro piezas](#instala-las-cuatro-piezas). Si
el controlador está, el fallo está en la red y no en Windows: mira [Redes de un nodo](41-networks-of-a-node.md).

**`the clipboard is not shared: the SPICE agent does not answer inside (it is missing or stopped)`.** (El portapapeles no se comparte: el agente SPICE no responde dentro; falta o está parado.) Instala las piezas. Si están instaladas, reinicia el servicio del
agente SPICE en los servicios de Windows. Lo vimos pararse una vez, sin averiguar por qué.

**`the clipboard is not shared: the machine has no port for it (Hardware, Edit)`.** (El portapapeles no se comparte: la máquina no tiene un puerto para eso.) **Clipboard and size** (portapapeles y tamaño) está desactivado. Actívalo y reinicia la máquina desde Oxhive.

**`Its system is using the disc and does not let it out: eject it there first, or take it out by force`.** (Su sistema está usando el disco y no lo suelta: expúlsalo antes ahí, o sácalo a la fuerza.) Una ventana o un programa de dentro tiene el disco abierto. Expúlsalo dentro de Windows. A la fuerza, falla lo que
lo estuviera leyendo, y los discos de la máquina no se ven afectados.

**No arranca después de pasar su disco a VirtIO.** Vuelve a ponerlo en SATA, arráncalo, y haz [todos los pasos](#pasa-el-sistema-a-virtio), también la orden: es lo que se olvida.

**Windows Server 2016 muestra un dispositivo con un aviso, "HID Button over Interrupt Driver".** Es la manera en que la máquina dice que se le pueden añadir procesadores, y ese Windows lo toma por otra cosa.
Ningún disco tiene un controlador para él, y nada de lo que probamos depende de él. Déjalo.

**Muestra un menú azul, "Choose an option" (elige una opción), en lugar de arrancar.** Windows lo abre después de dos o tres arranques cortados. Si sabes por qué se cortaron, como un nodo sin corriente,
elige **Continue** (continuar): el nuestro arrancó como siempre.

**Windows pide la clave de recuperación de BitLocker.** Su TPM está vacío o cambió su arranque. Escribe la clave. Si no la tienes, restaura una copia de seguridad de la máquina de antes del cambio: trae
su TPM con ella.

**`Its Oxhive is older and does not know machines for Windows: update it, or take that from the settings of the machine`.** (Su Oxhive es más antiguo y no conoce las máquinas para Windows: actualízalo, o quita eso de los ajustes de la máquina.) La estás moviendo a un nodo con una versión anterior. Actualiza ese nodo.

**Usa procesador y nadie la está usando.** Mira dentro, en el administrador de tareas. Después del primer arranque Windows trabaja un buen rato, y más adelante cuando se actualiza o examina sus
archivos. Una vez tranquilo, un Windows Server 2025 nuestro, con 2 núcleos y
3 GiB y nadie en su pantalla, usaba más o menos un tercio de un núcleo del nodo (de 0.31 a 0.33, en un nodo que era a su vez una máquina virtual). Si el tuyo sigue usando mucho
más al cabo de unas horas, mira **Prepared for** en **Hardware**.

## Pruébalo

**1.** Marta ha creado una máquina para Windows Server con un disco VirtIO, y el instalador muestra una lista de discos vacía. ¿Qué ha pasado, y cuáles son las
dos salidas?

<details><summary>Respuesta</summary>

El instalador no tiene controlador para discos VirtIO. Una salida es borrar la máquina, que todavía está vacía, y crearla con un disco SATA. La otra es poner
el disco de VirtIO en el lector mientras el instalador espera, cargar desde ahí el controlador, y volver a poner el disco de Windows.

</details>

**2.** En una máquina con Windows, desactiva **Clipboard and size** y reiníciala desde Oxhive. ¿Qué deja de funcionar, y cómo lo dice la página? Vuelve a
activarlo.

<details><summary>Respuesta</summary>

El portapapeles, y enviar archivos. Dos minutos después del arranque, una línea debajo de la pantalla dice que la máquina no tiene un puerto para eso, y dónde
cambiarlo. La red y el agente invitado no dependen de esto.

</details>

**3.** Reinicias Windows desde su propio menú después de cambiar **Video card**, y todo sigue igual. ¿Por qué?

<details><summary>Respuesta</summary>

Reiniciar desde dentro no apaga la máquina, y su hardware solo se construye cuando arranca. La página sigue diciendo que el cambio espera. **Restart now…** la
apaga y la vuelve a arrancar.

</details>

## Todos los ajustes que importan a Windows

| Ajuste | Dónde | Para Windows | Cuándo no |
|---|---|---|---|
| **System** | Edit, System | Qué Windows es. El nodo gasta menos, y la página sabe qué se recomienda para él | Cualquier otro sistema: creería estar en Hyper-V. No hace nada en máquinas para ARM |
| **Virtual machines inside it** (máquinas virtuales dentro de ella) | Edit, System | **Yes** (sí) si usas Hyper-V, WSL 2, Windows Sandbox, Docker Desktop, o la integridad de memoria y Credential Guard de Windows: sin esto no arrancan | No usas ninguno. Abre a Windows una parte más del kernel del nodo, así que una máquina nueva no lo tiene |
| **Firmware** | Edit, Startup (arranque) | **UEFI** | Un sistema instalado que arrancaba con BIOS antigua |
| **Secure Boot** | More settings; después, Firmware security… | **On** (activado) en Windows 11 y Server | Controladores sin firma |
| **TPM 2.0** | Lo mismo | **On** en Windows 11 | Si nada lo usa, es un archivo más que proteger |
| **Connected as** (conectado como), del disco | New machine, Add disk (añadir disco) | **SATA** para el sistema, **VirtIO** para los datos | VirtIO en el primer disco mientras Windows no tenga [listo su controlador](#pasa-el-sistema-a-virtio) |
| **Video card** | Edit, Screen | **Standard** (normal) para instalar, **VirtIO** después | Antes de que su controlador esté dentro |
| **Pointer** (puntero) | Edit, Screen | **Exact position** (posición exacta) | Sistemas sin USB |
| **Clipboard and size** | Edit, Screen | **Through the tools of its system** (mediante las herramientas de su sistema) | Si nadie debe pegar en esa máquina |
| **Sound card** (tarjeta de sonido) | Edit, Screen | Solo si alguien va a escuchar. Se oye cuando se pide, en el menú de la pantalla | Servidores |
| **Disc in the drive** | Hardware | Windows, después VirtIO, después ninguno | |
| **Get its tools** | Debajo de la pantalla | Pone el disco de VirtIO en el lector | Solo Windows |
| **Repair it** | Debajo de la pantalla | Hace que el escritorio siga a la ventana | Solo Windows con la tarjeta VirtIO |

Lo que el nodo dice a Windows es un conjunto de doce cosas, y no se eligen una a una. [Máquinas con Windows](../../WINDOWS.md) las enumera. Cuando una máquina se mueve
en marcha, el otro nodo le da exactamente las mismas.

La [clase de procesador](10-machines.md#clase-de-procesador) sí se elige, y Windows nota cuándo cambia: ten antes a mano la clave de recuperación de BitLocker.

## Para saber más

- [Máquinas con Windows](../../WINDOWS.md): lo que el nodo dice a Windows, y todas las medidas. En inglés, como las dos siguientes.
- [La pantalla de las máquinas](../../SCREEN.md): portapapeles, archivos, sonido y tamaño, por dentro.
- [Límites conocidos](../../LIMITS.md): entre ellos, los del TPM.
- Capítulo siguiente: [Importar](16-import.md).
