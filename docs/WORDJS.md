# Qué aprovechar de WordJS

[WordJS](https://github.com/jaimemartinez/wordjs) es un proyecto hermano (TypeScript, MIT).
Oxhive está en Rust, así que se reutilizan **diseños ya probados**, no archivos. Si alguna
vez se traduce código de forma directa, el archivo conservará su aviso de licencia MIT.

| Pieza de WordJS | Uso en Oxhive | Fase |
|---|---|---|
| `core/totp`, `core/mfa` | Segundo factor: cada código vale una sola vez, códigos de recuperación guardados como hash y un reto breve que demuestra que la contraseña ya se comprobó | 5 |
| `models/ApiToken` | Tokens de API con permisos limitados y revocables | 5 |
| `core/audit` | Auditoría de solo añadir, con catálogo cerrado de acciones y sin secretos | 5 |
| `core/updater` | Actualizar con copia previa, suma verificada y vuelta atrás si la versión nueva no arranca | 5 |
| `core/sandbox-linux` | Encerrar cada proceso de QEMU con Landlock y seccomp: una fuga de la VM no debe alcanzar el resto del equipo | 4 |
| `core/webhooks` | Avisos firmados, con cola durable y sin acceso a direcciones internas | 5 |
| `gateway/rate-limit` | Límite de peticiones por origen | 5 |
| `core/backup` | Lista de comprobación para copias y restauración de la configuración | 4 |

## Lo que no encaja

- **Interfaz (React/Next.js) y editor visual**: la web de Oxhive no tiene dependencias ni
  compilación, y va dentro del ejecutable.
- **Certificados del clúster (`cluster-ca`)**: Oxhive usa claves en lugar de certificados,
  para que nada caduque en silencio.
- **Sistema de plugins**: es buena base si algún día hay extensiones de terceros; por ahora
  los módulos aislados cubren la necesidad.

## Una diferencia necesaria

En WordJS la auditoría nunca bloquea la operación. En Oxhive, las acciones destructivas o de
permisos fallarán si no se pueden registrar.
