<!-- made from e8b879ee, text 819cea4036fd -->
# Auditoría

[English](../54-audit.md)

Al final de este capítulo podrás responder a "¿quién borró esa máquina?", y demostrar que nadie ha tocado la respuesta. Tienes que saber [quién puede hacer qué](50-people-and-roles.md).

## La idea

Oxhive escribe **quién hizo qué, cuándo, desde dónde y con qué resultado**. Lo hace solo, no hay nada que activar, y no hay ningún botón para borrar un registro.

Escribe dos veces por cada acción: una antes de empezar y otra al final. Si se va la luz a la mitad, la primera está ahí, y el resultado aparece como **Unknown** (desconocido). Es mejor que nada: sabes qué se estaba haciendo.

### Cómo se nota un cambio

![Cada registro tiene una marca calculada con él mismo y con el anterior, así que un nombre cambiado deja de coincidir](img/54-chain.svg)

La marca es un hash: un número que sale igual con el mismo texto, y completamente distinto si cambia una letra. Por eso nadie puede tocar un registro de en medio sin que se vea.

Pero mira lo que está escrito abajo en el dibujo. Alguien con todo el poder en el nodo **sí puede** volver a escribirlo todo. Nada que esté dentro del nodo puede impedirlo, ni en Oxhive ni en ningún otro programa. Se nota con algo que no está en el nodo:

![Una línea guardada en otro lugar muestra más tarde si el registro sigue siendo el mismo hasta ahí](img/54-one-line.svg)

## Un caso real: falta una máquina

Es lunes, y db-1 no está.

