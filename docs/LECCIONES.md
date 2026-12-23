# Lecciones de otras plataformas

Problemas documentados en Proxmox VE y VMware vSphere, y la regla de diseño que Oxhive
deriva de cada uno. No es una lista completa: se priorizan los que pierden datos, tumban
el clúster, abren agujeros de seguridad o complican la operación. Los hilos de foro son
experiencias de usuarios, no diagnósticos oficiales.

| # | Qué ocurrió | Regla en Oxhive | Estado |
|---|---|---|---|
| 1 | Con HA activa, perder el quórum por un corte o por latencia de red puede reiniciar todos los nodos a la vez ([hilo 1](https://forum.proxmox.com/threads/corosync-ha-cluster-wide-reboot.166596/), [hilo 2](https://forum.proxmox.com/threads/getting-rid-of-watchdog-emergency-node-reboot.136789/)) | Perder el quórum nunca reinicia el host. Solo se detiene lo que tenga una concesión de HA caducada; las demás VMs siguen | Clúster |
| 2 | Sin quórum, la configuración pasa a solo lectura, algo habitual con dos nodos ([pmxcfs](https://pve.proxmox.com/pve-docs/pmxcfs.8.html)) | Cada nodo gestiona sus VMs locales sin depender del clúster. El quórum solo se exige para decisiones compartidas | Núcleo: sí |
| 3 | El tráfico de almacenamiento interfiere con la red del clúster (hilos anteriores) | Canales separados, y límite de ancho de banda para reparaciones | Clúster, almacenamiento |
| 4 | Un destino de copias lento frena o congela la VM ([hilo](https://forum.proxmox.com/threads/i-o-stall-while-backup-to-pbs-is-running-and-fdatasync-failure-after-backup-fails.182100/)) | La copia nunca bloquea al invitado: si no da tiempo, falla la copia | Pendiente |
| 5 | Se podía entrar sin contraseña manipulando el paso del segundo factor ([CVE-2023-54391](https://www.sentinelone.com/vulnerability-database/cve-2023-54391/)) | Una única ruta de autenticación, denegar por defecto y tests de los casos negativos | Núcleo: sí |
| 6 | Opciones de red que permitían ejecutar órdenes como root y permisos incompletos en la API ([avisos](https://forum.proxmox.com/threads/proxmox-virtual-environment-security-advisories.149331/post-740756)) | Sin shell ni opciones libres de QEMU: tipos cerrados y nombres con lista blanca | Núcleo: sí |
| 7 | Ransomware a través de un servicio de descubrimiento expuesto ([Rapid7](https://www.rapid7.com/blog/post/2023/02/06/ransomware-campaign-compromising-vmware-esxi-servers/)) | Escuchar solo en 127.0.0.1 por defecto; sin servicios auxiliares en red | Núcleo: sí |
| 8 | Un certificado interno caducado impide entrar en vCenter ([Broadcom](https://knowledge.broadcom.com/external/article/344201/vcenter-server-login-fails-or-hangs-due.html)) | Nada interno que caduque en silencio: canal entre nodos con claves, sin certificados | Clúster |
| 9 | El seguimiento de bloques cambiados omitía sectores y las copias incrementales salían mal ([IBM](https://www.ibm.com/support/pages/node/869964), [tras ampliar un disco](https://knowledge.broadcom.com/external/article?legacyId=95965)) | Una copia no es válida hasta verificar sus sumas; ante la duda, copia completa | Pendiente |
| 10 | Demasiados nodos en mantenimiento dejan objetos inaccesibles ([Broadcom](https://knowledge.broadcom.com/external/article/442639/vsan-objects-inaccessible-due-to-cluster.html)) | El mantenimiento se simula antes y se rechaza si rompe la redundancia, explicando por qué | Colocación |
| 11 | Un nodo ha salido de mantenimiento para una capa pero no para otra ([Broadcom](https://knowledge.broadcom.com/external/article/440571/vsan-resolving-inaccessible-vms-caused-b.html)) | Un solo estado de mantenimiento, del que derivan todas las capas | Clúster |
| 12 | Apagón más fallo de disco: datos inaccesibles y resincronización parada ([Broadcom](https://knowledge.broadcom.com/external/article/437376/vsan-objects-inaccessible-following-abru.html)) | Confirmar una escritura solo cuando esté en disco en la mayoría; probar cortes en cada paso | Almacenamiento |
