<!-- made from 6a599938, text d3307bf6a7c4 -->
# Varios nodos

[English](../60-several-nodes.md)

Al final de este capítulo podrás unir dos o más nodos, verlos y manejarlos todos desde una página, y decidir qué puede hacer cada uno en los demás.
Necesitas dos nodos que funcionen ([Instalarlo](01-install.md)) y conocer los [roles de las personas](50-people-and-roles.md).

Lo que se cuenta aquí se probó con tres nodos en un solo ordenador, pidiéndoles lo mismo que pide la página. No se probó con servidores separados.

## La idea: tres pasos, y tú eliges dónde parar

Unir nodos no es una sola cosa. Son tres, cada una se suma a la anterior, y en la mayoría de los sitios solo hacen falta las dos primeras.

![Primero dos nodos emparejados, después uno que administra al otro, y después un clúster de tres que se ponen de acuerdo](img/60-three-steps.svg)

- Los nodos **emparejados** (paired) se conocen. Una máquina puede moverse entre ellos. No se comparte nada más.
- Un nodo **administrado** (managed) deja que otro lo muestre y lo maneje. Se tiene que permitir en el administrado, y va en una sola dirección.
- Un **clúster** (cluster) es un acuerdo entre tres o más nodos, o dos con un [tercer voto](62-high-availability.md#con-dos-nodos-un-tercer-voto), sobre cuál tiene cada máquina. Es lo que permite que una máquina arranque en otro sitio cuando se pierde su nodo. Tiene su propio capítulo, [Alta disponibilidad](62-high-availability.md).

Los nodos emparejados siguen siendo independientes. Cada uno tiene sus propias personas, sus propias máquinas con sus propios números, sus propias redes y sus propias copias de seguridad. Si uno se apaga, el
otro no lo nota, aparte de mostrarlo como **Not reachable** (no se llega a él).

### Cómo se conocen

Cada nodo tiene una clave propia, y una huella (fingerprint): un número largo que es de esa clave y de ninguna otra. Emparejar es decir a cada nodo la huella del otro. A
partir de ahí, a quien no tiene esa clave se le corta antes de que pueda pedir nada. Una dirección la puede copiar otro; una clave no. Por eso la huella tiene que salir de una página de la que te fías, y no de un mensaje.

## Paso a paso: une north y south

Dos nodos, `north` en 192.0.2.11 y `south` en 192.0.2.12. Tienes que ser administrador de los dos.

### 1. Da a cada uno la línea del otro

Abre las dos páginas, una al lado de la otra. En las dos, abre **Nodes** (nodos) y elige **Pair with a node…** (emparejar con un nodo). El diálogo empieza con la línea de ese nodo: su nombre, su dirección y su huella. Pulsa **Copy** (copiar) a su lado, y pégala en **Its line** (su línea) en el otro. **Name** (nombre) y **Address** (dirección) se rellenan con ella.

![La ventana que empareja un nodo: la línea de este para llevarla, el hueco para la línea del otro, y qué puede hacer](../img/60-pair.png)

La dirección de la línea es la que usaste para abrir esa página. Si los nodos se alcanzan por otra, corrige **Address**.

### 2. Elige qué permite cada uno

**Let paired nodes reach this one** (dejar que los nodos emparejados lleguen a este) viene marcado. Al principio un nodo llega a otros y a él no llega nadie, y esto abre el puerto TCP 8445 para los nodos emparejados. Sin ello, el nodo envía máquinas y no las recibe. Una vez abierto, ya no se pregunta.

**Let the other one manage this node** (dejar que el otro administre este nodo) viene sin marcar. Para ver y administrar `south` desde la página de `north`, márcalo en `south`. Da a `north` el papel de administrador allí. Para darle menos, déjalo como está y elige después **What it may do here…** (qué puede hacer aquí), en el menú de `north`.

Pulsa **Pair** (emparejar) en los dos. Mientras tanto no se para nada. Con un solo lado, el otro corta la conexión.

![La página de los nodos: a north y a south se llega, y a east no, visto por última vez hace 13 minutos](../img/60-nodes.png)

> **Conviene saber.** Oxhive no cambia el cortafuegos del nodo. Si tiene uno, deja entrar ese puerto desde el otro nodo. No lo abras a Internet.

### Cómo saber que salió bien

- **Nodes** dice **Reachable** (se llega a él) al lado del otro.
- Sus máquinas están en la lista de la izquierda, debajo de su nombre.
- Una acción en una de ellas, como abrir su pantalla, funciona desde aquí.
- **Processor of the machines** (procesador de las máquinas), debajo de la lista de nodos, dice qué procesador tienen las máquinas nuevas para poder ir a cualquiera de ellos, y qué nodo frena a los demás.

Si `south` no deja que `north` lo administre, está ahí pero se niega a mostrar nada. Esto es lo que responde entonces `north`, que south no deja que este nodo lo administre:

```json
{"error":"south does not let this node manage it"}
```

## Qué puede hacer cada persona en el otro nodo

Cuentan dos roles: el de la persona en el nodo donde inició sesión, y el que se dio a ese nodo en el otro. Gana el menor.

![Ana es operadora en north, pero south solo deja mirar a north, así que ana solo puede mirar en south](img/60-lower-role.svg)

| En `north`, ana es | `south` deja que `north` sea | En `south`, ana puede |
|---|---|---|
| Administradora | Administrador | Administrarlo, salvo lo que se dice más abajo |
| Administradora | Operador | Arrancar, parar y usar sus máquinas |
| Operadora | Administrador | Arrancar, parar y usar sus máquinas |
| Cualquiera | Quien solo ve | Mirar |
| Limitada a algunas máquinas | Cualquiera | Nada: no ve otros nodos |

Lo que hace en `south` queda escrito allí como `ana@north`. Esta es una línea real de la actividad de un nodo, después de que un administrador de `north` moviera una máquina de `south`:

```json
{"action":"migrate","state":"ok","message":"Now on north","user":"admin@north"}
```

Estas cosas solo se hacen en la página de cada nodo, nunca desde otro:

- usuarios, contraseñas, tokens e iniciar sesión con la cuenta de la empresa;
- emparejar, y decidir qué puede hacer un nodo emparejado;
- crear un repositorio de copias de seguridad cifrado, porque su clave se muestra una sola vez.

> **Cuidado.** Quien controla un nodo puede hacer en los demás todo lo que permite su rol, y decir que fue cualquiera de sus personas. Da el menor rol que baste, y guarda una copia de las copias de seguridad donde ese nodo no pueda borrarla.

## Quita un nodo

1. Llévate las máquinas que quieras conservar, como en [Mover máquinas](61-moving-machines.md).
2. En cada nodo, abre el menú del otro y elige **Unpair…** (desemparejar). Hazlo en los dos lados.

Sus máquinas no se tocan. Si el nodo se perdió o lo robaron, desempareja a ese nodo en todos los demás enseguida: su clave deja de valer allí.

A un nodo que está en un clúster también hay que sacarlo del acuerdo. Desemparejarlo no lo hace, y sacarlo no lo desempareja: [Saca un nodo](62-high-availability.md#saca-un-nodo-del-clúster).

## Todas las funciones y todos los ajustes

| En la página | Qué hace | Quién | En la API |
|---|---|---|---|
| **Let other nodes reach this one…** | Abre un puerto TCP para los nodos emparejados. El 8445 si no eliges otro | Administrador | `PUT /nodes/listen` |
| **Choose another port…** (elegir otro puerto) | Lo cambia, mientras no haya ningún nodo emparejado | Administrador | `PUT /nodes/listen` |
| **Turn it off…** (desactivarlo) | Lo cierra. No mientras haya un nodo emparejado o este esté en un clúster | Administrador | `DELETE /nodes/listen` |
| **Pair with a node…** | Enseña la línea de este nodo, y recibe la del otro. Sin una dirección puede enviar máquinas aquí, y no recibirlas | Administrador | `POST /nodes` |
| **Name and address…** (nombre y dirección) | Los cambia. Con la misma huella es el mismo nodo | Administrador | `POST /nodes` |
| **Copy its fingerprint** (copiar su huella) | Para compararla con la que muestra su página | Quien ve | |
| **What it may do here…** | Nada, mirar, operar o administrar este nodo | Administrador | `PUT /nodes/{fingerprint}/manage` |
| **Unpair…** | Ya no puede enviar, recibir ni administrar | Administrador | `DELETE /nodes/{fingerprint}` |
| **Nodes**, la lista | Estado, máquinas, procesador, memoria y salud de cada uno | Quien ve | `GET /fleet` |
| Cualquier cosa en otro nodo | Las mismas rutas, detrás de `/at/` y la huella | El menor de los roles | `/at/{node}/…` |

Todas, salvo la lista y la última fila, se hacen en la página del propio nodo.

Límites: el estado de un nodo se pide con 5 segundos de paciencia, y uno que se cuelga solo se retrasa a sí mismo. Hasta 24 peticiones de los navegadores esperan a un nodo a la vez.

### Qué significan los estados

| Estado | Significado |
|---|---|
| **Reachable** | Responde, y lo que ves es de ahora |
| **Not reachable** | No responde. Sus máquinas se muestran en gris, como estaban y con la hora. Bien pueden estar en marcha |
| **Only sends machines here** (solo envía máquinas aquí) | Se emparejó sin una dirección |
| **Does not let itself be managed from here** (no deja que se le administre desde aquí) | Las máquinas se pueden mover, pero en él no se permitió |
| **Another version** (otra versión) | No entiende a este para administrarlo. Puede que mover máquinas siga funcionando |

## Qué puede ir mal

| Lo que se ve | Qué es | Qué hacer |
|---|---|---|
| *Cannot connect to south at 192.0.2.12:8445: nothing listens at that address and port* (no se puede conectar con south: nada escucha en esa dirección y ese puerto) | El nodo está apagado, Oxhive está parado allí, o no se hizo el paso 1 | Mira el nodo. Abre su página |
| Espera, y al final no conecta | Un cortafuegos descarta el puerto, o la dirección es otra | `openssl s_client -connect 192.0.2.12:8445 </dev/null` desde el otro nodo. Si escribe `CONNECTED` (conectado), llegó, y el error de después es normal: ese puerto solo habla con nodos. Si espera, o dice *Connection refused* (conexión rechazada), no llegó |
| *south does not let this node manage it* | Están emparejados, y en `south` no se permitió | En `south`, **What it may do here…** |
| *Something else on this node already uses port 8445: choose another one* (otra cosa de este nodo ya usa el puerto 8445: elige otro) | Lo tiene otro programa | `ss -ltnp` dice cuál. Elige otro puerto |
| *Unpair … first: it comes in through here* (desempareja antes a …: entra por aquí) | Un nodo emparejado usa el puerto | Desemparéjalo, cambia el puerto, y vuelve a emparejar |
| *Two servers are called the same…* (dos servidores se llaman igual) | Los dos tienen el mismo nombre de equipo. Con una unidad NFS en los dos, un disco se podría abrir dos veces | Pon otro nombre a uno antes de conectar esa unidad |

Las cuatro primeras se vieron en la prueba, con otras direcciones. Lo demás se leyó en el programa.

## Pruébalo

**1.** Administras `south` desde `north`. Ahora `north` se apaga. ¿Qué pasa con las máquinas de `south`, y cómo las manejas?

<details><summary>Respuesta</summary>

No les pasa nada. Abre la página de `south` e inicia sesión allí con un usuario de `south`. Así que ten uno, y su contraseña, antes del día en que lo necesites.

</details>

**2.** Luis es administrador de `north`. Quieres que reinicie máquinas de `south`, y que no las borre. ¿Qué haces, y dónde?

<details><summary>Respuesta</summary>

En `south`, **What it may do here…** de `north`, **As an operator**. Cuenta para todos los que vienen de `north`, no solo para Luis. Si los demás deben tener más, da a Luis un usuario en `south` en su lugar.

</details>

**3.** La página dice que no se llega a `east`, y tiene una máquina que necesitas. ¿Arrancas una copia de ella en `north`?

<details><summary>Respuesta</summary>

Todavía no. Que no se llegue no significa que esté apagado: la máquina puede estar en marcha, y dos escribirían datos distintos y usarían la misma dirección. Mira primero el propio `east`, en su pantalla si no hay otra manera. Cuando sepas que está
apagado, restaura la última copia de seguridad y no dejes que la antigua vuelva a arrancar.

</details>

## Para saber más

- [Administrar varios nodos desde uno](../../NODES.md): el canal, los límites, y lo que podría hacer un nodo del que se apodera alguien. En inglés.
- [Redes entre nodos emparejados](42-networks-between-nodes.md), para que máquinas de nodos distintos estén en la misma.
- El capítulo siguiente, [Mover máquinas](61-moving-machines.md).
