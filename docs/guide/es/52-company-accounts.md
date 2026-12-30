<!-- made from 43f570c5, text 742cf1fafd5f -->
# Cuentas de empresa

[English](../52-company-accounts.md)

Al final de este capítulo la gente de tu empresa entra en Oxhive con la cuenta que ya tiene, y quien deja la empresa deja de entrar. Necesitas saber [cómo funcionan los
roles](50-people-and-roles.md), y a alguien que administre las cuentas de la empresa. Si no lo hace nadie, porque sois tres, no necesitas este capítulo: crea un usuario para cada
persona.

## La idea

Una empresa ya tiene una lista de su gente. Con una lista aparte en cada programa, alguien se va y se olvida una de ellas. Ese usuario olvidado es una entrada que no vigila nadie.
Oxhive puede preguntar a la lista de la empresa en lugar de tener la suya.

Hay dos maneras de preguntar, y no son iguales:

![Con un proveedor la contraseña va solo al proveedor, y con un directorio pasa por Oxhive](img/52-two-ways.svg)

| | **Company account** (cuenta de empresa) | **Directory** (directorio) |
|---|---|---|
| Con qué habla | Un proveedor de OpenID Connect: una página de la empresa donde se inicia sesión, para todos los programas | LDAP o Active Directory: la propia lista |
| Quién ve la contraseña | Solo el proveedor | Oxhive, el momento que tarda en preguntar. No la guarda |
| Segundo factor | El del proveedor | Ninguno |
| Cuando alguien se va | La próxima vez que inicie sesión. Una sesión abierta dura como mucho las horas que elijas | En 5 minutos como mucho |

**Si puedes elegir, elige el proveedor.** Si solo hay un directorio, eso también funciona. Muchas veces se pone un proveedor delante del directorio, y entonces usa el proveedor.

En los dos, **deciden los grupos**. La empresa dice que Marta está en el grupo `shop`, y tú dices qué puede hacer aquí `shop`, con una **regla**. Nadie tiene que crear un usuario
para Marta: se crea la primera vez que entra.

![Marta está en shop y en staff, y la primera regla que coincide, la de shop, le da el rol de operador sobre dos máquinas](img/52-rules.svg)

> **Cuidado.** Aquí las cosas no se suman, al contrario que en [los roles](50-people-and-roles.md). Solo cuenta la primera regla que coincide. Pon primero la que da más. En el menú
> de cada regla están **Move up** (subir) y **Move down** (bajar).

## Antes de empezar

Al menos un administrador conserva una contraseña de Oxhive, siempre. No se puede evitar: Oxhive rechaza el cambio que no dejaría a ninguno. Así, el día que el proveedor no
funciona, alguien entra. Guarda esa contraseña donde puedan encontrarla dos personas, y pon a ese usuario [un segundo factor](53-second-factor-and-passkeys.md).

## Un caso real: el proveedor de la empresa

### 1. Registra Oxhive en el proveedor

Quien administra el proveedor crea allí una **aplicación web** (algunos la llaman cliente). Necesita dos cosas:

- **La dirección de redirección** (redirect address), a la que el proveedor devuelve a la persona. Oxhive te dice cuál es: en **Users** (usuarios), **Company account**, pulsa
  **Set up…** (configurar), y debajo de **Address of Oxhive** (dirección de Oxhive) hay una línea como esta, para copiarla exactamente:

  ```text
  https://oxhive.example.com:8443/api/login/company/callback
  ```

- **Los grupos en el token de identidad** (ID token). Muchos proveedores no los envían si no se les dice. Es el paso que falta más a menudo. En Keycloak es un mapper del tipo
  "Group Membership" en el cliente, con "Token Claim Name" `groups` y "Add to ID token" activado. Con "Full group path" desactivado, los grupos llegan con su nombre a secas.

Te devuelve un **identificador de cliente** (client ID) y un **secreto**.

### 2. Escríbelo en Oxhive

En el mismo diálogo:

