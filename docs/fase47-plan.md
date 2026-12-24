# Nidal: plan de la v0.47 (ficha de VM: Hardware)

> Fecha: 2026-12-24. Punto de partida: v0.46.3.
> Objetivo: ver y cambiar todo el hardware de una VM en un solo sitio, con las opciones de disco y de tarjeta que faltan.

## Partes

- **v0.47.0. Tabla única.** Una fila por pieza, con «Editar», «Añadir» y el cambio pendiente en su fila. Solo web.
- **v0.47.1. Opciones de tarjeta.** Desconectar, límite de velocidad y MAC.
- **v0.47.2. Opciones de disco.** Caché, *discard*, SSD, límites y excluir de la copia.
- **v0.47.3. Límite de CPU, tarjeta gráfica y balón.**
- **v0.47.4. Pasar un disco a otra VM.**
- **v0.47.5. USB.** Pendiente.

## Decisiones de la v0.47.0

- **D1. Una sola ventana** para editar y para añadir, con los campos de cada pieza. Los errores salen dentro de ella.
- **D2. El modelo de CPU, el TPM y Secure Boot pasan de Opciones a Hardware:** es lo que son.
- **D3. El valor de la fila es el que tiene la VM en marcha,** y al lado, el que tomará al reiniciar. «Deshacer» vuelve a guardar el de ahora.
- **D4. Lo que no se puede cambiar sale apagado, con el motivo.** Quien decide sigue siendo la API.
- **D5. Cambiar de red ya no pregunta dos veces:** la ventana avisa de que se pierde la conexión. Quitar un disco o una tarjeta sí se confirma.

## Decisiones de la v0.47.1

- **D6. El cable y el límite cambian en marcha; la MAC, solo con la VM apagada.** Se cambian al editar una tarjeta, no al añadirla.
- **D7. El límite va en Mbit/s, de 1 a 100000, y es el mismo en cada sentido.** Lo que entra en la VM hace cola en su tap (`tbf`). Lo que sale da un rodeo por una interfaz `ifb` con la misma cola: descartando lo que se pasa (`police`), de 40 Mbit/s quedaban 7.
- **D8. Todo o nada:** si el nodo rechaza el cambio, vuelve lo que había. La orden es nueva, así que un nodo anterior la rechaza en vez de ignorarla. Si se le migra una VM que ya tiene opciones, no las aplica.
- **D9. Clonar y restaurar una copia como VM nueva conservan el cable y el límite,** no la MAC.
- **D10. Si una IP cambia de MAC, `dnsmasq` se reinicia:** con SIGHUP no olvida la concesión de la MAC anterior.

## Decisiones de la v0.47.2

- **D11. Las opciones de un disco van juntas en una columna JSON** (`volumes.options`), y la API las reemplaza todas a la vez. Lo que falte, por defecto: una VM que no las toca arranca igual que antes.
- **D12. Cuatro límites:** MB/s (de un millón de bytes) y operaciones por segundo, al leer y al escribir. Cambian en marcha. Sin ráfagas.
- **D13. Caché, espacio libre y SSD, solo con la VM apagada.** No hay modo «inseguro»: ignora lo que el invitado pide guardar y un corte de luz lo pierde.
- **D14. SSD, solo con SATA:** QEMU no lo ofrece en un disco virtio.
- **D15. Un disco excluido no entra en las copias, pero sí en las instantáneas.** El del sistema va siempre.

## Decisiones de la v0.47.3

- **D16. El límite de CPU va en % de un núcleo, de 10 a 6400,** y es el `CPUQuota` de la unidad de la VM: cuenta también sus discos y su red. Cambia en marcha y dura lo que la unidad; al arrancar se pone el guardado.
- **D17. Tres gráficas:** estándar, VirtIO y ninguna. Sin gráfica queda un puerto PCIe vacío en su sitio: si no, las tarjetas de red cambiarían de dirección y, en el invitado, de nombre.
- **D18. El balón solo devuelve la memoria libre** (`free-page-reporting`). No hay memoria mínima ni reparto entre VMs: Nidal reserva toda la RAM de cada VM, así que nunca tiene que quitársela. Va el último en el bus, para no mover nada.
- **D19. No se eligen al crear la VM,** sino después, en Hardware.

