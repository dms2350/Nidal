# Nidal: plan de la v0.23 (cambiar la IP fija de una tarjeta)

> Fecha: 2026-12-22. Punto de partida: v0.22.0 (`58b8374`).
> Objetivo: poner, cambiar o quitar la IP fija de una VM en `lan` después de crearla.

## Decisiones

- **D1. El mismo `PATCH /api/instances/{id}/nics/{slot}`**, con `ip` y `gateway` opcionales. El cuerpo describe cómo queda la tarjeta: en `lan` y sin `ip`, por DHCP. Sirve también para cambiar de red y dar la IP a la vez.
- **D2. Las mismas reglas que al crear la VM**: solo en `lan` (en la red NAT la IP la asigna Nidal), no repetida en esa red, y no en un disco importado sin cloud-init (400).
- **D3. Solo la tarjeta principal.** Las adicionales se configuran dentro de la VM: Nidal no tiene cómo aplicarles una IP.
- **D4. Se aplica al reiniciar la VM**, con el disco cloud-init nuevo de la v0.22. En una VM instalada desde ISO, Nidal solo la apunta y no toca el nodo.
- **D5. El agente no cambia**: un nodo con la v0.22 ya lo admite.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Validación común, control y web | API, validación y web |
| S2 | e2e multinodo (paso 4b) y cierre: README, sitio, openapi, versión 0.23.0 | CI e ISO en verde |
