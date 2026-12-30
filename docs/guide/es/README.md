<!-- made from fb9e336d, text 8e36f80b9963 -->
# La guía de Oxhive

[English](../README.md)

Desde la primera máquina en casa hasta un clúster del que depende una empresa. Empieza sin dar nada por sabido: si sabes usar un ordenador, puedes empezar por la primera página. Cada capítulo dice
qué hay que saber antes, y lo enlaza.

> **Cuidado.** Oxhive está en una etapa temprana. Aprende con él, pruébalo, y no pongas en él nada que no puedas perder. Lo que todavía no hace, o hace de una manera que no esperarías, está en los
> [límites conocidos](../../LIMITS.md).

> **Conviene saber.** La guía se escribe primero en inglés, y se va traduciendo. En el mapa, los capítulos que dicen "en inglés" todavía no están en español. La página de Oxhive y las
> páginas técnicas están en inglés.

![Tres rutas: en casa, una empresa pequeña deja fuera varios nodos, y un clúster lee todas las partes](img/00-way.svg)

## Cuál es tu camino

**En casa, un ordenador.** Lee [Primeros pasos](#primeros-pasos) en orden. Después [Máquinas](10-machines.md) y [Plantillas](11-templates-and-cloud-init.md), y [Copias de
seguridad](30-backups.md) antes de guardar ahí nada que importe. El resto puede esperar hasta que lo necesites.

**Una empresa pequeña, uno o dos nodos.** Lo mismo, y después enteros el almacenamiento, las redes y las personas. Rellena la hoja de [Un plan de copias de seguridad](35-a-plan-of-backups.md) antes de la
primera máquina con la que trabaje alguien, y haz la lista de [Proteger el nodo](55-hardening.md) antes de que otros puedan llegar a la página.

**Un clúster, tres nodos o más.** Todo, en orden. Lee [Cómo diseñarlo](82-design.md) antes de comprar nada, y ensaya los [Desastres](81-disasters.md) antes del primero de verdad.

**Vienes de Proxmox o VMware.** Empieza por [la página de equivalencias](90-from-proxmox-and-vmware.md). Dice cómo se llama aquí cada cosa, y qué capítulo la tiene.

**Algo está roto ahora.** Ve a [Encontrar un fallo](80-find-a-fault.md), o a [Desastres](81-disasters.md) si no arranca nada.

## El mapa

El tiempo es de lectura, sin los ejercicios.

### Primeros pasos

| Capítulo | Podrás | |
|---|---|---|
| [00 Las ideas](00-ideas.md) | Decir qué son una máquina, un contenedor, un nodo, una red y una copia de seguridad | 9 min |
| [01 Instalarlo](01-install.md) | Convertir un ordenador vacío en un nodo, y tener abierta su página, con seguridad | 22 min |
| [02 La primera máquina](02-first-machine.md) | Ir de una página vacía a un Linux en el que puedes entrar | 13 min |
| [03 La página](03-the-page.md) | Encontrar cualquier cosa en ella, también con el teclado | 10 min |

### Máquinas y contenedores

| Capítulo | Podrás | |
|---|---|---|
| [10 Máquinas](10-machines.md) | Entender y cambiar cada parte de una máquina | 20 min |
| [11 Plantillas y cloud-init](11-templates-and-cloud-init.md) | Crear diez máquinas iguales sin instalar diez veces | 16 min |
| [12 Cambiarla en marcha](12-change-while-running.md) | Dar memoria, discos y tarjetas sin apagarla | 15 min |
| [13 Prioridades, garantías y límites](13-priorities-and-limits.md) | Evitar que una máquina frene a las demás | 15 min |
| [14 La pantalla y el teclado](14-screen-and-keyboard.md) | Trabajar dentro de una máquina desde el navegador | 15 min |
| [15 Windows](15-windows.md) | Instalar un Windows bien preparado | 21 min |
| [16 Importar](16-import.md) | Traer máquinas de otra plataforma | 9 min |
| [17 Carpetas del nodo](17-folders-of-the-node.md) | Dejar que una máquina vea una carpeta del nodo | 7 min |
| [18 Contenedores](18-containers.md) | Poner en marcha una web con su base de datos en dos contenedores | 27 min |
| [19 Un contenedor o una máquina](19-container-or-machine.md) | Elegir entre los dos, y decir por qué | 6 min |
| [28 Android](28-android.md) | Usar un Android desde el navegador, con el dedo o el ratón | 6 min |

### Almacenamiento

| Capítulo | Podrás | |
|---|---|---|
| [20 Las ideas del almacenamiento](20-storage-ideas.md) | Saber qué ocurre entre una máquina y la unidad | 8 min |
| [21 Ubicaciones](21-locations.md) | Elegir dónde se guardan los discos, y moverlos | 13 min |
| [22 Unidades de red](22-network-drives.md) | Usar el almacenamiento de otro ordenador | 17 min |
| [23 La salud de las unidades](23-health-of-the-drives.md) | Saber que una unidad está fallando antes de que falle | 8 min |
| [24 Instantáneas](24-snapshots.md) | Probar algo arriesgado y volver atrás | 10 min |
| [25 Suspender y memoria](25-suspend-and-memory.md) | Apagar una máquina sin cerrar nada, y volver a un instante con ella en marcha | 10 min |
| [26 Dispositivos del nodo](26-devices.md) | Dar a una máquina un dispositivo USB o una tarjeta del nodo | 8 min |
| [27 Llevarse una máquina](27-take-a-machine-away.md) | Irte con una máquina como OVA, qcow2 o raw, y comprobar que llegó entera | 7 min |
| [28 Ha fallado una unidad del sistema](28-the-drives-of-the-system.md) | Cambiar una de las dos unidades del nodo con las máquinas en marcha, o añadir la segunda | 10 min |

