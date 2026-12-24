# Nidal: plan de la v0.49 (el nodo)

> Fecha: 2026-12-24. Punto de partida: v0.48.5.
> Objetivo: saber desde la web cómo está el equipo donde corren las VMs, y cuidarlo sin entrar por SSH.

## Partes

- **v0.49.0. Resumen del nodo:** % de CPU, espera de disco, carga, swap, tiempo encendido, modelo de CPU, modo de arranque y gráficas por periodo.
- **v0.49.1. Discos físicos con su salud.** Solo ver.
- **v0.49.2. Registro y servicios de Nidal.** Pendiente.
- **v0.49.3. Reiniciar y apagar el equipo,** escribiendo su nombre. Pendiente.
- **v0.49.4. DNS y zona horaria.** Pendiente.
- **v0.49.5. Actualizaciones de Debian.** Pendiente.

## Decisiones de la v0.49.0

- **D1. Cada nodo tiene sus gráficas,** no solo el del control: la última hora en memoria, y hasta un año en `node_metrics`, con los mismos tramos que las VMs.
- **D2. Un nodo que deja de responder conserva sus puntos:** al volver se ve el hueco, no una gráfica vacía.
- **D3. La red es la de las tarjetas físicas.** Los puentes y las tarjetas de las VMs contarían lo mismo dos veces.
- **D4. La espera de disco va junto a la CPU,** porque se mide igual: una CPU libre con mucha espera es un disco que no da más.
- **D5. La gráfica del centro de datos no cambia:** sigue en vivo y solo del nodo local.

Campos dejados fuera de la v0.49.0:

- KSM y ARC de ZFS: Nidal no usa ninguno de los dos.
- Presión de CPU, disco y memoria (PSI): la carga y la espera de disco ya dicen si falta algo.
- Lista de versiones de los paquetes: bastan Nidal, QEMU y el kernel.
- Estado de los repositorios: con las actualizaciones de Debian.

## Decisiones de la v0.49.1

- **D6. Página propia en el menú del nodo,** «Discos físicos». «Discos» sigue siendo la de los discos de las VMs.
- **D7. No se despierta un disco dormido** para mirarlo: ese no dice su salud hasta que se use.
- **D8. Un disco que no contesta en 10 segundos sale sin salud,** y no deja sin ver los demás.
- **D9. El desgaste es la vida gastada, en %.** Un NVMe la dice; en un SSD SATA se saca de los atributos cuyo valor es la vida que le queda, y si no tiene ninguno conocido, no sale.
- **D10. Nada se guarda:** se lee al abrir la página.

Campos dejados fuera de la v0.49.1:

- Inicializar con GPT y borrar un disco: van con crear un almacén en un disco vacío (v0.50).
- Listas de LVM, carpetas y ZFS: el uso de cada disco ya lo dice, y los almacenes tienen su versión (v0.50).
- Las «flags» de cada atributo S.M.A.R.T.: no ayudan a decidir nada.
- Avisar por webhook de un disco que falla: con las notificaciones (v0.52).
- Discos detrás de un RAID por hardware: cada controladora se pregunta de una forma.

## Fuera, salvo que el usuario diga que sí

- Terminal de root en la web.
- Cambiar la red del equipo.

## Pruebas

v0.49.0: en un navegador, con el equipo real de desarrollo: los datos del equipo, las cuatro gráficas, los periodos y el móvil. El guardado por tramos de un segundo nodo, con el nodo de pruebas. Sin probar: un equipo con varios zócalos o arrancado con UEFI, un nodo remoto real y las gráficas con días de historial.
