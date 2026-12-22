# Nidal: plan de la v0.30 (más redes internas)

> Fecha: 2026-12-22. Punto de partida: v0.29.0 (`8db5ee6`).
> Objetivo: separar grupos de VMs (pruebas, producción, un cliente) sin tocar la red física. Hasta ahora solo había una red interna, `default`, y todas sus VMs se ven entre sí.

## Decisiones

- **D1. Se crean como las VLANs**: `POST /api/networks` con `cidr` en vez de `vlan`; se borran igual. Son redes `nat` como `default`: Nidal reparte las IPs, hay DHCP y las VMs salen a Internet por el host. Alta, tarjetas, clonado, copias, migración y cortafuegos sirven sin cambios.
- **D2. Subred privada (RFC 1918) de /16 a /29**, escrita con su dirección de red, que no se cruce con otra red interna ni con una red del propio host (lo comprueba el nodo al crear el puente). La puerta de enlace es la primera IP.
- **D3. Aisladas entre sí**: una VM no llega a las VMs de otra red interna. Lo hace una cadena `forward` en la tabla de nft de cada red nueva; la de `default` no cambia.
- **D4. Puente `nidaln` + 8 cifras del id de la red**: nunca se reutiliza, así que un nodo que estaba apagado al borrar y crear redes no mezcla la configuración de dos.
- **D5. El control manda a cada nodo la lista completa** (`sync_networks`, al crear, al borrar y cada 30 s); el nodo crea las que faltan y quita las que sobran si no tienen ninguna VM enganchada. Es una orden nueva del protocolo: un nodo anterior la rechaza, en vez de cambiar el NAT de `default` por el de la red nueva.
- **D6. Cada nodo tiene la suya**, como `default`: dos VMs de la misma red interna en nodos distintos no se ven. Para eso están `lan` y las VLANs.
- **D7. Un `dnsmasq` por red**, todos con el mismo fichero de reservas: cada uno solo atiende las IPs de su subred.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: crear, aislar y quitar redes | unidad y real con espacios de red |
| S2 | API: `cidr` en el alta, sincronización con los nodos | API |
| S3 | Web: tipo de red en el formulario y borrado | check, vitest |
| S4 | e2e: una VM pasa a una red interna nueva y vuelve | e2e multinodo |
| S5 | Cierre: README, sitio, versión 0.30.0 | CI e ISO en verde |
