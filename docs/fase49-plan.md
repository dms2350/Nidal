# Nidal: plan de la v0.49 (el nodo)

> Fecha: 2026-12-24. Punto de partida: v0.48.5.
> Objetivo: saber desde la web cómo está el equipo donde corren las VMs, y cuidarlo sin entrar por SSH.

## Partes

- **v0.49.0. Resumen del nodo:** % de CPU, espera de disco, carga, swap, tiempo encendido, modelo de CPU, modo de arranque y gráficas por periodo.
- **v0.49.1. Discos físicos con su salud.** Solo ver. Pendiente.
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

## Fuera, salvo que el usuario diga que sí

- Terminal de root en la web.
- Cambiar la red del equipo.

## Pruebas

v0.49.0: en un navegador, con el equipo real de desarrollo: los datos del equipo, las cuatro gráficas, los periodos y el móvil. El guardado por tramos de un segundo nodo, con el nodo de pruebas. Sin probar: un equipo con varios zócalos o arrancado con UEFI, un nodo remoto real y las gráficas con días de historial.
