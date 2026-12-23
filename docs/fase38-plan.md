# Nidal: plan de la v0.38 (avisos de los nodos)

> Fecha: 2026-12-22. Punto de partida: v0.37.0 (`338b1b5`).
> Objetivo: enterarse sin mirar la web de que un nodo no responde o de que su watchdog no se puede usar. El webhook solo avisa de las tareas fallidas.

## Decisiones

- **D1. El mismo webhook** (`NIDAL_NOTIFY_WEBHOOK`) y el mismo formato: `event`, `node_id`, `node` (nombre) y `text`. Sin configuración nueva.
- **D2. `node_down` a los 60 s de silencio**, el plazo del autocerco, y no al primer fallo: reiniciar o actualizar el agente tarda menos.
- **D3. `watchdog_failed`** en cuanto el nodo lo dice. El latido, que ya llama a cada nodo cada 10 s, le pide también sus datos, solo si hay webhook.
- **D4. Una vez por problema**, y otra al arreglarse (`node_up`, `watchdog_ok`). Lo ya avisado vive en memoria: si el control se reinicia, vuelve a avisar de lo que siga mal.
- **D5. Sin cambios en el agente, el protocolo ni la base de datos.** Un agente anterior a la v0.37 no dice cómo está su watchdog: de él solo se avisa si no responde.

Fuera de la v0.38: correo, reintentos del envío, avisos de espacio en disco, que alguien avise de la caída del control.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Control: `alert` en el latido | unidad, e2e multinodo (`watchdog_failed`) |
| S2 | Cierre: README, versión 0.38.0 | CI e ISO en verde |