## Decisiones de la v0.47.4

- **D20. El disco cambia de carpeta, no se copia:** las dos VMs, paradas y en el mismo nodo y almacén. Para otro almacén u otro nodo, primero se mueve la VM.
- **D21. Va al primer hueco libre** y con sus opciones; el modo SSD se pierde si la otra VM no usa SATA.
- **D22. Un volumen fino cambia también de nombre,** porque el nombre dice de qué VM es y se borra con ella. El enlace nuevo se crea antes de cambiarlo: se corte donde se corte, uno de los dos lleva a los datos.
- **D23. Un clon enlazado no da discos:** pueden apoyarse en los de su plantilla, que solo se protege mientras el clon existe.

## Fuera de la v0.47

- Elegir el hueco al pasar un disco, y pasar el del sistema.

- Memoria mínima, prioridad de memoria y de CPU, y KSM: con la RAM reservada entera no hacen falta en un nodo pequeño.
- Las demás tarjetas gráficas, la memoria de vídeo y el portapapeles: la estándar llega a 2560×1600, y para pegar texto está «Escribir un texto» de la consola.

- Disco de solo lectura, elegir la E/S asíncrona y quitar el hilo de E/S: Nidal pone lo que mejor va.
- Excluir un disco de la réplica: Nidal aún no tiene réplica.

- MTU y varias colas por tarjeta: la MTU es de la red, y una cola basta en un nodo pequeño.

- VLAN por tarjeta: en Nidal una VLAN es una red.
- Zócalos, NUMA, afinidad y las banderas de CPU sueltas: con el modelo de CPU basta en un nodo pequeño.
- Elegir el tipo de máquina, el controlador SCSI, puerto serie, audio y RNG: Nidal pone los suyos y no hace falta tocarlos.
- Cambiar de BIOS a UEFI: el sistema instalado dejaría de arrancar.
- PCI y virtiofs: con el PC de laboratorio.

## Pruebas

v0.47.4: con LVM real (`thin_pool_disks` del agente), los datos siguen al borrar la VM que dio el disco y no sobran volúmenes; con ficheros, prueba unitaria; y la ventana en un navegador, arrancando después la VM que lo recibe. Sin probar: con un NFS de verdad.

v0.47.3: con QEMU real (`lifecycle` del agente), el límite al arrancar, en marcha y tras reiniciar; 150 MB que el invitado suelta y el nodo recupera; migrar e hibernar sin gráfica y con balón; y las tres filas en un navegador, con la VM en marcha y parada. Encontrado de paso, y anterior a esta versión: apagar a la fuerza una VM UEFI en el primer segundo de su primer arranque estropea sus variables UEFI, y ya no arranca. Sin probar: medir el límite con carga y un Windows con la gráfica VirtIO.

v0.47.2: con QEMU real (`iso_vm_and_hot_cdrom_change` del agente), las opciones al arrancar y los límites en marcha; las copias sin un disco, con el nodo de pruebas; y la ventana en un navegador. Sin probar: medir los límites con carga y un Windows con SSD.

v0.47.1: `tests/e2e-fase1.sh` mide 20 MB en cada sentido con límite y sin él, y comprueba el cable y la MAC nueva; `lifecycle` del agente, y la ventana en un navegador. Sin probar: la migración en vivo con opciones y el límite con una VLAN.

v0.47.0: en un navegador de verdad, con una VM en marcha y parada: cambio pendiente y deshacerlo, RAM en caliente, añadir, agrandar y quitar un disco, añadir y quitar una tarjeta, TPM y modelo de CPU, y en una pantalla de móvil. Sin mirar: mover los discos a otro almacén y la IP fija en una red puente.
