# Nidal: plan de la v0.50 (almacenamiento)

> Fecha: 2026-12-24. Punto de partida: v0.49.5.
> Objetivo: ver y cuidar todos los almacenes desde un sitio, sin buscarlos en «Copias» ni en el registro.

## Partes

- **v0.50.0. Página única** con todos los almacenes, su espacio, lo que guardan y si algún nodo no los puede usar.
- **v0.50.1. Activar, desactivar y editar** un almacén NFS o S3.
- **v0.50.2. Ficha de cada almacén** desde el árbol: uso por periodo y contenido.
- **v0.50.3. Crear un almacén en un disco vacío** como LVM-thin, escribiendo el nombre del disco.
- **v0.50.4. Una carpeta en un disco vacío,** para copias.

## Decisiones de la v0.50.0

- **D1. Una fila por almacén;** la carpeta local y los pools de LVM-thin, una por nodo, porque cada uno tiene su propio sitio.
- **D2. Un NFS o un S3 se da por bueno solo si todos los nodos lo pueden usar.** Si no, sale qué nodo falla y el motivo que dio al montarlo.
- **D3. Un NFS montado que no contesta en 3 segundos cuenta como fallo,** y no deja la página esperando.
- **D4. Un S3 no dice cuánto le queda:** sale lo que ocupan sus copias.
- **D5. Un almacén nuevo se monta al momento,** sin esperar a la vuelta de cada 30 segundos.

## Decisiones de la v0.50.1

- **D6. Desactivar lo desmonta en todos los nodos y no borra nada.** Sirve para apagar el NAS o cambiarlo de sitio.
- **D7. No se desactiva con VMs encendidas en él.** Una VM apagada no se puede encender hasta activarlo; las de inicio automático esperan y se encienden solas al activarlo, como con un NAS caído.
- **D8. La dirección de un NFS se cambia con él desactivado,** y solo si todos los nodos lo han soltado: así ninguno sigue escribiendo en el sitio de antes.
- **D9. Un S3 cambia de dirección, región y claves sin desactivarlo,** porque Nidal comprueba antes que puede escribir. El bucket y su carpeta no cambian: las copias están allí.
- **D10. Se fuerza el desmontaje solo si el servidor no contesta en 10 segundos.** Forzarlo corta lo que se esté escribiendo.

Campos del mapeo dejados fuera de la v0.50.1:

- Limitar un almacén a unos nodos: con alta disponibilidad y migración, conviene que lo vean todos.
- Versión de NFS: el servidor y el nodo eligen la más nueva que tienen los dos.

## Decisiones de la v0.50.2

- **D11. Una muestra de espacio cada 5 minutos,** en `store_metrics`, con los mismos tramos que las gráficas de los nodos: el espacio cambia despacio. De un almacén que no contesta no se guarda nada, para no pintarlo vacío.
- **D12. La ficha enseña el contenido y lleva a donde se gestiona:** restaurar, comprobar o borrar copias sigue en «Copias», e imágenes, en «Imágenes». Así no hay dos sitios para lo mismo.
- **D13. Los pools de LVM-thin tienen ficha, pero no salen en el árbol:** habría que preguntar a todos los nodos cada 5 segundos.

Campos del mapeo dejados fuera de la v0.50.2:

- Permisos por almacén: piden cambiar el modelo de permisos; van con la v0.54.
- Notas y protección de una copia, y borrar las antiguas de una VM: van con la v0.51.
- Comprobar el SHA-256 al subir una imagen y consultar una URL antes de descargarla: son de «Imágenes», no del almacén.
- Plantillas de contenedores: Nidal no tiene contenedores.

## Decisiones de la v0.50.3

