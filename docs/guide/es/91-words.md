<!-- made from fb9e336d, text 3a4f0b6eeb9a -->
# Palabras

[English](../91-words.md)

Todas las palabras que explica esta guía, en una o dos líneas, y el capítulo que tiene el resto. No tienes que leerlo en orden. Cuando una palabra te pare en otro capítulo, búscala aquí. Si en inglés se dice de otra manera, está entre paréntesis.

<!-- pending: the word for the memory that a machine takes besides its own, when chapter 13 has it -->

## Dónde vive cada una

![Un nodo tiene máquinas y contenedores. Debajo están las ubicaciones y las redes. Fuera, otro nodo y otro lugar para las copias](img/91-where.svg)

Una palabra casi siempre es de una de estas cajas. Si no sabes qué es algo, pregunta antes en qué caja está.

## Las que se confunden con facilidad

| Estas | Cómo distinguirlas |
|---|---|
| Disco y unidad | Una unidad se puede tocar. Un disco es lo que ve una máquina, y es un archivo o un volumen en una unidad |
| Instantánea y copia de seguridad | Si se quema la unidad, la instantánea se ha perdido y la copia no |
| Nodos emparejados y clúster | Los nodos emparejados se fían uno de otro. Los de un clúster además votan, y tienen que ser tres |
| Apagar y forzar la parada | Lo primero se lo pide al sistema de dentro. Lo segundo corta la corriente |
| Reiniciar y reinicio forzado | La misma diferencia |
| NAT y red | Con NAT una máquina sale sola. En una red está con otras |
| Contraseña y frase de contraseña | La contraseña te deja entrar. La frase de contraseña abre las copias cifradas, y nadie puede darte otra |
| Puerto publicado y regla | Un puerto se publica para una máquina con NAT. Una regla es para una máquina en una red de Oxhive |
| Máquina y contenedor | Una máquina tiene su propio kernel. Un contenedor usa el del nodo |
| Grupo de personas, de máquinas y de tarjetas | Las personas reciben roles, las máquinas comparten reglas del cortafuegos, y las tarjetas comparten el trabajo del cable |
| Red entre nodos y VXLAN | La primera la acuerdan los nodos y va cifrada. La segunda se escribe a mano en cada uno, y no |
| Límite de una máquina y de un proyecto | Uno dice cuánto puede usar una máquina. El otro, cuánto pueden tener juntas todas las máquinas con una etiqueta |
| Máquina enlazada y copia | Una máquina enlazada necesita su plantilla para siempre. Una copia no necesita a nadie |

## De la A a la Z

### A

| Palabra | Qué es | Capítulo |
|---|---|---|
| Acceso remoto (remote access) | Llegar a las máquinas desde un portátil o un teléfono, por un túnel cifrado | [Acceso remoto](45-remote-access.md) |
| Aceptada, de una etiqueta (accepted) | Un administrador ha dicho que esta etiqueta da acceso a esa máquina. Hasta entonces es solo un letrero | [Personas y roles](50-people-and-roles.md) |
| ACME | La manera en que un nodo pide a una autoridad su certificado, y lo renueva, él solo | [Instalarlo](01-install.md) |
| Actividad (Activity) | La lista de lo que se pidió en Oxhive y cómo terminó | [La página](03-the-page.md) |
| Actualización (update) | Cambiar la versión de Oxhive sin parar las máquinas | [Actualizaciones](71-updates.md) |
| Acuerdo (agreement) | Lo que han decidido juntos los nodos de un clúster. Cada uno que vota lo escribe en su disco | [Alta disponibilidad](62-high-availability.md) |
| Agente invitado (guest agent) | Un programa pequeño de dentro de la máquina, que dice sus direcciones, deja quietos sus archivos y la apaga | [Máquinas](10-machines.md) |
| Aislada, de una máquina (isolated) | Arrancada sin red, hasta que una persona la conecta | [Después de un ataque](34-after-an-attack.md) |
| Alta disponibilidad (high availability) | Que una máquina arranque sola en otro nodo cuando se pierde el suyo | [Alta disponibilidad](62-high-availability.md) |
| Apagar (Shut down) | Pedir al sistema de dentro que termine en orden | [Máquinas](10-machines.md) |
| API | La dirección por la que los programas piden al nodo lo mismo que la página | [Automatizar](72-automation.md) |
| Auditoría (Audit) | El registro de quién hizo qué, y cuándo | [Auditoría](54-audit.md) |
| Autoridad (authority) | Quien firma certificados, y es conocido por los navegadores | [Instalarlo](01-install.md) |
| Aviso (alert) | Un mensaje de que algo va mal, o está a punto. Se dice una vez cuando empieza y otra cuando termina | [Cada día](70-every-day.md) |

