# Nidal: plan de la v0.5 (copias fuera del host)

> Fecha: 2026-12-21. Punto de partida: v0.4.2 (`7e6ac15`).
> Objetivo: que una copia de seguridad sobreviva a la pérdida del disco o del host, y que con varios nodos una copia hecha en uno se pueda restaurar en otro. Es lo primero que pregunta quien viene de VMware: dónde quedan las copias.

## Decisiones

- **D1. Destino NFS, no un protocolo propio.** Casi cualquier NAS exporta NFS, y el kernel ya lo monta. SMB y S3 quedan fuera: SMB pide credenciales guardadas y S3 no se monta como carpeta.
- **D2. Nidal monta el recurso él mismo.** Un almacén de copias es `{nombre, servidor, export}` en la DB del control (del clúster, sin `project_id`; las opciones de montaje las fija Nidal). Cada agente lo monta en `/var/lib/nidal/backup-stores/<nombre>` con `mount -t nfs` (`nfs-common` pasa a ser dependencia del `.deb` y de la ISO). Nada de editar `/etc/fstab` a mano.
- **D3. El almacén `local` existe siempre** y es la carpeta de hoy (`/var/lib/nidal/backups`): las copias que ya hay no se mueven.
- **D4. El agente sigue trabajando con carpetas.** `backups_dir(data_dir)` pasa a `store_dir(data_dir, store)`; el resto del código de copias no cambia. La copia se escribe en un temporal `.part-` en el propio almacén y se renombra al acabar, como hoy.
- **D5. Tabla `backups` con columna `store`.** Restaurar o convertir en imagen usa el almacén de la copia. Con un almacén NFS montado en todos los nodos, se puede restaurar en otro nodo (el control elige el nodo de la VM; si la VM ya no existe, el nodo que se pida).
- **D6. Fallos.** Si el montaje falla, la copia falla con un error claro («el almacén X no está montado») y se notifica por el webhook como cualquier tarea fallida. Nunca se escribe en la carpeta vacía del punto de montaje: se comprueba que es un punto de montaje antes de copiar.

## Pasos

Cada paso termina con pruebas, commit y push; la CI tiene que quedar en verde.

| ID | Paso | Archivos principales | Pruebas |
|---|---|---|---|
| B1 | Migración: tabla `backup_stores` (con `local`) y columna `backups.store` (`local` por defecto); `GET/POST/DELETE /api/backup-stores` (Datastore.Allocate; borrar solo si no tiene copias) | `migrations/0018_backup_stores.sql`, `api/backups.rs` | test de API |
| B2 | Agente: `NodeApi::mount_backup_store` / `unmount_backup_store`; montar con `mount -t nfs`, comprobar el punto de montaje (`/proc/self/mountinfo`) | `nidal-agent/src/backup.rs`, `nidal-common` | test de la comprobación de montaje (función pura) |
| B3 | `store_dir` en lugar de `backups_dir`; parámetro `store` en copiar, restaurar, convertir, borrar y listar | `backup.rs`, `api/backups.rs`, `remote.rs` | tests actuales con `local` y otro almacén en una carpeta |
| B4 | Reconciliador: montar en cada nodo los almacenes que faltan; copias programadas con almacén de destino | `reconcile.rs`, `api/backups.rs` | test con `FakeNode` |
| B5 | Restaurar en otro nodo desde un almacén compartido | `api/backups.rs` | test con dos `FakeNode` |
| B6 | Web: almacenes en la página Copias (alta, baja, estado) y selector de almacén al copiar y en las tareas programadas; CLI `--store` | `web/src/routes/backups`, `nidal-cli` | vitest y `npm run check` |
| B7 | e2e con un servidor NFS en la CI (`nfs-kernel-server` en el runner) y cierre: README, web, `nfs-common` en el `.deb` y la ISO, versión 0.5.0 | `tests/`, `README*.md`, `crates/nidal-server/Cargo.toml`, `scripts/build-iso.sh` | CI e ISO en verde |

Fuera de la v0.5: SMB, S3, copias incrementales, cifrado de copias y almacenamiento compartido para los discos de las VMs (va después, con la migración en vivo).
