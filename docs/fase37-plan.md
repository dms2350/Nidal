# Nidal: plan de la v0.37 (el cerco, a la vista y sin volver a empezar)

> Fecha: 2026-12-22. Punto de partida: v0.36.0 (`e9c6a7d`).
> Objetivo: cerrar los dos cabos sueltos del cerco. Si el agente se reinicia estando aislado, su cuenta de 60 s empieza de cero y puede pasar de los 120 s del control. Y si el watchdog no se puede usar, solo lo dice el registro del nodo.

## Decisiones

- **D1. La hora del último contacto sobrevive al agente.** Se guarda en `contact`, en el directorio de ejecución, en segundos desde el arranque del host (`/proc/uptime`): cambiar la hora del sistema no la altera, y reiniciar el host la descarta.
- **D2. Margen al volver.** Con menos de 60 s de silencio, el agente deja al menos 15 s al latido del control (cada 10 s, hasta 5 de espera) antes de cercar: como mucho, a los 75 s del último contacto. Así un watchdog sin renovar sigue venciendo antes de los 120 s. Con 60 s o más, cerca al arrancar.
- **D3. El margen no se guarda.** El fichero solo cambia con un contacto de verdad: reiniciarse muchas veces no alarga la cuenta.
- **D4. `watchdog` en los datos del nodo:** `off` (sin configurar), `idle` (listo, sin VMs HA encendidas), `armed` (contando) o `failed` (no existe o no se puede usar). `null` en el nodo del control, que no se cerca, y en un agente anterior.
- **D5. Se ve en la ficha del nodo**, que ya le pregunta sus datos, y no en la lista, que no llama a los nodos.
- **D6. `idle` no garantiza que el dispositivo sirva:** solo se comprueba que existe, porque abrirlo lo pone a contar.

Fuera de la v0.37: aviso por webhook si el watchdog falla, cerco por IPMI.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: `contact`, estado del watchdog en `HostInfo` | unidad, prueba real con `softdog`, e2e multinodo |
| S2 | Web: estado en la ficha del nodo | `npm run check`, vitest |
| S3 | Cierre: README, sitio, versión 0.37.0 | CI e ISO en verde |