### B

| Palabra | Qué es | Capítulo |
|---|---|---|
| Bloqueo (lock) | La señal de que una máquina está usando un disco, para que no lo abra nadie más | [Unidades de red](22-network-drives.md) |
| Bucket | El sitio de S3 donde se guardan archivos | [Copias lejos](32-far-copies.md) |

### C

| Palabra | Qué es | Capítulo |
|---|---|---|
| Capacidad (Capacity) | La página que dice qué se va a agotar, y cuándo | [Cada día](70-every-day.md) |
| Carpeta de datos (data folder) | La ubicación que está siempre, donde Oxhive guarda sus ajustes | [Ubicaciones](21-locations.md) |
| Carpeta del nodo (folder of the node) | Una carpeta que una máquina ve desde dentro, porque el nodo lo permite | [Carpetas del nodo](17-folders-of-the-node.md) |
| Catálogo (Catalogue) | La lista de esas fichas: las máquinas que un administrador describió para que las pidan otros | [Un catálogo de máquinas](56-a-catalogue-of-machines.md) |
| Certificado (Certificate) | Lo que demuestra a tu navegador con qué nodo habla | [Instalarlo](01-install.md) |
| Claim | Una de las cosas que el proveedor dice de una persona, como sus grupos | [Cuentas de empresa](52-company-accounts.md) |
| Clave de recuperación (recovery key) | Una clave larga, en papel, que también abre las copias de seguridad cifradas | [Copias de seguridad](30-backups.md) |
| Cloud-init | El programa de dentro de las imágenes de nube que lee quién tiene que ser la máquina | [Plantillas y cloud-init](11-templates-and-cloud-init.md) |
| Clúster (Cluster) | Tres nodos o más, o dos con un tercer voto, que se ponen de acuerdo en cuál tiene en marcha cada máquina protegida | [Alta disponibilidad](62-high-availability.md) |
| Códigos de recuperación (recovery codes) | Palabras que te dejan entrar una vez cada una, sin el teléfono | [Instalarlo](01-install.md) |
| Coherente como después de un corte de luz | Se dice de una copia hecha sin preguntar al sistema de dentro. Arranca como si se hubiera ido la luz | [Copias de seguridad](30-backups.md) |
| Configuración inicial (initial configuration) | El nombre, el usuario y la clave que toma una máquina nueva en su primer arranque | [Plantillas y cloud-init](11-templates-and-cloud-init.md) |
| Confinamiento (confinement) | Las paredes que mantienen el programa de una máquina lejos del resto del nodo | [Proteger el nodo](55-hardening.md) |
| Consola de texto (Text console) | El puerto serie de la máquina, en el navegador | [La pantalla y el teclado](14-screen-and-keyboard.md) |
| Contenedor (container) | Programas apartados de los demás, que usan el Linux del nodo | [Contenedores](18-containers.md) |
| Contenedor de sistema (system container) | Un contenedor que es un Linux pequeño con sus propios servicios | [Un contenedor o una máquina](19-container-or-machine.md) |
| Copia de seguridad (backup) | Una copia entera de una máquina en un instante, que no necesita el original | [Copias de seguridad](30-backups.md) |
| Copia protegida (protected backup) | La que nadie puede borrar desde Oxhive antes de su fecha | [Copias de seguridad](30-backups.md) |
| Copia, de una máquina (copy) | Otra máquina hecha a partir de una, con sus propios discos | [Plantillas y cloud-init](11-templates-and-cloud-init.md) |
| Cortafuegos (Firewall) | Lo que decide qué llamadas llegan a una máquina. Aquí está en el nodo, en cada tarjeta | [El cortafuegos](43-firewall.md) |

