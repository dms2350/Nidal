# Nidal: plan de la v0.21 (añadir y quitar tarjetas de red en caliente)

> Fecha: 2026-12-22. Punto de partida: v0.20.0 (`75036f0`).
> Objetivo: añadir y quitar tarjetas de red adicionales sin apagar la VM.

## Decisiones

- **D1. Todos los modelos y con cualquier bus de disco.** virtio, e1000, e1000e y vmxnet3 entran y salen en caliente; comprobado con QEMU 8.2 y una Debian 13, en BIOS y UEFI (Debian cloud no trae driver de e1000: ahí solo se comprobó que el dispositivo recibe sus recursos).
- **D2. Un puerto PCIe por tarjeta.** Cada VM arranca con siete `pcie-root-port` (`np1` a `np7`), en las siete funciones de la dirección 0x1e, al final del bus raíz, para no mover nada de lo que ya hay. La tarjeta usa el puerto de su hueco tanto si se añadió encendida como apagada, así que conserva su nombre al reiniciar.
- **D3. Las tarjetas ya existentes no se mueven.** Cambiarían de nombre en el invitado. La migración 0033 las marca (`nics.fixed_pci`) y se quitan con la VM apagada. Un clon hereda la marca.
- **D4. Primero la reserva, luego la tarjeta.** Se guarda en la DB y en el DHCP antes de conectarla; si el nodo falla, se deshace.
- **D5. Quitar espera al invitado.** 20 s, como los discos; si no la suelta, 409 y todo queda igual. Se puede repetir.
- **D6. La principal no se quita**, y su red no se cambia en caliente.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente, control y migración 0033 | API, línea de QEMU, y prueba del agente con QEMU real |
| S2 | Web, e2e multinodo con una Debian encendida y cierre: README, sitio, openapi, versión 0.21.0 | CI e ISO en verde |
