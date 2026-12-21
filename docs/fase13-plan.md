# Nidal: plan de la v0.13 (clones enlazados)

> Fecha: 2026-12-21. Punto de partida: v0.12.2 (`87f32b3`).
> Objetivo: sacar de una plantilla VMs que nacen al instante y solo ocupan lo que escriben. Hasta ahora cada clon copiaba todo lo que la plantilla había escrito sobre su imagen.

## Decisiones

- **D1. Solo desde una plantilla.** `POST /api/instances/{id}/clone` acepta `linked: true` (409 si la origen no es plantilla). Una plantilla no se enciende, así que su disco no cambia por debajo de los clones.
- **D2. Discos.** Cada `diskN.qcow2` del clon es un qcow2 vacío apoyado en `../<plantilla>/diskN.qcow2`. La ruta relativa vale igual en la carpeta local que en un almacén NFS, desde cualquier nodo.
- **D3. `instances.linked_to`** (migración 0028) apunta a la plantilla; sale en `Instance`.
- **D4. Una plantilla con clones enlazados no se toca:** 409 al borrarla, desmarcarla, mover sus discos, migrarla con disco local, restaurarle una copia, agrandar o quitar discos y crear, borrar o recuperar instantáneas.
- **D5. El clon se independiza al cambiar de sitio.** Mover sus discos a otro almacén o migrarlo en frío con disco local los aplana y borra `linked_to`. Mover un clon enlazado exige que no tenga instantáneas (se perderían al aplanar). Con discos compartidos, migrar no los toca y sigue enlazado.
- **D6. Clonado completo de un clon enlazado:** la copia sigue apoyada en la misma plantilla y hereda `linked_to`.

Límite conocido: tras restaurar una copia, el disco del sistema del clon ya no depende de la plantilla, pero `linked_to` se conserva (sus discos de datos pueden seguir enlazados). Para soltarla hay que mover los discos o borrar el clon.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Migración, agente, protocolo y API | unidad con qemu-img, API con `FakeNode` |
| S2 | Web (casilla «Clon enlazado», plantilla en la ficha) y paso en el e2e multinodo con QEMU real | `npm run check`, CI |
| S3 | Cierre: README, sitio, openapi, versión 0.13.0 | CI e ISO en verde |
