# Nidal: plan de la v0.11 (mover discos entre almacenamientos)

> Fecha: 2026-12-21. Punto de partida: v0.10.0 (`9bd979d`).
> Objetivo: llevar los discos de una VM ya creada de la carpeta local de su nodo a un almacén NFS, de vuelta, o de un almacén a otro. Hasta ahora el almacén solo se elegía al crear la VM, así que una VM vieja no podía pasar a migración en vivo ni a HA.

## Decisiones

- **D1. Solo con la VM apagada** (409 si no). Copiar un disco en uso exigiría `blockdev-mirror` de QEMU; queda fuera.
- **D2. Copiar y después cambiar.** El agente copia la carpeta entera de la VM (disco del sistema, discos de datos, seed de cloud-init, variables UEFI) a un temporal en el destino; solo con la copia completa aparta el origen, pone el destino (enlace a `<almacén>/vms/<id>` o carpeta local) y borra el origen. Si la copia falla, la VM sigue donde estaba.
- **D3. Sin conservar el dueño de los ficheros** (`cp -r --sparse=always --preserve=mode,timestamps`): un NFS con `root_squash` no deja cambiarlo. Los huecos del qcow2 se mantienen.
- **D4. HA.** Una VM con HA no puede volver a `local` (409): la HA exige discos compartidos. Entre dos almacenes sí.
- **D5. Permisos.** VM.Config sobre la VM y Datastore.Allocate.
- **D6. Tarea** `vm_move_store` (`POST /api/instances/{id}/move-store` con `{"store": "local" | <nombre>}`), con el candado de la VM mientras copia; al acabar se actualiza `instances.store`.

## Pasos

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| S1 | `storage::move_instance_dir`, `NodeApi::move_disks` (agente, protocolo, `RemoteNode`, `FakeNode`) y la API | `nidal-agent`, `nidal-common`, `api/instances.rs` | unidad con carpetas temporales, API con `FakeNode` |
| S2 | Web: «Mover discos» en la pestaña Hardware de la VM (apagada), con selector del almacén | `web/src/routes/vms/[id]` | `npm run check`, vitest |
| S3 | Cierre: README, sitio, openapi, versión 0.11.0 | `README*.md`, `site/`, `Cargo.toml` | CI e ISO en verde |

Fuera de la v0.11: mover discos con la VM encendida, mover un solo disco, otros tipos de almacenamiento.
