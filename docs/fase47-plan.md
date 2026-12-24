# Nidal: plan de la v0.47 (ficha de VM: Hardware)

> Fecha: 2026-12-24. Punto de partida: v0.46.3.
> Objetivo: ver y cambiar todo el hardware de una VM en un solo sitio, con las opciones de disco y de tarjeta que faltan.

## Partes

- **v0.47.0. Tabla única.** Una fila por pieza, con «Editar», «Añadir» y el cambio pendiente en su fila. Solo web.
- **v0.47.1. Opciones de tarjeta.** Desconectar, límite de velocidad y MAC. Pendiente.
- **v0.47.2. Opciones de disco.** Caché, *discard*, SSD, límites y excluir de la copia. Pendiente.
- **v0.47.3. Lo demás.** Pasar un disco a otra VM, tarjeta gráfica, balón, límite de CPU y USB. Pendiente.

## Decisiones de la v0.47.0

- **D1. Una sola ventana** para editar y para añadir, con los campos de cada pieza. Los errores salen dentro de ella.
- **D2. El modelo de CPU, el TPM y Secure Boot pasan de Opciones a Hardware:** es lo que son.
- **D3. El valor de la fila es el que tiene la VM en marcha,** y al lado, el que tomará al reiniciar. «Deshacer» vuelve a guardar el de ahora.
- **D4. Lo que no se puede cambiar sale apagado, con el motivo.** Quien decide sigue siendo la API.
- **D5. Cambiar de red ya no pregunta dos veces:** la ventana avisa de que se pierde la conexión. Quitar un disco o una tarjeta sí se confirma.

## Fuera de la v0.47

- VLAN por tarjeta: en Nidal una VLAN es una red.
- Zócalos, NUMA, afinidad y las banderas de CPU sueltas: con el modelo de CPU basta en un nodo pequeño.
- Elegir el tipo de máquina, el controlador SCSI, puerto serie, audio y RNG: Nidal pone los suyos y no hace falta tocarlos.
- Cambiar de BIOS a UEFI: el sistema instalado dejaría de arrancar.
- PCI y virtiofs: con el PC de laboratorio.

## Pruebas

v0.47.0: en un navegador de verdad, con una VM en marcha y parada: cambio pendiente y deshacerlo, RAM en caliente, añadir, agrandar y quitar un disco, añadir y quitar una tarjeta, TPM y modelo de CPU, y en una pantalla de móvil. Sin mirar: mover los discos a otro almacén y la IP fija en una red puente.