1. En **Name** (nombre), lo que dirá el botón, por ejemplo `Example Ltd`.
2. En **Provider address** (dirección del proveedor), la que el proveedor llama "issuer" (emisor), por ejemplo `https://login.example.com/realms/staff`.
3. **Client ID** y **Client secret** (secreto del cliente).
4. En **Claim with groups** (campo con los grupos), el nombre con el que llegan los grupos. Suele ser `groups`.
5. Pulsa **Save** (guardar).

### 3. Compruébalo

Pulsa **Check** (comprobar). Prueba cada pieza por separado:

| Línea | Cuando está bien | Cuando no |
|---|---|---|
| **Provider** (proveedor) | Responde, su certificado es bueno y publica sus claves | Dice qué pasa con la dirección o el certificado |
| **Clock** (reloj) | Coincide con el del proveedor | The clock of this server is 400 seconds behind that of the provider: valid proofs will be refused (el reloj de este servidor va 400 segundos por detrás del del proveedor: se rechazarán pruebas válidas) |
| | | **Not sure** (no es seguro): The provider does not say what time it has (el proveedor no dice qué hora tiene) |
| **Client** (cliente) | El proveedor no tiene nada en contra del identificador de cliente y su secreto | The provider refuses: … (el proveedor rechaza: …) |
| **Redirect address** (dirección de redirección) | The provider accepts … (el proveedor acepta …) | The provider refuses it. Add exactly this one to the client there: … (el proveedor la rechaza; añade exactamente esta al cliente allí) |
| **Rules** (reglas) | No aparece | **Not sure**: There are none, so nobody new can get in (no hay ninguna, así que no puede entrar nadie nuevo) |

Esos dos **Not sure** son normales. El de **Rules** desaparece con la primera regla, que es el paso siguiente. El de **Clock** se queda si el proveedor no envía la hora: el
nuestro, Keycloak 26.4, no la envía. Entonces mira tú que el reloj del nodo está bien.

### 4. Las reglas

Pulsa **New rule…** (regla nueva). En **Group** (grupo) escribe el grupo exactamente como lo envía el proveedor. En Keycloak, con "Full group path" activado, llega con una barra:
`/shop`. Después el rol y las máquinas, como para [un usuario](50-people-and-roles.md). Para la tienda, creamos primero `shop` con **Operator** (operador) sobre web-1 y db-1, y
después `staff` con **Viewer** (lector) sobre web-1.

Una persona sin una regla no entra, y no se crea nada para ella.

### 5. Pruébalo

Cierra tu sesión, o abre una ventana privada. En la página para entrar hay un botón nuevo, **Sign in with Example Ltd** (iniciar sesión con Example Ltd). El usuario de Marta
aparece después en **Users**, con "Company groups" (grupos de la empresa) en **Access from** (acceso desde).

Aquí Marta no tiene contraseña, así que no puede crear tokens de la API: un programa necesita un usuario propio. Si le das una cosa más, en **Roles…**, se suma a lo que da la
regla. Su **Access…** (acceso) no se puede cambiar aquí, porque lo decide el grupo.

## Un caso real: Active Directory, o LDAP

1. En el directorio, crea una cuenta que solo pueda leer personas y grupos. Con Active Directory tiene que poder leer `userAccountControl`, o no entra nadie.
2. En **Users**, **Directory**, pulsa **Set up…**. En **Kind** (tipo) elige **Active Directory** o **Another LDAP server** (otro servidor LDAP).
3. En **Servers** (servidores) escribe uno en cada línea, hasta 4: `ldaps://dc1.example.com`. El siguiente solo se usa si uno no responde.
4. En **Account** (cuenta) e **Its password** (su contraseña), las del paso 1.
5. En **People are in** (las personas están en), la parte del árbol donde están: `ou=staff,dc=example,dc=com`. Pulsa **Save**.
6. Pulsa **Check…**, y en **Somebody** (alguien) escribe el nombre de una persona, **sin** su contraseña. Dice en qué grupos está y qué recibiría. Junto a cada grupo está
   **New rule…**, así que no tienes que escribir su nombre largo.

