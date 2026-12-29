<!-- made from e8b879ee, text 27041ceb654f -->
# Segundo factor y llaves de acceso

[English](../53-second-factor-and-passkeys.md)

Al final de este capítulo una contraseña robada no bastará para entrar, y sabrás qué hacer el día que alguien pierda el teléfono. Necesitas tener [Oxhive instalado](01-install.md)
y tu usuario en él. [Instalarlo](01-install.md#el-segundo-factor) activó el segundo factor del primer administrador. Aquí están los motivos, la otra manera, y los días malos.

## La idea

Las contraseñas se roban de tres maneras habituales. Alguien usa la misma en otro sitio, y ese sitio la pierde. Alguien mira mientras se escribe. O alguien la escribe en una
**página que copia la de verdad**.

Un **segundo factor** es otra cosa que se pide además de la contraseña. En Oxhive hay dos tipos:

- **Un código de una aplicación** en tu teléfono, que cambia cada 30 segundos.
- **Una llave de acceso** (passkey): una clave que guarda un teléfono, un ordenador o una pequeña llave de seguridad, y que usa cuando pones el dedo, muestras la cara o escribes un
  PIN.

Los dos paran a quien solo tiene la contraseña. Con la página falsa no son iguales:

![La página falsa pasa la contraseña y el código, y con una llave de acceso el navegador no le da nada](img/53-false-page.svg)

Una persona mira una página y ve que es la de siempre. Un navegador mira su nombre. Por eso vale más una llave de acceso: no depende de que estés atento un viernes por la tarde.

| Qué tiene el ladrón | Contraseña sola | Contraseña y código | Llave de acceso |
|---|---|---|---|
| Tu contraseña | Entra | No entra | No le sirve |
| A ti, escribiendo en una página falsa | Entra | Entra | No entra |
| Tu teléfono, bloqueado | No le sirve | No le sirve | No le sirve |
| Tu ordenador, abierto, con Oxhive abierto | Entra | Entra | Entra |

La última línea no tiene solución aquí. Bloquea la pantalla cuando te levantes.

## Cuál elegir

- **Si abres Oxhive por su dirección**, como `https://192.0.2.10:8443`, o el navegador avisa sobre el certificado, solo funciona el código. Ahí los navegadores no usan llaves de
  acceso. [Qué certificado](01-install.md#qué-certificado) dice cómo tener un nombre y un certificado bueno.
- **Si tienes un nombre y un certificado bueno**, usa llaves de acceso, y añade **dos**, en dispositivos distintos. Por ejemplo el portátil y el teléfono.
- Puedes tener las dos cosas. Entonces a la contraseña le puede seguir cualquiera de ellas.

## El código de una aplicación

[Instalarlo](01-install.md#el-segundo-factor) tiene los pasos: **My account** (mi cuenta), **Turn on…** (activar) junto a **Second factor** (segundo factor), la clave en la
aplicación, y el código que muestra. Hasta que vuelve un código bueno, no cambia nada. Tienes 10 minutos.

Al final hay **10 códigos de recuperación** (recovery codes). Cada uno vale una vez, en lugar del código. Imprímelos, o guárdalos en tu gestor de contraseñas. No en el teléfono,
porque es lo que vas a perder.

Cuando quedan menos de 3, **My account** lo dice: "You are running out of recovery codes: turn the second factor off and on again to get new ones." (te estás quedando sin códigos
de recuperación: desactiva y activa otra vez el segundo factor para tener otros).

## Una llave de acceso

### Añádela

1. Abre Oxhive por su nombre. En **My account**, en **Passkeys** (llaves de acceso), pulsa **Add passkey…** (añadir llave de acceso).
2. En **Name** (nombre) escribe qué dispositivo es, por ejemplo `Work laptop`. Escribe tu contraseña, y el código si tienes un segundo factor.
3. Pulsa **Continue** (continuar). El navegador pregunta cómo guardarla, y el dispositivo te pide el dedo, la cara o el PIN.

Repítelo con otro dispositivo. La lista dice cuándo se usó cada una por última vez. Una que no conoces, o que no ha usado nadie en un año, se quita.

### Entra con ella

En la página para entrar, pulsa **Log in with a passkey** (iniciar sesión con una llave de acceso). No hacen falta el nombre ni la contraseña: el dispositivo ya ha comprobado que
eres tú, así que un solo paso tiene los dos factores. Una llave de seguridad que solo pide que la toques no sabe quién la toca. Esa sola no deja entrar, pero sirve después de la
contraseña.

### Pídela siempre

Añadir una llave de acceso no hace que tu contraseña valga menos: con la contraseña sola se puede seguir entrando. Para cerrar eso:

1. En **Second factor**, pulsa **Turn on…**, y en **With** (con) elige **My passkeys** (mis llaves de acceso).
2. Oxhive pide una en ese momento. Así nadie se queda fuera por una que no funciona.
3. Guarda los códigos de recuperación.

Desde entonces, después de la contraseña pide una llave de acceso, o un código de recuperación.

## Quién tiene que tenerlo

En este orden: los administradores de todo, después quien tiene [acceso remoto](45-remote-access.md), después los demás. Un administrador puede borrar todas las máquinas y también
todas las copias de seguridad.

En **Users** (usuarios), la columna **Second factor** dice quién no lo tiene.

### Exigirlo

1. Activa primero el tuyo. Sin él, Oxhive no te deja pedírselo a los demás.
2. En **Users**, pulsa **Sign-in rules…** (reglas para entrar). En **Second factor** elige **Required for administrators** (obligatorio para los administradores) o **Required for everybody** (obligatorio para todos).
3. Escribe tu código, y pulsa **Save** (guardar).

Nadie se queda fuera. Quien no lo tiene ve, la próxima vez que entra o a los pocos segundos si está dentro, "a second factor is required here" (aquí hace falta un segundo factor). Prepara ahí una llave de acceso o una aplicación, guarda los códigos de recuperación, y sigue. Hasta entonces no se abre nada más. Avísales el día antes.

| Quién | Qué pasa |
|---|---|
| Quien entra con [una cuenta de la empresa](52-company-accounts.md) | Aquí, nada: es la empresa la que lo pide. Mira si lo hace |
| Quien entra con el directorio | Prepara aquí una aplicación, y se le pide su código después de la contraseña |
| Un programa con un token | Sigue. Un programa no tiene teléfono |

Para esto, también es administrador quien puede cambiar o borrar una sola máquina.

## Los días malos

### "He perdido el teléfono"

Si es **tuyo**, entra con un código de recuperación. Desactiva el segundo factor, y actívalo otra vez con el teléfono nuevo: los códigos antiguos y la clave antigua dejan de valer.
Si tenía una llave de acceso, quítala.

Si es **de otra persona**, y no tiene códigos, lo hace un administrador: en **Users**, en el menú de la persona, **Turn off second factor…** (desactivar el segundo factor), o
**Remove second factor and passkeys…** (quitar el segundo factor y las llaves de acceso) si hay llaves de acceso.

> **Cuidado.** "He perdido el teléfono, quítamelo" es también lo que dice un ladrón. Llama a esa persona al número que ya tenías, o habla con ella en persona. Nunca respondas al
> mensaje en el que lo pide.

Y desactiva el dispositivo de [acceso remoto](45-remote-access.md) de ese teléfono.

### "Soy el único administrador, y lo he perdido todo"

Hace falta el teclado del nodo, o SSH. Para Oxhive, escribe otra contraseña, y desactiva el segundo factor:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
systemctl start oxhive
```

Pide la contraseña nueva. Si se exige un segundo factor y no puedes preparar otro, por ejemplo porque el reloj del nodo está mal, añade `--drop-sign-in-rules`: olvida esas reglas. Las máquinas siguen mientras Oxhive está parado. Esto no es un agujero: quien es root en el nodo ya puede hacerlo todo. Es un motivo para cuidar [quién
entra en el nodo](55-hardening.md).

### "Alguien sabe mi contraseña"

Cámbiala en **My account**. Esto termina tus otras sesiones, revoca tus tokens de la API y quita el acceso remoto a tus dispositivos. Si tienes llaves de acceso, la página las
muestra, y solo se quedan las que dejas marcadas. Lee los nombres: quien sabía la contraseña pudo añadir una.

Después mira **Recent logins** (inicios de sesión recientes), debajo, con la hora y la dirección de cada uno, y [el registro de auditoría](54-audit.md).

## Qué hace Oxhive por sí mismo

- **Cuenta los fallos.** Después de 8 en 5 minutos desde una dirección: "Too many attempts; wait a few minutes" (demasiados intentos; espera unos minutos).
- **También los cuenta por persona**, vengan de donde vengan. Después de 10, cada uno nuevo tiene que esperar: 30 segundos, un minuto, dos, hasta una hora. El navegador donde ya has entrado antes no espera por lo que haga un extraño, y tampoco una llave de acceso ni una sesión abierta. Nadie puede dejarte fuera fallando a propósito.
- **Cada código vale una vez.** Alguien que lo lee por encima de tu hombro no puede usarlo después de ti.
- **No dice quién tiene una llave de acceso**, ni si existe un usuario: "Wrong user or password" (usuario o contraseña incorrectos) es la respuesta a las dos cosas.
- **No guarda ninguna contraseña.** Guarda un cálculo que es lento a propósito, y de las llaves de acceso solo la mitad pública. Con esos archivos no puede entrar nadie.
- **Una sesión termina tras una hora sin uso, y a las 12 horas en cualquier caso.** Una página que solo está abierta no cuenta como uso. Una subida o una descarga sí, y una consola abierta, durante 4 horas. Los tiempos están en **Sign-in rules…**; un nodo instalado antes de que existieran solo tiene las 12 horas. En un ordenador que no es tuyo, no esperes a eso: haz clic en tu nombre, arriba a la derecha, y después en **Log out**
  (cerrar sesión). Termina la sesión de ese navegador, y las que tienes en otros siguen.

## Todos los ajustes

Todos están en **My account**:

| Botón | Qué hace |
|---|---|
| **Change password…** (cambiar la contraseña) | Al menos 10 caracteres. Termina el resto de tus sesiones, tus tokens y tus dispositivos |
| **Turn on…**, junto a **Second factor** | Con una aplicación o con tus llaves de acceso. Da 10 códigos de recuperación |
| **Turn off…** (desactivar) | Pide la contraseña y el factor. Las llaves de acceso siguen dejándote entrar solas |
| **Add passkey…**, **Remove…** (quitar) | Hasta 20 para cada persona |

En **Users**, para otros: **New password…** (contraseña nueva), **Turn off second factor…** y **Remove second factor and passkeys…**. Una contraseña nueva que pones tú quita todas
sus llaves de acceso, y el código de la aplicación sigue.

En **Users**, **Sign-in rules…**, para todos:

| Ajuste | Qué hace | En un nodo nuevo |
|---|---|---|
| **Second factor** (segundo factor) | Cada uno decide, obligatorio para los administradores, u obligatorio para todos | Cada uno decide |
| **Ends without use** (termina sin uso) | De 5 minutos a 24 horas, o nunca | 1 hora |
| **Lasts at most** (dura como mucho) | De 1 a 24 horas. También vale para las sesiones que están abiertas ahora | 12 horas |

Para el nodo: `passwd --user NAME`, con `--drop-second-factor` si también tiene que irse el segundo factor, y `--drop-sign-in-rules` para volver a no pedir nada más.

### Desde un programa

Un programa no tiene dedo. Usa [un token](50-people-and-roles.md#un-token-para-un-programa), que no pide un segundo factor. Por eso, da a cada token solo el rol y las máquinas que
necesita, y un final. Todo lo de arriba se hace solo desde el navegador: las rutas `/logout`, `/account/password`, `/account/totp`, `/account/second-factor`, `/account/passkeys`,
`/account/tokens` y `/account/sign-ins`, y `DELETE /users/{name}/totp`.

## Qué puede ir mal

| Qué ves | Qué significa | Qué hacer |
|---|---|---|
| Wrong code: check the clock of your device (código incorrecto: comprueba el reloj de tu dispositivo) | Los códigos dependen de la hora | Pon el teléfono en hora automática. Si les falla a todos, mira el reloj del nodo: `timedatectl` |
| Start again: the time to confirm ran out (empieza otra vez: se agotó el tiempo para confirmar) | Más de 10 minutos con la clave en la pantalla | Empieza otra vez |
| Passkeys work only over HTTPS and at a name, not at an address like 192.0.2.1. (las llaves de acceso solo funcionan por HTTPS y con un nombre, no con una dirección) | Entraste por la dirección, o el certificado no es bueno | Entra por el nombre |
| Debajo de una llave de acceso: "Only at node-a.example.com" (solo en node-a.example.com) | Se añadió con otro nombre | Añade aquí otra |
| The passkey was not used: it was cancelled, the time ran out, or this device has none for this server (no se usó la llave de acceso: se canceló, se agotó el tiempo, o este dispositivo no tiene ninguna para este servidor) | El navegador no dice cuál de las tres | ¿Es el dispositivo donde la añadiste? |
| That device already has a passkey of yours for this server (ese dispositivo ya tiene una llave de acceso tuya para este servidor) | | No necesitas otra ahí |
| It is your second factor: turn that off first, or add another passkey (es tu segundo factor: desactívalo antes, o añade otra llave de acceso) | Ibas a quitar la última | Añade antes la nueva |
| Your passkeys are your second factor: keep one, or turn that off first (tus llaves de acceso son tu segundo factor: conserva una, o desactívalo antes) | Cambiaste la contraseña y no dejaste ninguna marcada | Deja una marcada |
| Too many attempts; wait a few minutes | | Espera 5 minutos |
| Too many wrong passwords for this user. Wait 4 minutes, use a passkey, or log in from a browser where you did it before (demasiadas contraseñas malas para este usuario) | Alguien prueba contraseñas con ese nombre, desde muchos sitios | Haz una de las tres cosas que dice. Después mira [el registro de auditoría](54-audit.md) |
| Turn on your own second factor first, in your account (activa primero el tuyo) | Querías exigirlo sin tenerlo | Actívalo en **My account** |
| A second factor is required here. To use another one, add it first (aquí es obligatorio) | Querías desactivarlo | Añade la llave de acceso nueva. Para otra aplicación, un administrador quita la tuya, y la preparas al entrar |
| You were logged out because nobody was using the page (se cerró porque nadie usaba la página) | | Entra otra vez. El tiempo está en **Sign-in rules…** |

## Pruébalo

**1.** Marta usa la misma contraseña en Oxhive y en una tienda, y la tienda acaba de perder su lista. Marta tiene el código de una aplicación. ¿Hay prisa?

<details><summary>Respuesta</summary>

Tiene que cambiarla hoy, pero nadie ha entrado solo con ella: faltaba el código. Sin un segundo factor, la respuesta sería desactivar ahora el usuario y leer el registro de
auditoría.

</details>

**2.** Entras por `https://192.0.2.10:8443` y en **Passkeys** no hay ningún botón. ¿Qué falta?

<details><summary>Respuesta</summary>

Un nombre, y un certificado que el navegador acepte con ese nombre. Los navegadores no dan llaves de acceso a una dirección.

</details>

**3.** Hazlo ahora: ¿cuántos códigos de recuperación te quedan, y dónde están?

<details><summary>Respuesta</summary>

**My account** dice cuántos. Si has tenido que pensar dónde están, desactiva y activa el segundo factor, y guarda los nuevos donde los vayas a encontrar.

</details>

## Para saber más

- [Llaves de acceso](../../PASSKEYS.md): lo que no se las salta, y el archivo donde están.
- [Cuentas de empresa](52-company-accounts.md), si tu empresa ya pide un segundo factor.
- [Proteger el nodo](55-hardening.md), con lo demás que conviene cerrar.