### D

| Palabra | Qué es | Capítulo |
|---|---|---|
| Destino, de una unidad de bloques (target) | El nombre con el que un servidor ofrece una unidad de bloques | [Unidades de red](22-network-drives.md) |
| DHCP | El servicio que da una dirección a quien llega a una red | [Las ideas de las redes](40-network-ideas.md) |
| Dirección fija (fixed address) | La que está escrita en la tarjeta de una máquina, y la única que puede usar | [Redes de un nodo](41-networks-of-a-node.md) |
| Dirección IP (IP address) | Los números por los que se encuentra una máquina en una red | [Las ideas de las redes](40-network-ideas.md) |
| Dirección MAC (MAC address) | El número de una tarjeta de red | [Las ideas de las redes](40-network-ideas.md) |
| Dirección privada (private address) | La que solo sirve dentro de una casa o de una oficina | [Las ideas de las redes](40-network-ideas.md) |
| Directorio (Directory) | El servidor de la empresa que tiene las personas y sus grupos. Se le pregunta con LDAP | [Cuentas de empresa](52-company-accounts.md) |
| Disco (disk) | Lo que una máquina ve como una unidad. Para el nodo es un archivo o un volumen | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Disco de instalación (installation disc) | El archivo con el que se instala un sistema. También se llama ISO | [La primera máquina](02-first-machine.md) |
| Disco fino (thin disk) | El que solo ocupa lo que se escribió en él | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Disco separado (detached disk) | Un disco que se sacó de su máquina y se guarda, sin borrarlo | [Cambiarla en marcha](12-change-while-running.md) |
| Dispositivo del nodo (device) | Una tarjeta real o un dispositivo USB que se da a una máquina | [Dispositivos del nodo](26-devices.md) |
| DNS | El servicio que dice qué dirección tiene un nombre | [Las ideas de las redes](40-network-ideas.md) |

### E

| Palabra | Qué es | Capítulo |
|---|---|---|
| En pausa (paused) | Parada en el tiempo, con su memoria. Lo que estaba escribiendo espera | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Ensayo (rehearsal) | Arrancar las copias sin red, o hacer un desastre a propósito, antes del de verdad | [Otro sitio](33-another-site.md) |
| Espejo (mirror) | Dos unidades con los mismos datos. No es una copia de seguridad | [Las unidades del sistema](28-the-drives-of-the-system.md) |
| Etiqueta (tag) | Una palabra que pones a las máquinas, para encontrarlas o para dar acceso a ellas. Para el acceso, la tiene que aceptar un administrador | [Personas y roles](50-people-and-roles.md) |
| Exportación, de NFS (export) | La línea en que un servidor NFS dice qué carpeta comparte, y con quién | [Unidades de red](22-network-drives.md) |
| Exportación, de una máquina (export) | Un archivo con una máquina o sus discos, para llevárselos | [Llevarse una máquina](27-take-a-machine-away.md) |

### F

| Palabra | Qué es | Capítulo |
|---|---|---|
| Ficha, del catálogo (card) | Una máquina que un administrador describió antes, para que la pidan otros | [Un catálogo de máquinas](56-a-catalogue-of-machines.md) |
| Firmware | El primer programa que funciona en una máquina. Busca un sistema y lo arranca | [Máquinas](10-machines.md) |
| Flush | La orden "escríbelo ahora, y dime cuándo ya no se puede perder" | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Forzar la parada (Force stop) | Cortar la corriente de una máquina, sin preguntar a su sistema | [Máquinas](10-machines.md) |
| Frase de contraseña (passphrase) | La frase que abre las copias de seguridad cifradas | [Copias de seguridad](30-backups.md) |

