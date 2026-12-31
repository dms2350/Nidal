# Nidal: plan de la v0.67 (contenedores en varios equipos)

> Fecha: 2026-12-31. Punto de partida: v0.66.0. Sale en la v0.67.0, de una vez, y los contenedores siguen «en pruebas».
> Objetivo: que un contenedor pueda vivir en cualquier nodo, y volver solo si el suyo se cae.

- **D1. Mover es apagar, copiar y encender.** Un contenedor en marcha no se puede llevar a otro núcleo sin riesgo de romperlo. La web lo dice y pide confirmarlo; mientras dura la copia no responde. Si no se puede mover, vuelve a encenderse donde estaba. Con los discos en un almacén compartido no se copian.
- **D2. Réplica y alta disponibilidad, las de las VMs,** con el mismo código: el programa que sirve los discos lleva la cuenta de lo que cambia, así que cada réplica manda solo eso. Si el nodo pierde el contacto, apaga sus contenedores con alta disponibilidad antes de que otro los encienda.
- **D3. Reglas de afinidad, acciones en masa, métricas y avisos:** los contenedores cuentan como una VM más.
- **D4. Docker funciona dentro sin ninguna opción nueva,** solo con el anidamiento, que viene puesto: el filtro de LXC no corta `keyctl`. Probado con Docker 26 en Debian 13: discos por capas (`overlay2`), límite de memoria y puertos.
- **D5. La CLI** gana `nidal ct create`, `templates` y `download`; `nidal vm` sirve para los dos, y gana `snapshot`, `backup`, `clone` y `migrate --online`.

## Pruebas

En dos máquinas virtuales unidas por una red propia: mover en los dos sentidos con dos discos, crear y copiar en el nodo remoto, réplica entera e incremental, corte de luz de un nodo y corte solo de su red. **Sin probar entre equipos reales.**

## Fuera

- Migrar en marcha, y dar los discos de un contenedor a otro.
- PCI, USB y dispositivos del equipo, contenedores con privilegios e imágenes OCI.
