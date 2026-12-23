# Nidal: plan de la v0.41 (discos en LVM-thin)

> Fecha: 2026-12-23. Punto de partida: v0.40.0 (`bd76528`).
> Objetivo: que una VM pueda tener sus discos en un pool de volúmenes finos de LVM del nodo (otro disco, o el grupo de volúmenes que ya hay) y no en ficheros sobre el sistema de ficheros del sistema.

## Decisiones

- **D1. qcow2 dentro de cada volumen**, no raw. Las instantáneas, las copias incrementales, los clones enlazados y los discos apoyados en su imagen base dependen de qcow2 y siguen igual. Se ahorra el sistema de ficheros del nodo; el coste es la capa de qcow2, que ya se pagaba.
- **D2. `diskN.qcow2` pasa a ser un enlace al volumen** (`/dev/<grupo>/nidal-<vm>-<azar>`) en la carpeta local de la VM, donde siguen el seed, las variables UEFI y el TPM. La marca `.nidal-pool` dice dónde nacen sus discos nuevos. Sustituir un disco es, como antes, renombrar un temporal; después se borran los volúmenes de la VM a los que ya no apunta ningún enlace.
- **D3. Nidal no crea ni borra pools ni toca volúmenes ajenos** (solo `nidal-<vm>-*`). El pool se crea una vez con `lvcreate --type thin-pool`; cada nodo dice los que tiene en `HostInfo.thin_pools`. Sin tabla nueva: `instances.store` guarda `<grupo>/<pool>`, que por la barra no se confunde con un NFS.
- **D4. Es un almacén de un solo nodo**, como `local`: sin HA ni migración en vivo. La migración en frío copia los discos y deja la VM en el disco local del destino. «Mover discos» va y viene entre local, pool y NFS (pool y NFS, pasando por el disco local), y conserva las instantáneas.
- **D5. El volumen es algo mayor que el disco** (metadatos de qcow2) y crece antes de cada instantánea y al agrandar: lo que no se escribe no ocupa.
- **D6. Un pool lleno para todas sus VMs:** las copias dejan 1 GiB libre también ahí, y el panel y el webhook avisan (`pool_low`, `pool_ok`). Cuenta lo que se llene antes, datos o metadatos.
- **D7. Nodo anterior a la v0.41:** no anuncia pools, así que no se le puede pedir ninguno; y su agente rechaza el nombre.

Fuera de la v0.41: crear el pool desde Nidal, imágenes y copias en LVM, ampliar el pool, raw.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: `lvm.rs`, alta, discos de datos, clonado, restaurar, instantáneas, agrandar, mover | prueba real con un pool en un fichero |
| S2 | Control: `store` con pool, `GET /api/thin-pools`, avisos | API con `FakeNode` |
| S3 | Web, dependencias del paquete, README, versión 0.41.0 | CI e ISO en verde |