### Copias de seguridad

| Capítulo | Podrás | |
|---|---|---|
| [30 Copias de seguridad](30-backups.md) | Tener copias que se hacen, se comprueban y se cifran solas | 27 min |
| [31 Restaurar](31-restore.md) | Elegir el camino de vuelta adecuado para cada desastre | 19 min |
| [32 Copias lejos](32-far-copies.md) | Sobrevivir a la pérdida de todo el nodo | 19 min |
| [33 Otro sitio](33-another-site.md) | Tener máquinas listas en otro lugar | 18 min |
| [34 Después de un ataque](34-after-an-attack.md) | Volver sin traer contigo al atacante | 10 min |
| [35 Un plan de copias de seguridad](35-a-plan-of-backups.md) | Decidir cuánto se puede perder, y ensayarlo | 8 min |

### Redes

| Capítulo | Podrás | |
|---|---|---|
| [40 Las ideas de las redes](40-network-ideas.md) | Leer una dirección, una máscara, un router, una VLAN | 12 min |
| [41 Redes de un nodo](41-networks-of-a-node.md) | Unir máquinas y llevarlas a tu red | 18 min |
| [42 Redes entre nodos](42-networks-between-nodes.md) | Tener una sola red en varios nodos | 13 min |
| [43 El cortafuegos](43-firewall.md) | Decir quién puede llegar a quién | 19 min |
| [44 IPv6](44-ipv6.md) | Usarlo donde merece la pena | 9 min |
| [45 Acceso remoto](45-remote-access.md) | Entrar desde un portátil o un teléfono | 10 min |
| [46 El mapa de las redes](46-map-of-the-networks.md) | Saber qué se queda sin red si falla un cable | 8 min |

### Personas y seguridad

| Capítulo | Podrás | |
|---|---|---|
| [50 Personas y roles](50-people-and-roles.md) | Dar a cada persona lo que necesita, y nada más | 17 min |
| [51 Proyectos](51-projects.md) | Dejar que un equipo cree sus máquinas, hasta un límite | 12 min |
| [52 Cuentas de empresa](52-company-accounts.md) | Usar las cuentas que la gente ya tiene | 15 min |
| [53 Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md) | Dejar fuera a quien robe una contraseña | 12 min |
| [54 Auditoría](54-audit.md) | Saber quién hizo qué | 11 min |
| [55 Proteger el nodo](55-hardening.md) | Cerrar lo que no tiene que estar abierto | 15 min |
| [56 Un catálogo de máquinas](56-a-catalogue-of-machines.md) | Dejar que cualquiera pida una máquina ya preparada, hasta un día | 12 min |

### Varios nodos

| Capítulo | Podrás | |
|---|---|---|
| [60 Varios nodos](60-several-nodes.md) | Unir nodos y administrarlos desde una página | 9 min |
| [61 Mover máquinas](61-moving-machines.md) | Llevar a otro nodo una máquina en marcha | 10 min |
| [62 Alta disponibilidad](62-high-availability.md) | Hacer que una máquina arranque en otro sitio cuando se pierde su nodo | 18 min |
| [63 Mantenimiento](63-maintenance.md) | Vaciar un nodo, repararlo y devolverlo al trabajo | 7 min |

### Llevarlo, y hacerse un experto

| Capítulo | Podrás | |
|---|---|---|
| [70 Cada día](70-every-day.md) | Saber qué mirar cada día, semana y mes | 19 min |
| [71 Actualizaciones](71-updates.md) | Cambiar la versión sin parar las máquinas | 10 min |
| [72 Automatizar](72-automation.md) | Hacer con un script lo que haces con la página | 9 min |
| [73 Reglas](73-rules.md) | Tener las máquinas encendidas solo cuando se usan, y que te avisen de lo que importa | 14 min |
| [74 Cómo debería estar el nodo](74-how-the-node-should-be.md) | Corregir el sistema que hay debajo de Oxhive sin quedarte fuera | 15 min |
| [80 Encontrar un fallo](80-find-a-fault.md) | Ir del síntoma a la causa | 46 min |
| [81 Desastres](81-disasters.md) | Mantener la calma cuando se pierde un nodo, una unidad o una clave | 13 min |
| [82 Cómo diseñarlo](82-design.md) | Calcular el tamaño de nodos, redes y unidades | 10 min |
| [83 Cómo funciona por dentro](83-how-it-works.md) | Saber qué sigue en marcha si muere cada parte | 6 min |

### Para consultar

| Capítulo | Qué contiene | |
|---|---|---|
| [90 Desde Proxmox y VMware](90-from-proxmox-and-vmware.md) | Cómo se llama aquí cada cosa | 10 min |
| [91 Palabras](91-words.md) | Todas las palabras que explica esta guía | 20 min |
| [92 Ejercicios](92-exercises.md) | Práctica más larga, que une varios capítulos | 5 min |

## Cómo está hecho un capítulo

Primero la idea, con un dibujo. Después un caso real, paso a paso, con la manera de saber que salió bien. Después todas las funciones, con una tabla al final. Después los mensajes de lo que va mal. La última
parte es probarlo tú, con las respuestas plegadas.

Los ejemplos usan nombres inventados, y direcciones como `192.0.2.10` que no son de nadie. Pon las tuyas en su lugar.

Las páginas técnicas, en [docs](../../), dicen cómo está hecha cada parte y qué se probó. La guía las enlaza al final de cada capítulo. Si escribes o corriges un capítulo, lee antes [cómo se escribe y se dibuja
esta guía](../STYLE.md).