En la página para entrar, la persona elige en **Account of** (cuenta de) el nombre de tu directorio. "This server" (este servidor) es para los usuarios de aquí. Se elige a
propósito: así una contraseña de Oxhive nunca se envía al directorio.

Sin cifrado no hay conexión. Con `ldap://` empieza con StartTLS. Si el certificado del directorio viene de una autoridad de la empresa, pega ese certificado en **Own authority**
(autoridad propia).

## Una persona que ya tenía un usuario

Ana ya tenía aquí un usuario. Si entra con su cuenta de empresa, sería otra persona, `ana-2`: **un nombre igual no une dos cuentas**, y un correo igual tampoco. Cualquiera podría
conseguir que un proveedor le dé ese nombre.

Así que lo dice Ana. En **My account** (mi cuenta), en **Company account**, la vincula con su contraseña de aquí e inicia sesión en el proveedor. Después entra con cualquiera de
las dos, y conserva el acceso que tenía aquí: las reglas no cuentan para Ana. Si su usuario de aquí tiene [un segundo factor](53-second-factor-and-passkeys.md), se le pide después
del proveedor, y para eso sirve una llave de acceso. Cuando cambia su contraseña de aquí, el vínculo desaparece, y tiene que hacerlo otra vez.

Esto es solo para el proveedor. Un usuario del directorio no se puede vincular a uno de aquí.

## Cuando alguien se va

| Qué pasa en la empresa | Con el proveedor | Con el directorio |
|---|---|---|
| Se cierra o se quita su cuenta | No puede volver a entrar. Una sesión abierta sigue hasta que termina, 12 horas como mucho | La sesión termina en la siguiente consulta, cada 5 minutos |
| Cambia de grupo | La próxima vez que inicie sesión | En 5 minutos, sin entrar otra vez |
| No responde | No entra nadie nuevo. No se echa a nadie por eso: las sesiones abiertas siguen hasta que terminan | Las sesiones abiertas siguen 15 minutos desde la última respuesta buena, y después terminan |

En nuestra prueba, un cambio de grupo o una cuenta cerrada tardó hasta 287 segundos en contar aquí con OpenLDAP, y hasta 297 con Samba como Active Directory. Cuando paramos el
directorio, las sesiones abiertas terminaron a los 890 segundos, y el administrador con una contraseña de aquí siguió entrando.

También paramos el proveedor. La página para entrar dice entonces "Example Ltd is not available now. An administrator can see why in the settings of the company account" (Example
Ltd no está disponible ahora; un administrador puede ver por qué en los ajustes de la cuenta de empresa). Quien estaba dentro siguió, y el administrador con una contraseña de aquí
entró, con su segundo factor. Cuando volvió el proveedor, la cuenta de empresa funcionó otra vez sin tocar nada.

Para el día que alguien se va enfadado, cinco minutos son muchos. **Desactiva antes su usuario aquí**, en **Users**, y después en la empresa. Desactivarlo gana a cualquier grupo, y
tiene efecto al momento. No lo borres: con una regla que todavía coincide, se volvería a crear.

> **Conviene saber.** Si con el proveedor 12 horas son demasiadas, elige menos en **Sessions last** (las sesiones duran), de 1 a 12.

La lista entera para ese día:

1. **Disable…** (desactivar) en **Users**. Terminan sus sesiones, sus tokens y sus dispositivos del [acceso remoto](45-remote-access.md).
2. Cierra la cuenta en la empresa.
3. En las máquinas: sus usuarios, sus claves SSH, y las contraseñas que conocía.
4. La contraseña de las copias de seguridad, si la tenía.
5. Lee [el registro de auditoría](54-audit.md) de sus últimos días.

## Con qué se probó

Con programas completos y un navegador de verdad, Chrome 158:

- **Proveedor:** Keycloak 26.4.7. Una persona entró por su grupo, tuvo otro rol después de cambiar allí de grupo, y sin una regla no entró. Una cuenta desactivada allí no volvió a
  entrar. El segundo factor de Keycloak funcionó, y después el de Oxhive para un usuario vinculado. También vincular, y que Keycloak cambiara la clave con la que firma.
