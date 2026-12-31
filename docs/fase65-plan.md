# Nidal: plan de la v0.65 (contenedores Linux, lo básico)

> Fecha: 2026-12-31. Punto de partida: v0.64.0. Sale en la v0.65.0, de una vez, y «en pruebas».
> Objetivo: contenedores Linux junto a las VMs, para lo que no necesita un equipo entero: gastan mucho menos.

## Qué es un contenedor en Nidal

- **D1. Una fila más de `instances`,** con su columna `container` (JSON; nula en una VM). Comparte con las VMs número, nombre, etiquetas, permisos, cuotas, tareas, historial, cortafuegos, límite de red, encendido automático y apagado ordenado, sin duplicar nada.
- **D2. LXC 6 de Debian 13** (`lxc`, `lxcfs`, `uidmap`, `apparmor`). Su proceso es la misma unidad de systemd que la de una VM (`nidal-vm-<id>`): sigue encendido al reiniciar o actualizar Nidal. No se usan ni su lista de contenedores ni su puente: `lxc-net` queda apagado.
- **D3. Solo sin privilegios.** Cada contenedor encendido tiene su propio rango de 65536 usuarios (desde 1879048192, por encima de los de systemd), así que el root de uno no es nadie ni en el equipo ni en otro contenedor. AppArmor con perfil propio y seccomp siempre: si faltan, no arranca. Los ficheros se guardan sin desplazar y el núcleo los traduce al montar: el rango puede cambiar de un encendido a otro.
- **D4. Aísla menos que una VM,** porque comparte el núcleo del equipo. La web lo dice al crearlo.

## El disco

Medido en una máquina virtual con Debian 13 (ext4, `fio`, 4 colas):

| | lee | escribe | lee 4k | escribe 4k | escribe 4k con `fsync` |
|---|---|---|---|---|---|
| sin capa | 24,2 GB/s | 7,2 GB/s | 92.000 | 93.000 | 207 |
| raw por loop | 12,2 GB/s | 3,6 GB/s | 90.000 | 86.000 | 98 |
| qcow2 por `qemu-nbd` | 4,0 GB/s | 2,4 GB/s | 109.000 | 56.000 | 92 |
| qcow2 por `qemu-storage-daemon` | 4,0 GB/s | 2,2 GB/s | 125.000 | 53.000 | 92 |

- **D5. qcow2 con ext4, servido por `qemu-storage-daemon`.** Lo que manda en un disco de verdad es el `fsync`, y ahí empatan. A cambio sirve todo lo que ya hay para las VMs: la plantilla como disco base, almacenes, LVM-thin, copias, instantáneas y clones, y las copias en caliente de la v0.66, porque ese programa habla el mismo protocolo que QEMU.
- **D6. Nada queda montado tras un corte.** El disco se monta en un espacio propio de la unidad, que desaparece con ella; otra unidad (`nidal-disk-<id>`) conecta y suelta el dispositivo. Si muere quien sirve el disco, el contenedor se para.
- **Si se llena el almacén del nodo,** el contenedor empieza a dar errores de disco y no se recupera solo: hay que hacer sitio y volver a encenderlo; sus datos siguen ahí (probado). Una VM se queda en pausa; a un contenedor no se le puede pausar el disco. Nidal avisa antes, cuando queda poco.
- **D7. Nidal nunca monta el disco de una VM ni uno que venga de fuera:** quien escribe en él sin pasar por el sistema de ficheros podría atacar al núcleo del equipo. Los de los contenedores los crea siempre Nidal, y ni un disco importado ni el de una VM se pueden guardar con nombre de plantilla. Un almacén NFS con discos de contenedores tiene que ser de confianza.

## Plantillas

- **D8. Una plantilla es una imagen más,** con el nombre acabado en `.ct`: un qcow2 con el sistema ya extraído. Extraerlo se hace una vez, y crear un contenedor es instantáneo.
- **D9. Lista corta** (Debian 13, Ubuntu 24.04 y 26.04, y la última Alpine) leída cada vez del índice de images.linuxcontainers.org, un servidor público para LXC: solo guarda los tres últimos días. Con su SHA-256 y por el proxy de salida.
- **D10. También un fichero propio** (`.tar.xz` o `.tar.gz`). Viene de fuera: se extrae en una unidad que solo puede escribir en el disco nuevo, sin red y sin poder crear dispositivos.

## Dentro

- **D11. Al encender, Nidal escribe** nombre, red y DNS, con el disco montado aparte y encerrado en él. Con un fichero `/etc/nidal-manual` dentro, no toca nada. La contraseña de root y las claves SSH, solo al crear. La contraseña no se guarda: Nidal solo pasa su resumen, y nunca en argumentos ni registros.
- **D12. Red por DHCP** salvo que se pida una IP fija. IPv6: automática, fija o ninguna.
- **D13. Las plantillas no traen servidor SSH.** Si se dan claves, se instala en el primer arranque (necesita internet).
- **D14. CPU, RAM y swap cambian en marcha,** hacia arriba y hacia abajo. El disco solo crece, y con el contenedor apagado.

## Fuera

- Para la v0.66: copias, instantáneas, clones, plantillas propias, más discos, mover de almacén y carpetas. Para la v0.67: varios equipos, alta disponibilidad y Docker. Mientras, la API responde que un contenedor aún no lo admite.
- Del alta: límite y peso de CPU (el límite, en la ficha), MTU, opciones de montaje, ACL y cuotas de disco, más de una tarjeta, y pausar.
- Contenedores con privilegios, imágenes OCI, dispositivos y carpetas cualesquiera del equipo, y scripts de enganche.
- Como mucho 128 contenedores encendidos por equipo.