### G

| Palabra | Qué es | Capítulo |
|---|---|---|
| Garantía (guarantee) | Lo que un nodo promete a una máquina, pidan lo que pidan las demás | [Prioridades, garantías y límites](13-priorities-and-limits.md) |
| Grupo, de máquinas (group) | Máquinas con el mismo trabajo, para escribir una regla para todas | [El cortafuegos](43-firewall.md) |
| Grupo, de personas (group) | Personas que reciben los mismos roles | [Personas y roles](50-people-and-roles.md) |
| Grupo, de tarjetas (group) | Varias tarjetas del nodo que trabajan como una, para que pueda fallar un cable | [Redes de un nodo](41-networks-of-a-node.md) |

### H

| Palabra | Qué es | Capítulo |
|---|---|---|
| Hipervisor (hypervisor) | El programa que hace posibles las máquinas: aquí, KVM con QEMU | [Las ideas](00-ideas.md) |
| Huella (fingerprint) | Un número largo que es de un certificado y de ningún otro | [Instalarlo](01-install.md) |

### I

| Palabra | Qué es | Capítulo |
|---|---|---|
| Imagen de nube (cloud image) | Un disco con un sistema ya instalado, que se prepara solo en su primer arranque | [Plantillas y cloud-init](11-templates-and-cloud-init.md) |
| Imagen, de un contenedor (image) | Los archivos de un programa o de un Linux pequeño, con una nota de qué ejecutar | [Contenedores](18-containers.md) |
| Imagen, de un disco (image) | Un disco en un archivo, preparado para hacer una máquina | [Importar](16-import.md) |
| Importancia (Importance) | La palabra que dice qué máquina va primero cuando el nodo no tiene bastante para todas | [Prioridades, garantías y límites](13-priorities-and-limits.md) |
| Instantánea (snapshot) | Cómo estaban los discos en un instante, en la misma unidad | [Instantáneas](24-snapshots.md) |
| IOMMU | La parte del procesador que mantiene una tarjeta dada a una máquina dentro de la memoria de esa máquina. Se activa en el firmware del nodo | [Dispositivos del nodo](26-devices.md) |
| IOPS | Cuántas operaciones hace una unidad en un segundo | [Las ideas del almacenamiento](20-storage-ideas.md) |
| IPv6 | Las direcciones que son más largas, y que muchas máquinas se dan a sí mismas | [IPv6](44-ipv6.md) |
| iSCSI | Una unidad entera prestada por la red, a un solo nodo cada vez | [Unidades de red](22-network-drives.md) |

### J

| Palabra | Qué es | Capítulo |
|---|---|---|
| Journal | Lo que un sistema de archivos estaba a punto de escribir. Se aplica cuando vuelve a arrancar | [Restaurar](31-restore.md) |

### K

| Palabra | Qué es | Capítulo |
|---|---|---|
| Kernel | La parte de un sistema que habla con el hardware. Una máquina tiene el suyo; un contenedor usa el del nodo | [Un contenedor o una máquina](19-container-or-machine.md) |
| KSM | El nodo guarda una vez lo que varias máquinas tienen igual en la memoria | [Cómo debería estar el nodo](74-how-the-node-should-be.md) |
| KVM | La parte de Linux con la que una máquina usa el procesador real | [Las ideas](00-ideas.md) |

### L

| Palabra | Qué es | Capítulo |
|---|---|---|
| LACP | La manera en que un nodo y un switch acuerdan usar varios cables a la vez. También hay que configurar el switch | [Redes de un nodo](41-networks-of-a-node.md) |
| Latencia (latency) | Cuánto espera una operación | [Las ideas del almacenamiento](20-storage-ideas.md) |
| LDAP | La manera de preguntar a un directorio, como Active Directory, quién es alguien | [Cuentas de empresa](52-company-accounts.md) |
| Líder (leader) | El nodo de un clúster que escribe el acuerdo en este momento | [Alta disponibilidad](62-high-availability.md) |
| Límite (limit) | Lo máximo que puede usar una máquina, aunque el nodo esté libre | [Prioridades, garantías y límites](13-priorities-and-limits.md) |
| Llave de acceso (passkey) | Una clave que guarda tu teléfono o tu ordenador, y que ocupa el lugar de la contraseña | [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md) |

