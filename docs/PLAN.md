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
- [ ] **2. Cimientos modulares**: supervisor, clúster, colocación, red y motor de bloques,
      cada uno con sus pruebas de fallo.
- [ ] **3. Integración**: varios nodos en la web, colocación automática, mantenimiento y
      redes compartidas entre nodos.
- [ ] **4. Continuidad**: copias verificadas, alta disponibilidad y migración en vivo.
- [ ] **5. Administración**: usuarios y roles, plantillas y clonado, métricas y alertas.
- [ ] **6. Discos de VM sobre `oxhive-store`**, tras pruebas prolongadas de corrupción,
      cortes de luz y particiones de red.
