# Oxhive

Gestor de máquinas virtuales QEMU escrito en Rust, modular y con interfaz web.
Proyecto independiente y en fase temprana: **no lo uses todavía en producción**.

## Qué funciona hoy

Un nodo: crear, arrancar, pausar, apagar y borrar VMs; ampliar y añadir discos;
instantáneas con la VM parada; consola en el navegador; subida de ISOs; red NAT con
puertos publicados (o bridge en Linux) y registro de actividad.

## Uso

Necesitas [Rust](https://rustup.rs) y [QEMU](https://www.qemu.org/download/).

```sh
cargo build --release
cargo run --release -p oxhive-supervisor -- run
```

`oxhive run` lanza los módulos y reinicia el que falle sin afectar a los demás. Para usar
solo el gestor de VMs: `cargo run --release -p oxhive-vm -- serve`.

Abre http://127.0.0.1:8080. En el primer arranque, la contraseña de `admin` aparece
en `.oxhive/logs/vm.log` (o en la terminal, si lanzas `oxhive-vm` directamente).
Los datos se guardan en `.oxhive`, en tu carpeta personal (se cambia con `--data`).

## Limitaciones

- Un solo usuario, sin roles. Sin HTTPS propio: fuera de tu equipo, usa un proxy.
- En Windows, QEMU se controla por un puerto de 127.0.0.1 sin contraseña, así que otros
  programas del mismo equipo podrían manejar las VMs. En Linux se usa un socket privado.
- En Windows, las VMs con BIOS clásica van sin aceleración, porque WHPX se detiene con ella.
  Usa UEFI siempre que puedas.
- Las instantáneas guardan los discos, no las variables UEFI ni la configuración.
- La consola envía capturas periódicas: sirve para instalar y administrar, no para vídeo.

## Desarrollo

```sh
cargo clippy --all-targets && cargo test
```

Las pruebas de `oxhive-vm` necesitan QEMU. Consulta el [plan](docs/PLAN.md) y las
[lecciones de otras plataformas](docs/LECCIONES.md).

## Licencia

Apache-2.0