### M

| Palabra | Qué es | Capítulo |
|---|---|---|
| Mantenimiento (maintenance) | El estado de un nodo que se está vaciando, o ya está vacío | [Mantenimiento](63-maintenance.md) |
| Máquina (machine) | Un ordenador hecho por un programa, con un sistema propio | [Las ideas](00-ideas.md) |
| Máquina enlazada (linked machine) | La que guarda solo sus diferencias, y lee el resto de su plantilla | [Plantillas y cloud-init](11-templates-and-cloud-init.md) |
| Máquina protegida (protected machine) | La que tiene alta disponibilidad | [Alta disponibilidad](62-high-availability.md) |
| Marca, de una ubicación (mark) | Un archivo pequeño que demuestra que está la unidad correcta | [Ubicaciones](21-locations.md) |
| Máscara (mask) | Lo que dice cuánto de una dirección es la red. Se escribe como `/24` | [Las ideas de las redes](40-network-ideas.md) |
| Mayoría (majority) | Más de la mitad de los nodos que votan | [Alta disponibilidad](62-high-availability.md) |
| Memoria de intercambio (swap) | Una parte de la unidad que se usa como si fuera memoria. Es mucho más lenta | [Encontrar un fallo](80-find-a-fault.md) |
| Menú de arranque (boot menu) | La pregunta del firmware, una vez, de desde dónde arrancar | [La pantalla y el teclado](14-screen-and-keyboard.md) |
| Migración (migration) | Mover una máquina a otro nodo | [Mover máquinas](61-moving-machines.md) |
| Mover aquí (Move here) | Apagar una máquina en un sitio y arrancarla en el otro, sin perder nada | [Otro sitio](33-another-site.md) |
| MTU | El paquete más grande que admite una red. Casi siempre 1500 bytes | [Las ideas de las redes](40-network-ideas.md) |

### N

| Palabra | Qué es | Capítulo |
|---|---|---|
| NAT | Una conexión que sale con la dirección del nodo, y no deja entrar a nadie | [La primera máquina](02-first-machine.md) |
| NFS | Una manera de compartir una carpeta por la red, habitual en Linux y en los aparatos de almacenamiento | [Unidades de red](22-network-drives.md) |
| Nodo (node) | Un ordenador real con Oxhive | [Las ideas](00-ideas.md) |
| Nodos emparejados (paired nodes) | Dos que se fían uno de otro para mover máquinas | [Varios nodos](60-several-nodes.md) |
| Núcleo (core) | Un hilo de trabajo del procesador | [Máquinas](10-machines.md) |
| NVMe | El tipo de unidad más rápido, y la manera de hablar con él | [Las ideas del almacenamiento](20-storage-ideas.md) |
| NVMe sobre TCP (NVMe over TCP) | La misma idea que iSCSI, más nueva y con menos espera | [Unidades de red](22-network-drives.md) |

### O

| Palabra | Qué es | Capítulo |
|---|---|---|
| OIDC | La manera en que el proveedor de la empresa dice quién es alguien | [Cuentas de empresa](52-company-accounts.md) |
| OVA | Un archivo con los discos de una máquina y su descripción, para llevarla a otra plataforma | [Importar](16-import.md) |

### P

