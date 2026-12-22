# Nidal: plan de la v0.29 (VLANs)

> Fecha: 2026-12-22. Punto de partida: v0.28.0 (`7cc37a8`).
> Objetivo: poner VMs en una VLAN de la red física sin tocar a mano la red de cada nodo. Hasta ahora solo había la red interna y el puente `lan`, sin etiquetar.

## Decisiones

- **D1. Una VLAN es una red más** (nombre y etiqueta de 1 a 4094), no un campo de cada tarjeta: se elige donde ya se elige la red, y las copias, el clonado, la migración y el cortafuegos sirven sin cambios. `POST /api/networks` y `DELETE /api/networks/{name}`, con Sys.Modify.
- **D2. Va siempre sobre el puente de `lan`** (`br0`). El puerto del switch de cada nodo tiene que llevar la VLAN etiquetada.
- **D3. En la base de datos el puente es `br0.<etiqueta>`.** El agente que lo recibe crea lo que falta al enganchar la tarjeta: la interfaz `nidalt<etiqueta>` sobre `br0` y el puente `nidalv<etiqueta>`. Un nodo sin actualizar rechaza ese nombre con un error; nunca mete la VM en la red sin etiquetar. No hay orden nueva en el protocolo.
- **D4. No se activa el filtrado de VLAN de `br0`**: es del administrador y por él pasa la IP del host. La red `lan` sigue llevando el cable tal cual, también las tramas etiquetadas: una VM en `lan` con permisos dentro puede etiquetar las suyas. Para aislar a una VM hay que ponerla en una VLAN.
- **D5. El host no participa en la VLAN**: sin IP y con IPv6 desactivado en las dos interfaces, para que no se abra el panel desde ella.
- **D6. Borrar** solo sin VMs (409 si las hay). Las interfaces del nodo se quedan hasta que se reinicie; no molestan.
- **D7. Restaurar como VM nueva** una copia cuya red se borró la deja en `default`, como hasta ahora con cualquier red que falte; nace apagada, así que hay tiempo de cambiarla.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: puente por VLAN al enganchar la tarjeta | unidad y real con dos espacios de red |
| S2 | API: crear, listar y borrar | API |
| S3 | Web: formulario y borrado en Redes | check, vitest |
| S4 | e2e: una VM pasa a una VLAN y vuelve | e2e multinodo |
| S5 | Cierre: README, sitio, versión 0.29.0 | CI e ISO en verde |
