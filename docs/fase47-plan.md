# Nidal: plan de la v0.47 (ficha de VM: Hardware)

> Fecha: 2026-12-24. Punto de partida: v0.46.3.
> Objetivo: ver y cambiar todo el hardware de una VM en un solo sitio, con las opciones de disco y de tarjeta que faltan.

## Partes

- **v0.47.0. Tabla única.** Una fila por pieza, con «Editar», «Añadir» y el cambio pendiente en su fila. Solo web.
- **v0.47.1. Opciones de tarjeta.** Desconectar, límite de velocidad y MAC.
- **v0.47.2. Opciones de disco.** Caché, *discard*, SSD, límites y excluir de la copia. Pendiente.
- **v0.47.3. Lo demás.** Pasar un disco a otra VM, tarjeta gráfica, balón, límite de CPU y USB. Pendiente.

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

## Fuera de la v0.47

- MTU y varias colas por tarjeta: la MTU es de la red, y una cola basta en un nodo pequeño.

- VLAN por tarjeta: en Nidal una VLAN es una red.
- Zócalos, NUMA, afinidad y las banderas de CPU sueltas: con el modelo de CPU basta en un nodo pequeño.
- Elegir el tipo de máquina, el controlador SCSI, puerto serie, audio y RNG: Nidal pone los suyos y no hace falta tocarlos.
- Cambiar de BIOS a UEFI: el sistema instalado dejaría de arrancar.
- PCI y virtiofs: con el PC de laboratorio.

## Pruebas

v0.47.1: `tests/e2e-fase1.sh` mide 20 MB en cada sentido con límite y sin él, y comprueba el cable y la MAC nueva; `lifecycle` del agente, y la ventana en un navegador. Sin probar: la migración en vivo con opciones y el límite con una VLAN.

v0.47.0: en un navegador de verdad, con una VM en marcha y parada: cambio pendiente y deshacerlo, RAM en caliente, añadir, agrandar y quitar un disco, añadir y quitar una tarjeta, TPM y modelo de CPU, y en una pantalla de móvil. Sin mirar: mover los discos a otro almacén y la IP fija en una red puente.