- **Directorio:** OpenLDAP 2.6.10, y Samba 4.19.5 como controlador de dominio de un Active Directory. Configurarlos en la página, **Check…**, una regla, y una contraseña buena y
  una mala.

Entra ID, Google, Okta y un Windows Server no se han probado. Si el tuyo es uno de ellos, empieza por **Check**, y deja entrar a una persona antes que a todas las demás.

## Todos los ajustes

### Cuenta de empresa

| Ajuste | Qué es | Conviene saber |
|---|---|---|
| **Name** | Lo que dice el botón | Hasta 40 caracteres |
| **Provider address** | Lo que el proveedor llama issuer | Con `https://`, y sin barra al final si el proveedor no la tiene |
| **Client ID**, **Client secret** | Lo que te dio el proveedor | El secreto no se vuelve a mostrar. Lo escribes otra vez si cambias el proveedor, el identificador de cliente o la autoridad |
| **Address of Oxhive** | Cómo llegan los navegadores a este servidor | Solo en esta dirección se puede iniciar sesión con la empresa |
| **Claim with groups** | Dónde llegan los grupos | Se rechaza uno que diga un nombre, porque en muchos proveedores la gente cambia su propio nombre |
| **Scopes** (ámbitos) | Qué se pide al proveedor | `profile email`. Algunos necesitan uno más para enviar los grupos |
| **Sessions last** | De 1 a 12 horas | Después se inicia sesión otra vez |
| **Signing in** (inicio de sesión) | Activado o desactivado | Desactivado, nadie entra así, y los ajustes se quedan |
| **Own authority** | El certificado de una autoridad de la empresa | Solo si el proveedor no tiene uno público |

**Remove…** (quitar) lo quita todo. Los usuarios que creó se quedan sin manera de entrar, y los vinculados conservan su contraseña.

### Directorio

| Ajuste | Qué es | Conviene saber |
|---|---|---|
| **Name** | Lo que se elige en **Account of** | |
| **Kind** | Active Directory, u otro | Cambia lo que identifica a una persona |
| **Servers** | Hasta 4, en orden | Después de una contraseña rechazada no se pregunta al siguiente |
| **Account**, **Its password** | Quién busca a las personas | Le basta con leer |
| **People are in**, **Groups are in** (los grupos están en) | En qué parte del árbol están | Si cambias dónde están las personas, todas son usuarios nuevos |
| **Name to log in** (nombre para iniciar sesión) | El atributo con el nombre que escribe la gente | `sAMAccountName`, o `uid` |
| **Unique number** (número único) | Lo que nunca cambia ni se da a otra persona | Solo para los que no son Active Directory. `entryUUID` |
| **Only who matches** (solo quien coincida) | Un filtro de LDAP | Por ejemplo `(employeeType=staff)` |
| **Sessions last**, **Logging in** (inicio de sesión), **Own authority** | Lo mismo que arriba | |

Dos límites: los grupos dentro de grupos solo cuentan con Active Directory, y su grupo principal (normalmente "Domain Users") no cuenta.

Cuando guardas, terminan las sesiones abiertas con la empresa o con el directorio, menos la tuya.

### Desde un programa

Solo desde el navegador, y por un administrador de todo: `GET`, `PUT` y `DELETE /oidc`, `POST /oidc/check`, `GET`, `PUT` y `DELETE /directory`, `POST /directory/check`, y
`DELETE /users/{name}/company`. Y cada persona, para la suya: `POST` y `DELETE /account/company`.

## Qué puede ir mal

