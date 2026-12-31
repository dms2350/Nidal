# Nidal: plan de la v0.66 (los datos de los contenedores)

> Fecha: 2026-12-31. Punto de partida: v0.65.0. Sale en la v0.66.0, de una vez, y los contenedores siguen «en pruebas».
> Objetivo: que lo guardado en un contenedor se pueda copiar, deshacer, clonar y mover como lo de una VM.

## Copias e instantáneas

- **D1. Las mismas que las de las VMs,** con el mismo código: `qemu-storage-daemon` entiende las órdenes de QEMU para copiar en caliente, llevar la cuenta de lo que cambia y hacer instantáneas. Así salen, sin apagar el contenedor, completas o incrementales, a mano o programadas, a la carpeta local, NFS, un disco o S3, con retención, comprobación y límite de velocidad.
- **D2. Lo que se copia es de un instante,** como tras un corte de luz: justo antes se manda al disco lo que está en memoria, y el sistema de ficheros se repasa al encender. No se congela el sistema de ficheros: si Nidal muriera con él congelado, el contenedor se quedaría parado.
- **D3. Sin memoria.** Una instantánea de un contenedor no guarda su RAM.
- **D4. Una copia sabe si es de un contenedor.** Restaurarla encima o como nuevo da siempre un contenedor, con su configuración de entonces; no se puede convertir en imagen de VM. Tampoco al revés.

## Clones y plantillas

- **D5. Clonar,** también en marcha, y **plantilla de la que salen clones enlazados,** como con las VMs. Un clon estrena su identificador de sistema (`machine-id`), su MAC y su IP; conserva las contraseñas y las claves del servidor SSH, como el de una VM.
- **D6. «Guardar como plantilla»** convierte el disco de un contenedor apagado en otra plantilla (`.ct`) del asistente. Lleva dentro todo lo que tenga, contraseñas incluidas: la web lo avisa.

## Más discos y carpetas

- **D7. Hasta tres discos más,** cada uno montado en la carpeta que se elija, con «solo lectura» y «entra en las copias». La carpeta y «solo lectura» van en las opciones del disco, que ya viajan en clones y copias. Se añaden, amplían y quitan con el contenedor apagado.
- **D8. Las carpetas compartidas del nodo** salen dentro en `/mnt/<nombre>`. El núcleo traduce los usuarios: lo que escribe el root del contenedor es del root del equipo, y no de un usuario sin nombre. Por eso, como en las VMs, solo las da quien puede cambiar el nodo.
- **D9. Mover a otro almacén,** con el contenedor apagado, como los discos de una VM.

## Fuera

- Añadir o ampliar discos en marcha, límites de lectura y escritura por disco, pasar un disco de un contenedor a otro, ACL y cuotas dentro del disco.
- Para la v0.67: otro nodo, réplica, alta disponibilidad, Docker, API y CLI al completo.
