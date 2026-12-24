# Nidal: plan de la v0.45 (asistente de Crear VM)

> Fecha: 2026-12-23. Punto de partida: v0.44.3.
> Objetivo: que una VM quede como se quiere al crearla, sin pasar después por su ficha, y que lo menos común no estorbe.

## Decisiones

- **D1. El sistema que se va a instalar pone el hardware.** Al elegir una ISO se adivina por su nombre y se puede cambiar: Linux, Windows 11 o Server 2025, Windows anterior u otro. Windows lleva disco SATA y tarjeta e1000, que su instalador reconoce sin drivers, y la ISO virtio-win en el segundo CD si está subida. Windows 11 lleva además UEFI, Secure Boot y TPM.
- **D2. El alta acepta discos de datos, tarjetas, etiquetas, orden de arranque y HA** en la misma petición. Si algo falla no queda nada a medias, como hasta ahora.
- **D3. `start: false` crea la VM sin encenderla.** Por defecto se enciende, como siempre.
- **D4. HA solo con los discos en un almacén compartido**, igual que en la ficha.
- **D5. «Opciones avanzadas» esconde** firmware, Secure Boot, TPM, tipo de disco y de tarjeta, modelo de CPU y orden de arranque. Si el servidor rechaza uno de esos campos, se abre sola.
- **D6. Se conserva lo que ya tenía:** imágenes cloud, claves SSH, IP fija y agente automático.

## Fuera de la v0.45

- Importar un disco desde el asistente: ya se hace en Imágenes, y la VM se crea desde la imagen importada.
- Caché, límites de disco, SSD y solo lectura; MAC, MTU y límite de velocidad de las tarjetas: irán con la pestaña Hardware de la ficha.
- Balón de memoria, NUMA, sockets, flags de CPU, tarjeta gráfica y tipo de máquina: Nidal no los tiene.
- Identificador numérico y pools: no existen en Nidal.

## Pruebas

API con `FakeNode`, validación, lógica de la web, y un alta real en `tests/e2e-fase2.sh` (paso 6b). Instalar un Windows 11 de verdad queda pendiente del PC de laboratorio.
