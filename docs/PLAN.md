# Plan de trabajo

## Principios

1. **Aislamiento.** Cada módulo es un proceso. Si uno cae, el supervisor lo reinicia y los
   demás siguen. Las VMs son procesos de QEMU independientes de todos ellos.
2. **Intención en vez de ajustes.** Cada VM declara lo que necesita y Oxhive decide dónde
   va y explica por qué.
3. **Ante la duda, no perder datos.** Mejor rechazar una operación que adivinar.

Las reglas concretas salen de [LECCIONES.md](LECCIONES.md).

## Módulos

| Crate | Función | Depende de |
|---|---|---|
| `oxhive-vm` | VMs, discos, instantáneas, API y web de un nodo | QEMU |
| `oxhive-supervisor` | Lanza los módulos, los vigila y los reinicia | — |
| `oxhive-cluster` | Miembros, consenso y concesiones de HA | — |
| `oxhive-placement` | Decide y explica en qué nodo va cada VM | — |
| `oxhive-net` | Switches virtuales, redes entre nodos, VLAN y cortafuegos por intención (Linux) | — |
| `oxhive-store` | Bloques replicados con sumas de verificación (**experimental**) | — |

### Contrato de un módulo

- Es un ejecutable que se configura con argumentos y variables de entorno.
- Responde `200` en `GET /healthz`, en loopback y sin sesión.
- Con `--supervised`, se cierra ordenadamente cuando se cierra su entrada estándar
  (funciona igual en Windows y Linux).
- Arranca y sirve lo que pueda aunque los demás módulos no estén.

## Fases

- [x] **1. Nodo único**: VMs, discos, instantáneas, consola, tareas y web.
- [ ] **2. Cimientos modulares**: supervisor, clúster, colocación, red y motor de bloques.
- [ ] **3. Integración**: varios nodos en la web, colocación, mantenimiento y redes compartidas.
- [ ] **4. Continuidad**: copias verificadas, alta disponibilidad y migración en vivo.
- [ ] **5. Administración**: roles, plantillas, contenedores, métricas y alertas.
- [ ] **6. Discos de VM sobre `oxhive-store`**, tras pruebas prolongadas de fallos.

## Catálogo de funciones

El objetivo es cubrir lo que se espera de una plataforma de virtualización, con diseño
propio. **Hecho** significa implementado y con pruebas; «sin probar» se dice siempre.

| Área | Función | Enfoque de Oxhive | Fase | Estado |
|---|---|---|---|---|
| Cómputo | Ciclo de vida, consola, UEFI y BIOS | Procesos QEMU que sobreviven al servidor | 1 | Hecho |
| Cómputo | Aceleración KVM | Preferida en Linux; si falta, emulación | 1 | Sin probar |
| Cómputo | Plantillas y clonado | Clon enlazado o completo, con identidad nueva | 5 | Pendiente |
| Cómputo | Configuración inicial del invitado | Usuario, claves SSH y red al crear | 5 | Pendiente |
| Cómputo | Agente del invitado | Apagado, IP y copias consistentes | 4 | Pendiente |
| Cómputo | Cambios en caliente y paso de GPU/USB | Solo lo que el invitado admita, avisando antes | 5 | Pendiente |
| Cómputo | Encierro de cada QEMU | Landlock y seccomp, como en [WordJS](WORDJS.md) | 4 | Pendiente |
| Cómputo | Contenedores Linux | Módulo aparte, sin privilegios por defecto | 5 | Pendiente |
| Almacenamiento | Discos e instantáneas con la VM parada | qcow2 | 1 | Hecho |
| Almacenamiento | Instantáneas en caliente | Con memoria opcional | 4 | Pendiente |
| Almacenamiento | Varios almacenes: carpeta, NFS, LVM, ZFS | Un módulo por tipo | 5 | Pendiente |
| Almacenamiento | Almacenamiento replicado entre nodos | Cada VM declara copias y fallos a tolerar | 2 y 6 | En curso |
| Red | NAT y puertos publicados | Solo en loopback por defecto | 1 | Hecho |
| Red | Switches por nodo y compartidos, VLAN | Redes por intención | 2 y 3 | En curso |
| Red | Cortafuegos por grupos | Explica por qué algo pasa o se bloquea | 2 y 3 | En curso |
| Clúster | Miembros y consenso | Perder el quórum no reinicia equipos | 2 | En curso |
| Clúster | Colocación y reparto de carga | Decide y explica; sin vaivén | 2 y 3 | En curso |
| Clúster | Modo mantenimiento | Se simula antes; se rechaza si no es seguro | 3 | Pendiente |
| Clúster | Migración en vivo | Comprobación previa y vuelta atrás | 4 | Pendiente |
| Clúster | Alta disponibilidad | Concesiones con época, sin doble arranque | 4 | Pendiente |
| Protección | Copias completas e incrementales | Deduplicadas, cifradas y verificadas | 4 | Pendiente |
| Protección | Restauración de prueba automática | Arranca la copia aislada y lo confirma | 4 | Pendiente |
| Protección | Réplica a otro sitio | Asíncrona, con retraso máximo declarado | 6 | Pendiente |
| Administración | Usuarios, roles y tokens de API | Permisos mínimos y comprobados en un solo sitio | 5 | Pendiente |
| Administración | Auditoría y avisos firmados | Diseño de [WordJS](WORDJS.md) | 5 | Pendiente |
| Administración | Segundo factor y acceso único (OIDC) | Una única ruta de autenticación | 5 | Pendiente |
| Administración | Métricas, histórico y alertas | Integrado, y exportable a Prometheus | 5 | Pendiente |
| Administración | Importar VMs de otras plataformas | Desde VMDK, OVA o qcow2 | 5 | Pendiente |
| Administración | Actualización sin parar VMs | Módulo a módulo, con vuelta atrás | 5 | Pendiente |
| Administración | Supervisión de módulos | Reinicio aislado | 2 | En curso |
| Administración | CLI y API documentada | La web usa solo la API pública | 3 | Parcial |