| Palabra | Qué es | Capítulo |
|---|---|---|
| Paquete (packet) | Un trozo de lo que se envía, con de quién es y para quién | [Las ideas de las redes](40-network-ideas.md) |
| Plan, de otro sitio (plan) | Qué máquinas de otro sitio arrancan aquí, en qué orden y con qué redes | [Otro sitio](33-another-site.md) |
| Plantilla (template) | Una máquina guardada para hacer otras a partir de ella, que no arranca | [Plantillas y cloud-init](11-templates-and-cloud-init.md) |
| Pool fino (thin pool) | Un sitio de LVM donde los discos son volúmenes | [Ubicaciones](21-locations.md) |
| Préstamo (loan) | El derecho de un nodo a tener en marcha una máquina protegida los próximos segundos. Se renueva todo el tiempo | [Alta disponibilidad](62-high-availability.md) |
| Procesador (processor) | Lo que hace los cálculos de un ordenador | [Máquinas](10-machines.md) |
| Prometheus | Un programa que pide cifras todo el tiempo, y las guarda | [Automatizar](72-automation.md) |
| Protección contra la suplantación (Spoofing protection) | Lo que impide que una máquina use una dirección que no es la suya | [Redes de un nodo](41-networks-of-a-node.md) |
| Proveedor (provider) | El servicio con el que la empresa identifica a la gente. Oxhive le pregunta con OIDC | [Cuentas de empresa](52-company-accounts.md) |
| Proyecto (project) | Un grupo de máquinas con límites, dentro del cual la gente crea las suyas | [Proyectos](51-projects.md) |
| Prueba de restauración (test restore) | Una máquina arrancada desde su copia, sin red, y borrada | [Copias de seguridad](30-backups.md) |
| Puede estar parado (can be off) | Cuánto tiempo puede estar algo parado hasta que vuelve a funcionar | [Un plan de copias de seguridad](35-a-plan-of-backups.md) |
| Puede perder (can lose) | Cuánto trabajo se puede perder: el que va entre la última copia y el fallo | [Un plan de copias de seguridad](35-a-plan-of-backups.md) |
| Puente (bridge) | Un switch hecho por el Linux del nodo, donde se unen máquinas y una tarjeta real | [Máquinas](10-machines.md) |
| Puerto (port) | El número que dice para qué programa de un ordenador es una conexión | [Instalarlo](01-install.md) |
| Puerto publicado (published port) | Un puerto del nodo que lleva a uno de una máquina o de un contenedor | [La primera máquina](02-first-machine.md) |
| Puerto serie (serial port) | La salida de una máquina que es solo texto | [La pantalla y el teclado](14-screen-and-keyboard.md) |

### Q

| Palabra | Qué es | Capítulo |
|---|---|---|
| qcow2 | El formato del archivo de un disco, de QEMU | [Las ideas del almacenamiento](20-storage-ideas.md) |
| QEMU | El programa que es cada máquina | [Las ideas](00-ideas.md) |

### R

| Palabra | Qué es | Capítulo |
|---|---|---|
| RAID | Varias unidades que trabajan como una, para que pueda fallar una | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Ransomware, o programa de secuestro | Un programa que cifra tus archivos y pide dinero | [Después de un ataque](34-after-an-attack.md) |
| Recurso compartido (share) | Lo que una unidad de red ofrece con un nombre | [Unidades de red](22-network-drives.md) |
| Red (network) | Lo que une las máquinas, y a ellas con el resto | [Las ideas](00-ideas.md) |
| Red entre nodos (network between nodes) | Una red que es la misma en varios nodos, cifrada entre ellos | [Redes entre nodos](42-networks-between-nodes.md) |
| Registro, de imágenes (registry) | Un servidor de imágenes de contenedores | [Contenedores](18-containers.md) |
| Regla, de las copias de seguridad (rule) | Cuáles se quedan, y cuánto tiempo | [Copias de seguridad](30-backups.md) |
| Regla, de las máquinas (rule) | Lo que se hace solo con ellas, a una hora o cuando ocurre algo | [Reglas](73-rules.md) |
| Regla, del cortafuegos (rule) | La frase que permite a un grupo llegar a otro | [El cortafuegos](43-firewall.md) |
| Reinicio forzado (Reset) | Pulsar el botón de una máquina, sin preguntar a su sistema | [Máquinas](10-machines.md) |
| Repositorio (repository) | La carpeta donde están las copias de seguridad | [Copias de seguridad](30-backups.md) |
| Rol (role) | Una lista de lo que se puede hacer | [Personas y roles](50-people-and-roles.md) |
| Router | Lo que une dos redes. También se llama puerta de enlace (gateway) | [Las ideas de las redes](40-network-ideas.md) |

