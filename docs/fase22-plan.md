# Nidal: plan de la v0.22 (cambiar la red de una tarjeta)

> Fecha: 2026-12-22. Punto de partida: v0.21.0 (`84ab65b`).
> Objetivo: pasar cualquier tarjeta de una VM, también la principal, a otra red sin apagarla.

## Decisiones

- **D1. Se mueve el tap, no la tarjeta.** La tarjeta, su MAC y su nombre en el invitado no cambian; vale para todos los modelos y también para las tarjetas anteriores a la v0.21.
- **D2. El cable se desconecta 2 s** (`set_link`), para que un invitado con DHCP pida su IP nueva solo. Comprobado con una Debian 13: la tiene en unos 2 s.
- **D3. IP nueva de la IPAM** en la red NAT; en `lan` la da el router. La IP fija elegida al crear la VM se pierde al cambiar de red. Poner otra IP fija en `lan` queda fuera.
- **D4. Primero la reserva, luego el nodo**, como al añadir una tarjeta. Si el nodo falla, vuelven la red y la IP anteriores.
- **D5. Las imágenes cloud reciben un disco cloud-init nuevo** cuando cambia la principal, escrito sobre el mismo fichero para que lo lea también un reinicio desde dentro. Desde esta versión el disco pide aplicar la red en cada arranque (`updates.network.when`). cloud-init usa lo guardado en el arranque anterior, así que una VM creada antes lo aplica en el segundo reinicio.
- **D6. En pausa no se cambia**: el invitado no vería el cable.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente, control y `PATCH /api/instances/{id}/nics/{slot}` | API y prueba del agente con QEMU real |
| S2 | Web, e2e multinodo con una Debian que pasa de `lan` a `default`, y cierre: README, sitio, openapi, versión 0.22.0 | CI e ISO en verde |
