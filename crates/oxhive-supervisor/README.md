# oxhive-supervisor

El ejecutable `oxhive` lanza cada módulo como un proceso independiente y lo vigila. Si uno
falla, los demás no se enteran.

```
oxhive run                            # solo oxhive-vm, el que esté junto a oxhive
oxhive run --config oxhive.toml       # los módulos del fichero
oxhive status [--config F | --listen IP:PUERTO] [--json]
```

[oxhive.example.toml](oxhive.example.toml) documenta todas las opciones con sus valores por
defecto. Cada módulo tiene `name`, `command` y, si hacen falta, `args`, `env` y `health_url`
(solo `http://` en loopback).

## Comportamiento

- **Reinicio.** La espera se duplica en cada fallo, con un límite y algo de azar. Con
  `max_failures` fallos en la ventana, el módulo pasa a `failed` y solo se reintenta cada
  `failed_retry_secs`. Tras `reset_after_secs` sano se olvida lo anterior. Cualquier salida que
  no hayamos pedido cuenta como fallo, también con código 0.
- **Cuelgues.** Si `health_url` deja de devolver `200` varias veces seguidas, se reinicia.
- **Parada.** Al lanzar se añade `--supervised`; parar es cerrar la entrada estándar. Pasado
  `stop_grace_secs` se mata solo ese proceso, nunca sus hijos: las VMs siguen en marcha.
  Nunca se lanza una segunda copia mientras la primera siga viva.
- **Registro.** `DATOS/logs/NOMBRE.log`, con rotación por tamaño. Ahí aparece la contraseña
  inicial de `oxhive-vm`. El módulo escribe directamente en el fichero, sin tuberías, así que
  una VM que herede la salida no bloquea nada.
- **Estado.** `GET /status` y `GET /healthz` en `127.0.0.1:8090`, solo lectura. No muestra
  argumentos ni variables de entorno. Si el puerto está ocupado, los módulos funcionan igual.

Los módulos reciben la carpeta de datos (`--data`) en `OXHIVE_DATA`.

## Limitaciones

- Se rota copiando y vaciando: puede perderse lo escrito en ese instante, y como se mira una vez
  por segundo el fichero puede pasarse del límite. De cada rotación se guarda el final.
- Si el supervisor muere de golpe, los módulos reciben el cierre de stdin y paran solos. Uno que
  lo ignore queda huérfano: el supervisor nuevo no lo adopta.
- Un cambio de configuración exige reiniciar `oxhive`.
- Con systemd usa `KillMode=process`; con otro valor, systemd mataría también las VMs.
- En Windows, si algo lanza `oxhive` dentro de un *job object* que mata a sus procesos al
  cerrarse, las VMs caerán con él.

## Pruebas

`cargo test -p oxhive-supervisor` usa procesos reales: `examples/modulo_falso.rs` puede salir,
colgarse, ignorar el cierre o dejar un hijo vivo.