| Qué ves | Qué significa | Qué hacer |
|---|---|---|
| Your company account has no access here. Ask an administrator. (tu cuenta de empresa no tiene acceso aquí; pregunta a un administrador) | Entró en el proveedor, y no coincide ninguna regla | ¿Envía los grupos el proveedor? ¿Es el nombre exactamente el mismo? |
| That attempt to sign in is no longer valid. Try again. (ese intento de iniciar sesión ya no es válido; prueba otra vez) | Tardó demasiado, o empezó en otro navegador | Empieza otra vez |
| The provider did not let you in. (el proveedor no te dejó entrar) | El proveedor dijo que no | Pregunta a quien lo administra |
| Signing in with the company account failed. An administrator can see why in Users, Company account. (falló el inicio de sesión con la cuenta de empresa; un administrador puede ver por qué en Users, Company account) | El motivo está en esa página, en "Last failed sign-in" (último inicio de sesión fallido) | Léelo ahí |
| En **Check**, **Provider**: the certificate of login.example.com comes from an authority this server does not know. If it is that of your company, add its certificate (el certificado viene de una autoridad que este servidor no conoce; si es la de tu empresa, añade su certificado) | La empresa firma sus propios certificados | Pega el certificado de esa autoridad en **Own authority** |
| That company account already belongs to another user of this server. (esa cuenta de empresa ya es de otro usuario de este servidor) | Está vinculada a otro | Desvincúlala allí |
| You are using another address: the company account only works at … (estás usando otra dirección: la cuenta de empresa solo funciona en …) | La página está abierta con otro nombre | Entra por esa dirección |
| To sign in with Example Ltd, open Oxhive at … (para iniciar sesión con Example Ltd, abre Oxhive en …) | Lo mismo, antes de entrar | Lo mismo |
| Your account of the directory has no access here. Ask an administrator (tu cuenta del directorio no tiene acceso aquí; pregunta a un administrador) | La contraseña es buena, y no coincide ninguna regla | **Check…** con ese nombre |
| The directory is not available now. An administrator can see why in Users, Directory (el directorio no está disponible ahora; un administrador puede ver por qué en Users, Directory) | No responde ningún servidor | Entra con el administrador que tiene una contraseña de aquí |
| Nobody there has that name, or the filter leaves them out (allí nadie tiene ese nombre, o el filtro lo deja fuera) | En **Check…** | Mira **People are in**, **Name to log in** y el filtro |
| Enter the client secret again: it is only kept while the provider, the client ID and the authority stay the same (escribe otra vez el secreto del cliente: solo se conserva mientras el proveedor, el identificador de cliente y la autoridad sean los mismos) | Cambiaste uno de los tres | Es a propósito: así nadie envía el secreto a otro sitio |
| Too many attempts; wait a few minutes (demasiados intentos; espera unos minutos) | 8 malos en 5 minutos desde una dirección | Espera. En un directorio, cada uno cuenta también allí, y puede bloquear la cuenta. Un dominio nuevo de Active Directory no bloquea ninguna, y Microsoft [recomienda 10](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-10/security/threat-protection/security-policy-settings/account-lockout-threshold): pregunta cuántos permite el tuyo |

## Pruébalo

**1.** Las reglas son `staff`, Viewer, y debajo `admins`, Administrator. Quien dirige los sistemas está en los dos grupos y se queja de que solo puede mirar. ¿Por qué?

<details><summary>Respuesta</summary>

La primera que coincide es `staff`. Sube `admins`. Ordena las reglas de la que da más a la que da menos.

</details>

**2.** El proveedor no funciona, y es sábado. ¿Cómo entras?

<details><summary>Respuesta</summary>

Con el administrador que tiene una contraseña de aquí. El formulario está en la misma página, encima del botón de la empresa. Si nadie sabe esa contraseña, alguien con un teclado
en el nodo puede poner otra: [Desastres](81-disasters.md).

</details>

**3.** Alguien que se fue el lunes sigue en la lista de **Users**. ¿Es un problema?

<details><summary>Respuesta</summary>

Si su cuenta en la empresa está cerrada, no puede entrar. Pero desactiva el usuario, para que un error allí no vuelva a abrir la puerta aquí. Su nombre en la lista ayuda a leer el
registro de auditoría.

</details>

## Para saber más

- [LDAP y Active Directory](../../DIRECTORY.md): cómo pregunta, y con qué se probó.
- [Segundo factor y llaves de acceso](53-second-factor-and-passkeys.md), para los usuarios que tienen una contraseña de aquí.
- [Auditoría](54-audit.md): quién entró, y quién no.