### S

| Palabra | Qué es | Capítulo |
|---|---|---|
| S3 | Una manera de guardar archivos por la red que hablan muchos proveedores | [Copias lejos](32-far-copies.md) |
| Sala limpia (clean room) | Arrancar una copia sin red y mirarla antes de que la pueda usar alguien | [Después de un ataque](34-after-an-attack.md) |
| SATA | Una manera de conectar un disco que conocen todos los sistemas | [Máquinas](10-machines.md) |
| Secreto (secret) | Un ajuste cuyo valor no se vuelve a mostrar | [Contenedores](18-containers.md) |
| Secure Boot | Que solo arranquen sistemas con una firma conocida | [Máquinas](10-machines.md) |
| Segunda copia (second copy) | Las copias de seguridad, otra vez, en otro lugar | [Copias lejos](32-far-copies.md) |
| Segundo factor (second factor) | Algo que tienes, y que se pide además de la contraseña | [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md) |
| Señales de un ataque (signs of an attack) | Lo que muestra una copia cuando se cifraron muchos archivos a la vez | [Después de un ataque](34-after-an-attack.md) |
| Servicio (service) | Uno de los programas de Oxhive en un nodo. También, lo que una máquina ofrece a otros | [Cómo funciona por dentro](83-how-it-works.md) |
| Sesión (session) | El tiempo entre iniciar sesión y cerrarla | [Personas y roles](50-people-and-roles.md) |
| Siguiente arranque (next start) | Un arranque pedido en la página. Un reinicio desde dentro no cuenta | [Cambiarla en marcha](12-change-while-running.md) |
| Silencio (silence) | Un aviso que no se dice hasta una hora que tú eliges | [Cada día](70-every-day.md) |
| Sin privilegios (without privileges) | Se dice de un programa que no puede hacer lo que puede el administrador del nodo | [Proteger el nodo](55-hardening.md) |
| Sitio (site) | Un lugar con sus propios servidores, como una tienda y una oficina | [Otro sitio](33-another-site.md) |
| SMART | Lo que una unidad dice de su propia salud | [La salud de las unidades](23-health-of-the-drives.md) |
| SMB | La carpeta compartida de Windows, con usuario y contraseña | [Unidades de red](22-network-drives.md) |
| SSD | Una unidad sin piezas que se mueven | [Las ideas del almacenamiento](20-storage-ideas.md) |
| SSH | Una terminal en otro ordenador, cifrada | [La primera máquina](02-first-machine.md) |
| Suspendida (suspended) | Apagada con su memoria guardada en un archivo, para seguir donde estaba | [Suspender y memoria](25-suspend-and-memory.md) |
| Switch | La caja que une los cables de una red. Una red de Oxhive es uno hecho por un programa | [Las ideas de las redes](40-network-ideas.md) |
| sync, async | Si ese servidor responde cuando los datos están en su unidad, o solo en su memoria | [Unidades de red](22-network-drives.md) |

### T

| Palabra | Qué es | Capítulo |
|---|---|---|
| Tarea (task) | Algo que lleva tiempo, con su número y su resultado | [Automatizar](72-automation.md) |
| Terminal | Donde se escriben órdenes, con un usuario del Linux del nodo | [Instalarlo](01-install.md) |
| Token | Una clave larga para un script, con su propio rol | [Automatizar](72-automation.md) |
| Tomar el relevo (Take over) | Arrancar la copia cuando el otro sitio ya no está. Lo que se hizo después de esa copia se pierde | [Otro sitio](33-another-site.md) |
| TPM | Una caja fuerte pequeña para claves dentro de un ordenador | [Máquinas](10-machines.md) |
| Trim | Que la máquina diga qué bloques ya no usa | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Trozo, de una copia de seguridad (piece) | Una parte de un disco. Los iguales se guardan una vez | [Copias de seguridad](30-backups.md) |
| Trunk | Un puerto de un switch que lleva varias VLAN, cada una con su número | [Las ideas de las redes](40-network-ideas.md) |
| Túnel (tunnel) | Una red que viaja dentro de otra | [Las ideas de las redes](40-network-ideas.md) |

