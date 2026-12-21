# Nidal: plan de la v0.8 (discos en almacén compartido y migración en vivo)

> Fecha: 2026-12-21. Punto de partida: v0.7.0 (`01a84d8`).
> Objetivo: que una VM pueda tener sus discos en un almacén NFS que ven todos los nodos y, con eso, pasar de un nodo a otro encendida, sin cortar el servicio. Hoy (v0.4) solo hay migración en frío y copia todos los discos.

## Decisiones

- **D1. Se reutilizan los almacenes NFS de la v0.5** (`backup_stores`): el reconciliador ya los monta en cada nodo en `/var/lib/nidal/backup-stores/<nombre>`. Los discos de VM van en la subcarpeta `vms/<id>/` del almacén. No hay tabla nueva de almacenamiento.
- **D2. La VM elige almacén al crearse** (`instances.store`, `local` por defecto). En el agente, `instances/<id>` pasa a ser un enlace simbólico a `<montaje>/vms/<id>`, así el resto del código (QEMU, instantáneas, copias, redimensionar) no cambia.
- **D3. Borrar una VM compartida borra sus ficheros del almacén; migrarla no.** El nodo de origen solo «suelta» la VM (unidad, tap y enlace), y el de destino la «adopta» (crea el enlace y la unidad sin tocar los discos). La migración en frío de una VM compartida deja de copiar discos.
- **D4. Un almacén con VMs no se puede borrar** (409), igual que uno usado por una tarea de copias.
- **D5. Migración en vivo solo con discos compartidos.** El destino arranca QEMU con `-incoming defer`; el control ordena por QMP `migrate-incoming` en el destino y `migrate` en el origen, sigue `query-migrate` para el progreso y, al acabar, cambia `node_id`. Si falla, el origen sigue con la VM encendida y el destino se limpia.
- **D6. Misma CPU.** Las VMs usan `-cpu host`: la migración en vivo exige nodos con la misma CPU. Se avisa en la documentación; un modelo de CPU elegible queda fuera de la v0.8.
- **D7. Permisos.** Migrar en vivo pide lo mismo que en frío (VM.Allocate sobre la VM).

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| S1 | Migración 0023 `instances.store`; `store` en la petición de alta y en `InstanceSpec`; el agente crea `instances/<id>` como enlace al almacén montado (409 si no lo está) | `migrations/`, `api/instances.rs`, `nidal-common/model.rs`, `nidal-agent/storage.rs` | unidad del enlace; API con `FakeNode` |
| S2 | Borrar sigue el enlace; no se borra un almacén con VMs; migración en frío de una VM compartida sin copiar discos (`release`/`adopt` en el `NodeApi`) | `nidal-agent/lib.rs`, `remote.rs`, `api/backup_stores.rs`, `api/instances.rs` | API con `FakeNode` |
| S3 | Web: selector de almacén al crear la VM y columna/dato «Almacén» en la VM | `web/src/routes/`, `CreateForm` | `npm run check` |
| S4 | Agente: arrancar en modo `-incoming defer`, `migrate-incoming`, `migrate` y `query-migrate` por QMP | `nidal-agent/qemu.rs`, `qmp.rs`, `lib.rs` | unidad de la línea de QEMU y del parseo de `query-migrate` |
| S5 | Control: tarea `vm_migrate_live` (`POST /api/instances/{id}/migrate` con `{node, online: true}`), progreso y vuelta atrás | `api/instances.rs`, `remote.rs` | API con `FakeNode` |
| S6 | Web: casilla «en vivo» en Migrar; e2e multinodo con NFS en el propio host | `web/`, `.github/workflows/`, `scripts/` | e2e en CI |
| S7 | Cierre: README, sitio, openapi, versión 0.8.0 | `README*.md`, `docs/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.8: migración en vivo con discos locales (copia de bloques), cifrado TLS del flujo de migración (va en claro por la red del clúster: se documenta), modelos de CPU elegibles, mover los discos de una VM existente entre almacenes, LVM-thin.
