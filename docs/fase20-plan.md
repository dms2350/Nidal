# Nidal: plan de la v0.20 (añadir y quitar discos de datos en caliente)

> Fecha: 2026-12-22. Punto de partida: v0.19.0 (`da52018`).
> Objetivo: añadir y quitar discos de datos sin apagar la VM.

## Decisiones

- **D1. Solo virtio.** El AHCI de q35 no admite conexión en caliente en QEMU: con bus SATA se sigue pidiendo apagar la VM (409).
- **D2. Un puerto PCIe por disco.** El bus raíz de q35 tampoco la admite, así que cada VM virtio arranca con tres `pcie-root-port` (`hp1` a `hp3`) en direcciones fijas. Un disco usa el puerto de su hueco tanto si se añadió encendida como apagada: la topología es la misma tras reiniciar y en el destino de una migración en vivo.
- **D3. Los discos ya existentes no se mueven.** Ocupan una dirección del bus raíz, y sacarlos de ahí cambiaría el nombre de las tarjetas de red adicionales dentro del invitado. La migración 0032 los marca (`volumes.fixed_pci`), siguen donde estaban y se quitan con la VM apagada. Un clon hereda la marca.
- **D4. Quitar espera al invitado.** Nidal pide la expulsión y solo borra el fichero cuando QEMU ha soltado el disco. Si el invitado no responde en 20 s, da 409 y no borra nada; se puede repetir.
- **D5. VMs arrancadas antes de la v0.20.** No tienen los puertos: el error pide apagarlas y encenderlas una vez.
- **D6. Mismas reglas que antes.** Máximo 3 discos, cuota, protección, clones enlazados e instantáneas.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente y control, migración 0032 | API, línea de QEMU, y prueba del agente con QEMU real |
| S2 | Web, e2e multinodo con una Debian encendida y cierre: README, sitio, openapi, versión 0.20.0 | CI e ISO en verde |
