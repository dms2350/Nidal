# Nidal: plan de la v0.19 (agrandar los discos de datos)

> Fecha: 2026-12-22. Punto de partida: v0.18.0 (`17c5ea3`).
> Objetivo: que un disco de datos pueda crecer como ya crece el del sistema, sin apagar la VM.

## Decisiones

- **D1. Una ruta por disco.** `PATCH /api/instances/{id}/disks/{slot}` con `size_gb`. El disco del sistema sigue en los recursos de la VM (`disk_gb`).
- **D2. Encendida o apagada.** El agente decide: `block_resize` si la VM está en marcha y `qemu-img resize` si no.
- **D3. Solo crece.** Lo comprueba el control y también el agente: `block_resize` sabe reducir y eso perdería datos.
- **D4. Las mismas reglas que el del sistema.** 409 con instantáneas o con clones enlazados; la cuota cuenta solo lo que crece.
- **D5. La partición, desde el invitado.** Nidal no toca las particiones ni los sistemas de ficheros.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente y control | API, y prueba del agente con QEMU real |
| S2 | Web, e2e multinodo y cierre: README, sitio, openapi, versión 0.19.0 | CI e ISO en verde |