- **D14. Primero, solo LVM-thin.** Los pools ya se detectan solos, así que el almacén nuevo sale en todas partes sin guardar nada en la base. Una carpeta en otro disco, útil para copias, pide un tipo de almacén nuevo, de un solo nodo: va aparte, en la v0.50.4.
- **D15. Solo discos vacíos, y se comprueba tres veces:** la web solo lo ofrece en ellos, el nodo lo vuelve a mirar con `lsblk` y `wipefs` justo antes, y LVM se ejecuta sin `-y`, así que se niega si encuentra algo.
- **D16. Se escribe el nombre del disco,** y eso mismo es lo que se manda.
- **D17. El pool se llama `<nombre>/vms` y ocupa el 95 % del disco:** el resto deja crecer los metadatos.

Campos del mapeo dejados fuera de la v0.50.3:

- Borrar un disco o un pool, e iniciar un disco con GPT: destruyen datos o no hacen falta. Un disco usado se vacía a mano en el nodo.
- Elegir entre LVM y LVM-thin: Nidal solo usa volúmenes finos.
- ZFS y RAID: fuera por ligereza, como en la v0.50.0.

## Decisiones de la v0.50.4

- **D18. Solo guarda copias, y solo de las VMs de su nodo.** Para discos de VMs ya está LVM-thin. Sus copias se restauran y se convierten en imagen en ese nodo, como las de la carpeta local.
- **D19. Es una fila más de `backup_stores`,** con el nodo y el UUID del sistema de ficheros (migración 0057): se monta por el UUID, porque `/dev/sdb` puede cambiar de nombre. Si el disco no está, el almacén falla y no se escribe en la carpeta vacía de debajo.
- **D20. ext4 en el disco entero, sin particiones:** ya está en todos los nodos.
- **D21. Quitarlo no borra nada,** y avisa de que desde la web no se puede volver a usar ese disco: para eso está desactivarlo.

Campos del mapeo dejados fuera de la v0.50.4:

- Elegir el sistema de ficheros (ext4 o xfs): para copias da lo mismo.
- Volver a añadir un disco que ya tiene copias: se monta a mano.

Campos del mapeo dejados fuera de la v0.50.0:

- Elegir qué guarda cada almacén: cada tipo guarda siempre lo mismo.
- Límite de ancho de banda y opciones de reserva previa: no hacen falta para lo que Nidal guarda.
- Retención por almacén: cada tarea de copias tiene la suya, y va con la v0.51.
- Más tipos (SMB, iSCSI, ZFS, BTRFS): con NFS, S3 y LVM-thin se cubre lo normal sin más dependencias. Ceph y RBD, fuera por ligereza.
- Importar desde otro hipervisor por la red: ya se importan sus discos subiéndolos.

## Pruebas

v0.50.0: en un navegador, con un pool de LVM-thin de verdad, un almacén montado con su espacio y uno que no se puede montar: los datos, el motivo del fallo, añadir, quitar y el móvil. Con dos nodos, el reparto de copias, un nodo que falla y un NFS que no contesta, con el nodo de pruebas. Sin probar: un NAS real que deja de contestar.

v0.50.1: en un navegador, desactivar, activar y editar un NFS y un S3. Con dos nodos y NFS de verdad (en la CI), desactivarlo con el servidor sin contestar y activarlo con otra ruta.

v0.50.2: en un navegador, con una VM, una copia y un historial de un mes sembrado en la base: la ficha de la carpeta, de un pool, de un NFS que falla y de uno que no existe, el árbol y el móvil.

v0.50.3: en un navegador, con dos discos virtuales, uno vacío y otro con ext4: solo el vacío lo ofrece, un nombre no válido, crear el pool y abrir su ficha; por la API, los que no están vacíos o no existen. Con LVM de verdad (también en la CI): un disco con datos y uno donde no cabe se quedan como estaban. Sin probar: un disco físico.

v0.50.4: en un navegador, con un disco virtual: crearlo, una copia de una VM, comprobarla, restaurarla, desactivar, activar y quitar. Con dos nodos de pruebas, que el otro ni lo monta ni guarda copias en él. Con discos en ficheros (también en la CI), el formato y el montaje, y que sin el disco no se monta nada. Sin probar: un disco físico.