**1.** Abre **Audit** (auditoría). Está debajo de **Users** (usuarios). La ven los administradores de todo, y [quien tú dejes](#alguien-que-solo-mira). Debajo del título ya ha comprobado el registro entero: "None was changed or removed" (ninguno se cambió ni se quitó).

**2.** En **Machine** (máquina) escribe `db-1` o su número, y pulsa Intro. El número vale más, porque los nombres cambian. En **Action** (acción) puedes elegir "Deleted machine …" (borró la máquina …).

**3.** Lee la línea. Dice la persona, la máquina, y al lado la dirección y el resultado. Púlsala para ver lo demás: cuándo empezó y terminó, y si fue en el navegador, con un token de la API, desde otro nodo o en la línea de órdenes.

**4.** Ahora mira a esa persona. Quita el filtro, escribe su nombre en **User** (usuario), y mira qué más hizo ese día. ¿Hay una entrada desde una dirección que no es suya? ¿Falló varias veces antes de entrar?

**5.** Sácalo, si lo tiene que ver alguien más: **Export** (exportar), **For a spreadsheet (CSV)** (para una hoja de cálculo). Se lleva lo que muestra el filtro, y todo, no solo la página que ves. Las horas del archivo están en UTC.

> **Cuidado.** El registro dice qué **usuario** fue, no qué persona. Una sesión que se quedó abierta en un ordenador, una contraseña que saben tres personas, un token copiado en un script: todos firman con el nombre de su dueño. Da a cada persona su propio usuario, y a cada programa su propio token.

Y un nombre puede ser dos personas: si se borró a marta y después se creó otra marta, los registros de las dos dicen `marta`. Por eso a quien se va [se le desactiva y no se le borra](50-people-and-roles.md).

## Qué hay y qué no

| Se escribe | No se escribe |
|---|---|
| Toda acción que cambia algo | Lo que solo se mira: abrir una página, leer una lista |
| Quién entra, y quién lo intenta y no entra | La contraseña que se probó |
| Lo que alguien pidió y no se le permitió hacer | |
| Que alguien abrió una consola, y cuándo la dejó | Lo que escribió o vio ahí |
| Que se usó un token, con su nombre | El token |
| Que se exportó este registro, y que se mostró una clave de recuperación | La clave de recuperación |
| Lo que Oxhive hace solo: arranques automáticos, copias de seguridad, un nodo que toma el relevo de una máquina | |
| Una contraseña nueva desde la línea de órdenes del nodo | |

Lo que ocurre **dentro** de una máquina no está aquí. Oxhive no sabe quién entró en Windows, ni qué borró allí. Eso está en el registro de cada sistema.

Cuando alguien intenta entrar con un nombre que no existe, escribe que ocurrió pero no el nombre, porque muchas veces es una contraseña escrita en el campo equivocado.

El motivo de un fallo no está en el registro, porque podría citar lo que se envió. La página lo muestra mientras [la actividad](03-the-page.md) todavía lo tiene.

## Cuando lo hiciste desde otro nodo

Si tienes [varios nodos unidos](60-several-nodes.md), cada uno tiene su propio registro, y una acción de uno a otro está en **los dos**. En el que estabas: "ana asked node node-b to delete machine 102" (ana pidió al nodo node-b que borrara la máquina 102). En el que lo hizo: la misma acción de siempre, por `ana@node-a`.

Cómo terminó está en el segundo. En el primero, el resultado **Sent** (enviado) solo dice que el otro nodo la aceptó.

## Si no se puede escribir

Un registro que se para en silencio no sirve de nada: quien quisiera hacer algo sin dejar rastro solo tendría que llenar la unidad. Así que, cuando no se puede escribir:

- **Se niega lo que no se puede deshacer, y lo que cambia quién puede hacer qué.** Borrar, volver a una instantánea, usuarios, tokens, redes, ubicaciones.
- **Lo demás sigue.** Puedes arrancar y parar máquinas, porque dejar la tienda cerrada sería peor. La página avisa, y se lanza un aviso.
- Cuando se puede volver a escribir, dice cuántos registros faltan.

Casi siempre es una unidad llena. Haz sitio, y sigue solo.

## Demostrarlo más tarde

**1.** En **Audit**, pulsa **Prove it later** (demostrarlo más tarde). Da una línea, un número y una marca larga. Guárdala fuera del nodo: en tu correo, en tu gestor de contraseñas, en papel.

**2.** El día que la necesites, en el nodo:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive audit verify --head LINE
```

Se puede hacer con Oxhive en marcha. Nosotros lo hicimos con un registro de 39 entradas. Tal como estaba, dice que la cadena está entera:

```text
39 records in 1 files, from 1 to 39
Since 2026-12-25T15:34:05Z
The chain is whole
Last record: 39:bb3038616397741f0714f461471924999a00dce70fbc39ee1bed1a6b116ded0c
```

Con una entrada cambiada a mano, dice que se cambió la 34, o la anterior:

```text
PROBLEM: 000000000001.log: record 34, or the one before it, was changed
THE LOG WAS CHANGED OR DAMAGED
```

Con una línea quitada, dice cuáles faltan, y con las cuatro últimas cortadas, que falta el final:

```text
PROBLEM: 000000000001.log: records 34 to 34 are missing
```

```text
PROBLEM: the end is missing: record 39 was the last one, and now it is 35
```

¿Cada cuánto guardar una línea? Lo que se escribió **después** de la última que guardaste vale tanto como el nodo. Una vez a la semana es poco trabajo. Si lo quieres sin trabajo, que lo haga otro ordenador:

- Con Prometheus en otro ordenador ya está hecho. `oxhive_audit_records` y `oxhive_audit_check` son el número y el principio de la marca, y Prometheus los guarda con su hora. [Cada día](70-every-day.md) explica cómo conectarlo.
- Con un programa tuyo, `GET /audit` la da en `head`.

## Enviarlo a otro ordenador

Una línea guardada fuera demuestra que alguien reescribió el registro. Una copia fuera dice además **qué ponía**. Oxhive envía cada anotación a un servidor de registros en cuanto la escribe, así que quien se haga después con el nodo no puede borrarla allí.

**1.** En el otro ordenador, un programa que acepte syslog con TLS. Si no tienes ninguno, rsyslog está en casi todos los Linux: [estas son las líneas que necesita](../../AUDIT.md#sent-to-another-computer). Necesita un certificado con su nombre. Deja que solo tus nodos lleguen a su puerto 6514.

**2.** En **Audit**, pulsa **Log server…** (servidor de registros). Escribe su nombre. Si el certificado viene de una autoridad tuya, pégala en **Own authority** (autoridad propia). Pulsa **Send the log there** (enviar allí el registro). Recibe todo lo que hay guardado, y después cada anotación.

**3.** Mira debajo del título: "Sent to logs.example.com" (se envía a). Si no llega, dice desde cuándo y por qué.

Si ese ordenador está apagado, aquí no se para nada: las anotaciones esperan y se envían después. A los 15 minutos hay una alerta. Algunas pueden llegar dos veces después de un corte.

> **Cuidado.** Quien es root en el nodo puede dejar de enviar. Lo que ya había salido está a salvo, y eso es lo que importa: cómo entró.

Para comprobar que no falta nada en lo que llegó, con el programa `oxhive-vm` en cualquier ordenador:

```sh
oxhive-vm audit verify --received /var/log/oxhive-audit.log
```

## Alguien que solo mira

Un contable, o quien revisa la empresa, no tiene que ser administrador. Crea [un rol propio](50-people-and-roles.md) con un único permiso, **Read the audit log** (leer el registro de auditoría), y dáselo sobre todo. Lee el registro y ve la lista de máquinas, y no puede cambiar nada.

Si lo tiene que leer un programa suyo, crea un token con el rol **Administrator** (administrador) sobre todo. Parece demasiado, pero un token nunca tiene más que su dueño, así que este también solo lee. Con el rol **Viewer** (quien solo ve) la respuesta es "Your role does not allow this: it needs “Read the audit log”" (tu rol no permite esto: necesita leer el registro de auditoría).

## Léelo con un programa

```sh
curl -H "Authorization: Bearer $TOKEN" 'https://oxhive.example.com:8443/api/audit?user=marta&limit=1'
```

Cada registro viene así:

```json
{
  "action": "vm.delete",
  "actor": { "kind": "user", "user": "marta" },
  "at": 1798216695,
  "from": "192.0.2.31",
  "id": 396,
  "result": "refused",
  "text": "marta was not allowed to delete machine 100 base",
  "vm": { "id": 100, "name": "base" }
}
```

En `next` está el número para la página siguiente, que se devuelve en `before`. La primera respuesta tiene también `actions`, la lista de todas las acciones que puede haber. Aquí hemos quitado algunos campos vacíos.

## Todos los ajustes

### El filtro de la página

| Campo | En la API | Conviene saber |
|---|---|---|
| **Search** (buscar) | `q` | Cualquier texto del registro |
| **User** | `user` | Encuentra también a quien intentó entrar con ese nombre: "Somebody as marta could not log in" (alguien como marta no pudo iniciar sesión) |
| **Machine** | `vm` | Su número o su nombre |
| **Action** | `action` | En la API, también el principio de varias: `vm.` |
| **Result** (resultado) | `result` | `ok`, `refused`, `failed`, `running`, `unknown` |
| **From**, **To** (desde, hasta) | `since`, `until` | Días enteros, en la hora de tu ordenador. En la API, segundos desde 1970 |

| Botón | Qué hace |
|---|---|
| **Export** | Un archivo con todo lo que deja el filtro: CSV para una hoja de cálculo, o líneas de JSON para programas |
| **Prove it later** | La línea que se guarda en otro lugar |
| **Show older** (mostrar anteriores) | La página siguiente |
| **Clear** (limpiar) | Quita el filtro |

Cada persona ve sus propias **Recent logins** (entradas recientes) en **My account** (mi cuenta), sin ser administrador: las 20 últimas, buenas o malas.

### Las rutas

`GET /audit`, `GET /audit/verify` (la misma comprobación que la página) y `GET /audit/export` con `format=csv` o `format=jsonl`. Una exportación a la vez. Y `GET /account/sign-ins`, cada uno las suyas, solo desde el navegador.

### Cuánto se guarda

| Opción del módulo `vm` | Qué hace | Si no dices nada |
|---|---|---|
| `--audit-mib` | Lo más que ocupa, en MiB. Cuando no hay más sitio, se va la octava parte más antigua | 64 |
| `--audit-days` | Lo más que dura, en días | Mientras haya sitio |

Van en `args`, en `/etc/oxhive/oxhive.toml`, como en [Instalarlo](01-install.md). En nuestra prueba, 39 registros cortos ocuparon unos 8 KB. Entonces 64 MiB son unos 300 000 registros como esos, y menos si son más largos. Si una ley o un contrato te dice cuánto tiempo guardarlo, cuenta los tuyos: con **From** y **To** ves cuántos hay en un mes.

> **Conviene saber.** El registro está en la carpeta `audit` de los datos. Si muere la unidad del nodo, se va con ella. Si lo necesitas durante años, expórtalo cada mes a otro lugar.

Las entradas fallidas desde una dirección se escriben hasta 100 seguidas, y después una por minuto. Así nadie echa fuera los registros antiguos a base de probar contraseñas.

## Qué puede ir mal

| Lo que ves | Qué significa | Qué hacer |
|---|---|---|
| The log cannot be written: … Until it can, nothing can be deleted and no permission changed; the rest works without a record. (No se puede escribir el registro. Hasta que se pueda, no se puede borrar nada ni cambiar ningún permiso; lo demás funciona sin dejar registro.) | Casi siempre, una unidad llena | Haz sitio. Sigue solo |
| The log was changed or damaged (el registro se cambió o se dañó) | Se tocó un registro, o la unidad está fallando | Lee las líneas de debajo, que dicen qué registro. Exporta lo que haya, mira el estado de [la unidad](23-health-of-the-drives.md), y pregúntate quién entra en el nodo |
| The end is missing: record … was the last one, and now it is … (falta el final: el registro … era el último, y ahora es …) | Alguien lo cortó, o se volvió a poner una copia antigua de los datos | Si acabas de [restaurar el nodo](81-disasters.md), es eso. Si no, trátalo como una intrusión |
| Record … is no longer kept, so it cannot be compared (el registro … ya no se guarda, así que no se puede comparar) | Tu línea es más antigua que lo que se guarda | Compara con una más nueva, y da más sitio al registro |
| Nothing matches. (No coincide nada.) | El filtro no deja nada | **Clear**, y empieza con un solo campo |
| Another export is still under way (todavía hay otra exportación en curso) | Una a la vez | Espera a que termine |
| El resultado es **Unknown** | El servidor o el nodo se paró antes de que terminara | Mira cómo está la máquina |

## Pruébalo

**1.** Marta dice que no borró db-1, y el registro dice que fue ella, "With an API token" (con un token de la API). ¿Qué haces primero?

<details><summary>Respuesta</summary>

Abre el registro: dice el nombre del token y la dirección. Revoca ese token, y busca quién lo tenía. El filtro **User** muestra qué más se hizo con su nombre. Bien puede estar diciendo la verdad.

</details>

**2.** Alguien que fue root en el nodo durante un mes se ha ido. La comprobación dice "The chain is whole" (la cadena está entera). ¿Es suficiente?

<details><summary>Respuesta</summary>

No. Root puede volver a escribir el registro con marcas buenas. Compáralo con una línea que se guardó fuera del nodo antes de ese mes y con otra de después. Sin ninguna, el registro no demuestra nada sobre esa persona. Guarda una hoy.

</details>

**3.** Intenta entrar con un usuario y una contraseña equivocada. Búscalo en el registro. ¿Qué dice de quién fue?

<details><summary>Respuesta</summary>

"Somebody as marta could not log in", con la dirección. No dice que fuera marta, porque quien fuera no lo demostró.

</details>

## Para saber más

- [El registro de auditoría](../../AUDIT.md): qué se escribe antes de qué, y lo que demuestra y no demuestra la comprobación. En inglés.
- [Proteger el nodo](55-hardening.md): quién entra en el nodo, que es contra lo que el registro no puede proteger.
- [Cada día](70-every-day.md), con los avisos, uno de ellos para cuando no se puede escribir.
