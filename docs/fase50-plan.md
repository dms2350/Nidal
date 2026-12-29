# Nidal: plan de la v0.50 (almacenamiento)

> Fecha: 2026-12-24. Punto de partida: v0.49.5.
> Objetivo: ver y cuidar todos los almacenes desde un sitio, sin buscarlos en «Copias» ni en el registro.

## Partes

- **v0.50.0. Página única** con todos los almacenes, su espacio, lo que guardan y si algún nodo no los puede usar.
- **v0.50.1. Activar, desactivar y editar** un almacén NFS o S3.
- **v0.50.2. Ficha de cada almacén** desde el árbol: uso por periodo y contenido.
- **v0.50.3. Crear un almacén en un disco vacío** (LVM-thin o carpeta), escribiendo el nombre del disco.

## Decisiones de la v0.50.0

- **D1. Una fila por almacén;** la carpeta local y los pools de LVM-thin, una por nodo, porque cada uno tiene su propio sitio.
- **D2. Un NFS o un S3 se da por bueno solo si todos los nodos lo pueden usar.** Si no, sale qué nodo falla y el motivo que dio al montarlo.
- **D3. Un NFS montado que no contesta en 3 segundos cuenta como fallo,** y no deja la página esperando.
- **D4. Un S3 no dice cuánto le queda:** sale lo que ocupan sus copias.
- **D5. Un almacén nuevo se monta al momento,** sin esperar a la vuelta de cada 30 segundos.

Campos del mapeo dejados fuera de la v0.50.0:

- Elegir qué guarda cada almacén: cada tipo guarda siempre lo mismo.
- Límite de ancho de banda y opciones de reserva previa: no hacen falta para lo que Nidal guarda.
- Retención por almacén: cada tarea de copias tiene la suya, y va con la v0.51.
- Más tipos (SMB, iSCSI, ZFS, BTRFS): con NFS, S3 y LVM-thin se cubre lo normal sin más dependencias. Ceph y RBD, fuera por ligereza.
- Importar desde otro hipervisor por la red: ya se importan sus discos subiéndolos.

## Pruebas

v0.50.0: en un navegador, con un pool de LVM-thin de verdad, un almacén montado con su espacio y uno que no se puede montar: los datos, el motivo del fallo, añadir, quitar y el móvil. Con dos nodos, el reparto de copias, un nodo que falla y un NFS que no contesta, con el nodo de pruebas. Sin probar: un NAS real que deja de contestar.