### U

| Palabra | Qué es | Capítulo |
|---|---|---|
| Ubicación (location) | Un sitio del nodo donde puede haber discos | [Ubicaciones](21-locations.md) |
| UEFI | El firmware de los ordenadores de hoy | [Máquinas](10-machines.md) |
| Unidad (drive) | La pieza real donde el nodo guarda las cosas | [Las ideas del almacenamiento](20-storage-ideas.md) |
| Unidad de bloques (drive of blocks) | Una unidad prestada por la red sin archivos. Quien la conecta decide qué hay en ella | [Unidades de red](22-network-drives.md) |
| Unidad de red (network drive) | Una unidad de otro ordenador, que se usa por la red | [Unidades de red](22-network-drives.md) |

### V

| Palabra | Qué es | Capítulo |
|---|---|---|
| Variable | Un ajuste que un programa lee cuando arranca | [Contenedores](18-containers.md) |
| Verificada (Verified) | Se dice de una copia de seguridad que se volvió a leer después de escribirla | [Copias de seguridad](30-backups.md) |
| VirtIO | La manera rápida de conectar discos y tarjetas, hecha para máquinas virtuales | [Máquinas](10-machines.md) |
| VLAN | Una red entre varias que comparten el mismo cable, con un número | [Las ideas de las redes](40-network-ideas.md) |
| Volumen, de almacenamiento (volume) | Un disco en LVM o ZFS, en vez de un archivo | [Ubicaciones](21-locations.md) |
| Volumen, de un contenedor (volume) | El disco donde un contenedor guarda sus datos. Se queda cuando el contenedor se va | [Contenedores](18-containers.md) |
| Votante (voter) | Un nodo que cuenta para la mayoría | [Alta disponibilidad](62-high-availability.md) |
| VPN | Un túnel cifrado de un dispositivo a una red | [Acceso remoto](45-remote-access.md) |
| VXLAN | Un túnel que une las redes de varios nodos, declarado a mano en cada uno, sin cifrado | [Redes de un nodo](41-networks-of-a-node.md) |

### W

| Palabra | Qué es | Capítulo |
|---|---|---|
| Webhook | Una dirección tuya, a la que se envían los avisos | [Automatizar](72-automation.md) |
| What if (y si) | La pregunta a Capacity: si cabría todo si fallara un nodo, o con más máquinas | [Cada día](70-every-day.md) |
| WireGuard | El programa de Linux que cifra lo que va entre los nodos, y a los dispositivos del acceso remoto | [Redes entre nodos](42-networks-between-nodes.md) |

## Pruébalo

Dilo con tus palabras antes de abrir la respuesta.

**1.** "Tengo copias: cada noche hay una instantánea de cada máquina." ¿Qué está mal en esa frase?

<details><summary>Respuesta</summary>

Una instantánea está en la misma unidad que el disco. Si falla la unidad, se pierden los dos. Lo que falta es una copia de seguridad en otro repositorio, y una segunda copia en otro lugar.

</details>

**2.** Una máquina está en la red `office`. Alguien te pide que publiques su puerto 443. ¿Qué respondes?

<details><summary>Respuesta</summary>

Que un puerto se publica para una máquina con NAT. Esta tiene una dirección propia en `office`, así que lo que necesita es una regla que deje a los demás llegar a ella por `tcp/443`.

</details>

## Para saber más

- [Las ideas](00-ideas.md) explica con dibujos las primeras de estas palabras.
- [Desde Proxmox y VMware](90-from-proxmox-and-vmware.md) tiene las mismas cosas con los nombres de esas plataformas.
- El capítulo siguiente, [Ejercicios](92-exercises.md).
