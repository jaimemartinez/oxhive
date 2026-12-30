<!-- made from abaf4bd5, text 6f385f067deb -->
# Desde Proxmox y VMware

[English](../90-from-proxmox-and-vmware.md)

Esta página es para quien ya conoce Proxmox VE o VMware vSphere. Dice cómo se llama aquí cada cosa, qué funciona de otra manera, y qué no vas a encontrar. Con ella puedes leer cualquier otro
capítulo sin empezar de cero.

Lo que se dice de los otros dos se leyó en sus propias páginas el 25 de diciembre de 2026: el manual de Proxmox VE 9.3.1 y el de vSphere 8.0. Cada tabla las enlaza (en inglés). Lo que tienen y no se nombra aquí no se miró.

## La idea: quién manda

Encontrarás las mismas máquinas, discos y redes. Lo que más cambia es dónde se guardan las decisiones.

![Los nodos de Proxmox comparten una configuración, vSphere tiene vCenter sobre sus hosts, y en Oxhive cada nodo guarda la suya y se emparejan](img/90-who.svg)

- **En Proxmox VE** los nodos de un clúster comparten una configuración, en un sistema de archivos que está en todos ([pmxcfs](https://pve.proxmox.com/pve-docs/chapter-pvecm.html)).
- **En vSphere** un servidor aparte, vCenter, une los hosts y los administra. De él vienen funciones como vMotion y vSphere HA
  ([su infraestructura](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-virtual-machine-administration/introduction-to-vmware-vsphere-virtual-machines/virtual-machines-and-the-virtual-infrastructure.html)).
- **En Oxhive** cada nodo tiene sus propias máquinas, sus propios usuarios y su propia página. Dos nodos [emparejados](60-several-nodes.md) pueden pasarse máquinas, y uno puede administrar el otro si ese lo permite.
  Un [clúster](62-high-availability.md) es un segundo paso, y solo decide dónde funcionan las máquinas protegidas.

Así que un nodo solo no pierde nada: no pide permiso a nadie para arrancar sus máquinas. A cambio, un usuario que creas en `north` no existe en `south`.

## Trae las tuyas, sin un fin de semana duro

![Cinco pasos: aprende en un nodo de sobra, trae una máquina, haz su copia y restáurala, trae el resto en grupos, y apaga las viejas](img/90-move-in.svg)

Este es un camino para un clúster pequeño con el que trabaja alguien. No se borra nada en el lugar viejo hasta el final.

1. **Aprende en un ordenador que se pueda borrar.** Haz con él [Primeros pasos](README.md#primeros-pasos). Lee [Límites conocidos](../../LIMITS.md) (en inglés), y la lista de [lo que no está aquí](#lo-que-no-está-aquí), antes de prometer nada a nadie.
2. **Elige una máquina que no eche en falta nadie**, apágala allí, y tráela con [Importar](16-import.md). Las dos no están nunca encendidas a la vez con la misma dirección.
3. **Haz su copia de seguridad y [restáurala](31-restore.md)**, antes de traer la segunda. Aquí no se leen las copias de la otra plataforma. Guarda el programa que las lee todo el tiempo que tengas que guardarlas.
4. **Escribe las reglas de su red.** Nadie puede llamar a una máquina que está en una red de Oxhive [hasta que lo dice una regla](43-firewall.md).
5. **Trae el resto en grupos que trabajan juntos**, los menos importantes primero. Deja una semana entre grupos.
6. **Apaga las viejas**, y déjalas apagadas un mes antes de borrarlas.

**Cómo saber que salió bien.** Después del paso 3 tienes una máquina que nació en la otra plataforma, funciona aquí, y ha vuelto una vez desde una copia hecha aquí. Si no puedes hacer eso con una, no sigas con diez.

## Cómo se llama cada cosa

### Máquinas

| Proxmox VE | vSphere | Aquí | Qué es distinto |
|---|---|---|---|
| Virtual machine, VM ID | Virtual machine | [Máquina](10-machines.md), y su número | El número es de cada nodo. Dos nodos pueden tener una 100 cada uno |
| Full clone | Clone | [Copia](11-templates-and-cloud-init.md) | De una máquina apagada, o [tal como está ahora](11-templates-and-cloud-init.md#una-copia-de-una-máquina-en-marcha) si está en marcha |
| Linked clone | [Linked virtual machine](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere-sdks-tools/8-0/web-services-sdk-programming-guide/virtual-machine-management/linked-virtual-machines/creating-a-linked-virtual-machine/creating-a-linked-virtual-machine-from-a-snapshot.html) | [Máquina enlazada](11-templates-and-cloud-init.md) | Siempre desde una plantilla |
| Template | Template | [Plantilla](11-templates-and-cloud-init.md) | |
| Cloud-Init | | [Configuración inicial](11-templates-and-cloud-init.md) | |
| QEMU guest agent | VMware Tools | [Agente invitado](10-machines.md#el-agente-invitado) | El mismo programa que en Proxmox VE. Quita VMware Tools |
| Start at boot, start and shutdown order | | [Arrancar con el nodo](10-machines.md#arrancar-con-el-nodo) | |
| Container (LXC) | | [Contenedor](18-containers.md) | Nunca con privilegios. De sistemas, o de imágenes como las de Docker Hub |
| Directory mapping (virtiofs) | | [Carpeta del nodo](17-folders-of-the-node.md) | |

De [Máquinas virtuales](https://pve.proxmox.com/pve-docs/chapter-qm.html) y [Contenedores](https://pve.proxmox.com/pve-docs/chapter-pct.html) de Proxmox VE, y
[La vida de una máquina virtual](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-virtual-machine-administration/introduction-to-vmware-vsphere-virtual-machines/virtual-machine-lifecycle.html) de vSphere.

### Almacenamiento y copias de seguridad

| Proxmox VE | vSphere | Aquí | Qué es distinto |
|---|---|---|---|
| Storage, con su storage ID | Datastore | [Ubicación](21-locations.md) | Una carpeta, una [unidad de red](22-network-drives.md), un thin pool de LVM o un dataset de ZFS |
| Content type `iso`, `import` | | [Imágenes](02-first-machine.md), [Importar](16-import.md) | No están en una ubicación |
| | Storage vMotion | [Mover un disco](21-locations.md#mueve-un-disco) | En marcha, salvo que tenga instantáneas |
| Snapshot | Snapshot | [Instantánea](24-snapshots.md) | De los discos, o también [con la memoria](25-suspend-and-memory.md). Para volver solo con los discos, la máquina tiene que estar apagada. Puede hacerlas una regla |
| Backup, con `vzdump` | | [Copia de seguridad](30-backups.md) | Cada una está completa, y los trozos iguales se guardan una vez |
| `keep-daily`, `keep-weekly`… | | [Cuáles se quedan](30-backups.md#cuáles-se-quedan) | Muestra lo que borraría antes de que guardes |
| Protected backup | | [Protegida](30-backups.md#copias-que-nadie-puede-borrar) | Hasta una fecha, y nadie puede adelantar esa fecha desde Oxhive. Quien es `root` en el nodo sí puede [borrar los archivos](30-backups.md#copias-que-nadie-puede-borrar) |
| Proxmox Backup Server | | [Copias lejos](32-far-copies.md) | Otro servidor de Oxhive, S3 o una carpeta |
| Live restore | | [Start from the backup…](31-restore.md#en-segundos-desde-la-copia) (arrancar desde la copia) | |
| Storage replication | | [Otro sitio](33-another-site.md) | Cualquier tipo de ubicación, cifrado, y con un plan que se ensaya |

De [Almacenamiento](https://pve.proxmox.com/pve-docs/chapter-pvesm.html), [Copias de seguridad](https://pve.proxmox.com/pve-docs/chapter-vzdump.html) y [Replicación](https://pve.proxmox.com/pve-docs/chapter-pvesr.html) de Proxmox VE, y
[Storage vMotion](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vcenter-and-host-management/migrating-virtual-machines/migration-with-vmotion/migration-with-storage-vmotion.html) de vSphere.

### Redes

| Proxmox VE | vSphere | Aquí | Qué es distinto |
|---|---|---|---|
| VNet | Port group | [Red](41-networks-of-a-node.md) | Tú dices a qué llega: solo este nodo, o una tarjeta física, con VLAN o sin ella |
| VXLAN zone | | [Red entre nodos](42-networks-between-nodes.md) | Cifrada |
| Aplicar los cambios pendientes | | [Un cambio del que te arrepientes](41-networks-of-a-node.md#un-cambio-del-que-te-arrepientes-se-deshace-solo) | Si no lo confirmas, se deshace solo |
| Firewall, `enable: 1` | | [Cortafuegos](43-firewall.md) | No hay nada que activar. En Proxmox VE está desactivado hasta que lo activas |
| Security group, IP set | | [Grupo](43-firewall.md#grupos) | Un grupo está hecho de máquinas, y no de reglas o direcciones |
| `ipfilter` | | **Spoofing protection** (protección contra la suplantación) | Activada desde el principio, en cada tarjeta |

De [Redes por software](https://pve.proxmox.com/pve-docs/chapter-pvesdn.html) y [Cortafuegos](https://pve.proxmox.com/pve-docs/chapter-pve-firewall.html) de Proxmox VE, y
[Grupos de puertos](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere-sdks-tools/8-0/web-services-sdk-programming-guide/vsphere-networks/virtual-switches-1/port-groups.html) de vSphere.

### Personas

| Proxmox VE | vSphere | Aquí | Qué es distinto |
|---|---|---|---|
| Usuario del realm `pam` | | Tu propio usuario | Los usuarios del Linux del nodo no entran en la página |
| Realm: LDAP, Active Directory, OpenID Connect | Identity provider | [Cuentas de la empresa](52-company-accounts.md) | |
| Role | Role | [Rol](50-people-and-roles.md) | Sobre máquinas, etiquetas, redes o ubicaciones. Todo se suma, y nada quita |
| Resource pool | | [Etiqueta](50-people-and-roles.md#3-un-grupo-y-una-etiqueta) o [proyecto](51-projects.md) | Un proyecto también tiene límites |
| API token | | [Token](72-automation.md) | Con un rol propio, y nunca con más acceso que tú |

De [Usuarios](https://pve.proxmox.com/pve-docs/chapter-pveum.html) de Proxmox VE y [Permisos](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-security/vsphere-permissions-and-user-management-tasks/understanding-authorization-in-vsphere.html) de vSphere.

### Varios nodos

| Proxmox VE | vSphere | Aquí | Qué es distinto |
|---|---|---|---|
| Node | Host | [Nodo](60-several-nodes.md) | |
| Cluster, para administrar varios desde una página | vCenter Server | [Nodos emparejados](60-several-nodes.md) | No necesitan mayoría. Bastan dos |
| Online migration | vMotion | [Mover una máquina](61-moving-machines.md) | Los nodos solo tienen que estar emparejados |
| High availability | vSphere HA | [Alta disponibilidad](62-high-availability.md) | [Mira abajo](#qué-pasa-cuando-un-nodo-se-queda-aislado) |
| Maintenance mode | Maintenance mode | [Mantenimiento](63-maintenance.md) | Antes muestra el plan, y lo que estaría en peligro |
| | Shares | [Importancia](13-priorities-and-limits.md) | Tres palabras, o un número si lo prefieres |

De [Clústeres](https://pve.proxmox.com/pve-docs/chapter-pvecm.html) y [Alta disponibilidad](https://pve.proxmox.com/pve-docs/chapter-ha-manager.html) de Proxmox VE, y
[Recursos](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-resource-management/managing-resource-pools.html) de vSphere.

## Qué pasa cuando un nodo se queda aislado

Los tres arrancan en otro las máquinas de un nodo perdido. Se diferencian en lo que hace el nodo que está vivo, pero aislado de los demás:

| | El nodo que se queda aislado |
|---|---|
| **Proxmox VE** | [Se reinicia](https://pve.proxmox.com/pve-docs/chapter-ha-manager.html), con un watchdog, después de 60 segundos sin mayoría. Su manual cuenta unos 2 minutos para notar un fallo y arrancar en otro sitio |
| **vSphere** | Nota que está solo, y hace con sus máquinas [lo que elegiste para ese caso](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-availability/creating-and-using-vsphere-ha-clusters/how-vsphere-ha-works/determining-responses-to-host-issues.html) |
| **Oxhive** | [Termina las máquinas protegidas](62-high-availability.md#qué-hace-el-nodo-que-se-queda-aislado) en menos de 20 segundos, y nada más. El nodo y sus otras máquinas siguen |

Si lo proteges todo por costumbre, un fallo de la red lo parará todo. Protege lo que lo necesita.

## Las órdenes que tienes en los dedos

Aquí no hay `qm`. El nodo tiene una orden llamada `oxhive`, pero no es para las máquinas: `oxhive status` dice si funciona cada servicio de Oxhive, y eso es todo lo que se le pide. Lo que haría una orden se pide por [la API](72-automation.md), con las dos funciones `ox` y `ox_do` de ese capítulo en el archivo `ox.sh`. Estas son las habituales, con la máquina 100:

```sh
. ./ox.sh
ox GET /vms | jq -r '.[] | [.id, .settings.name, .status] | @tsv'  # qm list
ox GET /vms/100 | jq .settings                                     # qm config 100
ox_do POST /vms/100/power/start                                    # qm start 100
ox_do POST /vms/100/disks/0/resize '{"size_gib": 2}'               # qm disk resize 100 scsi0 2G
ox_do POST /vms/100/snapshots '{"name": "before-upgrade"}'         # qm snapshot 100 before-upgrade
ox_do POST /vms/100/backups                                        # vzdump 100
ox_do POST /vms/100/power/stop
ox_do POST /vms/100/snapshots/before-upgrade/rollback              # qm rollback 100 before-upgrade
ox_do POST /vms/100/clone '{"name": "web-02", "linked": false}'    # qm clone 100 101 --full
```

La línea `power/stop` corta la corriente. Está ahí porque una instantánea se restaura con la máquina apagada. Para apagarla en orden, pide `power/shutdown`: su sistema tiene que responder.

Cada línea se ejecutó tal como está aquí, en una máquina creada para eso.

| Mirabas | Aquí |
|---|---|
| `/etc/pve` | `/etc/oxhive` para los servicios, y `/var/lib/oxhive` para las máquinas. No cambies el segundo a mano |
| `pvecm status` | **Nodes** (nodos), **Cluster** (clúster) |
| El archivo de una máquina | Su página, o la segunda línea del bloque de arriba. No se edita ningún archivo |

## Lo que no está aquí

Algunas de estas cosas están aquí con otro nombre, y otras faltan. Pregúntate si necesitas alguna antes de traer nada:

| Tenías | Aquí |
|---|---|
| Un dispositivo PCI, como una tarjeta gráfica, o un dispositivo USB dado a una máquina | **Give…** (dar), en **Devices** (dispositivos) de la máquina: [Dispositivos del nodo](26-devices.md). Nadie ha probado aquí una tarjeta gráfica real. Mientras tanto la máquina no se mueve, y la alta disponibilidad no la protege |
| Una instantánea con la memoria, o la hibernación | **With its memory, to return to it running** (con su memoria, para volver a ella en marcha), cuando haces una instantánea, y **Suspend…** (suspender): [Suspender, e instantáneas con memoria](25-suspend-and-memory.md) |
| El reparto automático, con vSphere DRS | Las máquinas las mueves tú. **Nodes** muestra la carga de cada uno <!-- pending: change this row and the next one when the balance between nodes is joined --> |
| Afinidad: estas dos juntas, o nunca juntas | Elige tú el nodo de cada una. La alta disponibilidad no lo tiene en cuenta |
| Reservas de procesador o de memoria | **Always at least** (siempre al menos) y **Memory that is always its own** (memoria que es siempre suya): [Garantías](13-priorities-and-limits.md#una-garantía) |
| Ballooning | Lo que una máquina tiene libre vuelve solo al nodo, y un nodo que va justo [pide más](../../RESOURCES.md#memory-given-back) (en inglés). A mano, [recuperas memoria](12-change-while-running.md#la-memoria-con-más-detalle) |
| Almacenamiento repartido entre los nodos, como Ceph o vSAN | Una [unidad de red](22-network-drives.md) que sea segura por sí misma |
| vSphere Fault Tolerance: una segunda máquina al paso de la primera | La alta disponibilidad, que la arranca otra vez |
| QDevice, un almacén de latidos o un testigo: un voto sin un nodo | El [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto), en la unidad compartida o en un testigo |
| El asistente de importación que lee un ESXi, también con el arranque mientras llega (*live import*) | **From another platform…** (desde otra plataforma): [Directamente desde la otra plataforma](16-import.md#directamente-desde-la-otra-plataforma). También varias a la vez |

## Qué puede ir mal los primeros días

**Nadie llega a la máquina, y en el otro lugar funcionaba.** Su red no deja entrar nada. En **Networks** (redes), **Why does this not arrive?** (¿por qué no llega esto?) dice [dónde se para, y si falta una regla](43-firewall.md#por-qué-no-funciona).

**Un Windows de VMware no encuentra su disco.** [Tráelo desde el servidor](16-import.md#directamente-desde-la-otra-plataforma), para que su disco conserve el controlador que tenía.

**Arranca, y no tiene red.** Su tarjeta es otra, con otro nombre y otra dirección. [Importar](16-import.md#el-primer-arranque) dice dónde corregirlo.

**Un usuario no existe en el otro nodo.** Los usuarios son de cada nodo. Administra un nodo [desde el otro](60-several-nodes.md), o usa las [cuentas de la empresa](52-company-accounts.md) en los dos.

**Con dos nodos, la alta disponibilidad paró las máquinas.** Cuando se pierde uno de dos, el otro no es una mayoría sin un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto). Mira [Por qué tres nodos](62-high-availability.md#por-qué-tres-nodos).

## Pruébalo

**1.** En Proxmox VE tenías dos nodos y un QDevice, con todo en alta disponibilidad. Tienes los mismos dos servidores para Oxhive. ¿Qué haces?

<details><summary>Respuesta</summary>

Instala un [testigo](62-high-availability.md#con-dos-nodos-un-tercer-voto) donde estaba el QDevice. Si los dos servidores tienen una unidad de NFS 4, esa unidad puede tener el voto y el otro ordenador no hace falta. Sin una unidad compartida, ninguna máquina podría arrancar en el otro servidor: entonces dos nodos emparejados, con [copias preparadas en el otro](33-another-site.md), son una buena forma, y alguien tiene que pulsar el botón.

</details>

**2.** Una máquina vino de vSphere, está en la red `office`, y no responde a `ping`. Desde la máquina puedes abrir cualquier página. ¿Hay algo roto?

<details><summary>Respuesta</summary>

No. A lo que llama una máquina se le deja salir, y lo que la llama a ella necesita una regla. Escribe una para `icmp` si quieres el `ping`, y una para cada servicio al que tengan que llegar otros.

</details>

**3.** Tenías la costumbre de hacer una instantánea con la memoria, cambiar algo, y volver a la máquina tal como estaba en marcha. ¿Qué cambia aquí?

<details><summary>Respuesta</summary>

Nada, si la haces **With its memory, to return to it running**: vuelve sin apagar la máquina, y sus programas siguen desde ese instante. Una instantánea normal solo tiene los discos. Apagas la máquina para volver, y arranca como después de un corte de luz. Con el [agente invitado](10-machines.md#el-agente-invitado), su sistema escribe lo que está pendiente antes de la instantánea, así que arranca más limpia.

</details>

## Para saber más

- [Lecciones](../../LESSONS.md): fallos que tuvo la gente en las dos plataformas, con sus enlaces, y lo que se decidió aquí para cada uno. En inglés.
- [El plan](../../PLAN.md): qué está hecho, y con qué se probó. En inglés.
- El capítulo siguiente, [Palabras](91-words.md).
