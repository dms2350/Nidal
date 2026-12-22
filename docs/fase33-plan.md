# Nidal: plan de la v0.33 (copias incrementales)

> Fecha: 2026-12-22. Punto de partida: v0.32.0 (`43e2350`).
> Objetivo: que una tarea programada pueda guardar solo lo que cambió desde su copia anterior. Hasta ahora cada copia lee y guarda todos los discos enteros.

## Decisiones

- **D1. Opción de cada tarea programada (`incremental`), apagada por defecto.** Las copias a mano siguen siendo completas y no se mezclan con las de las tareas.
- **D2. QEMU apunta los bloques que cambian (mapa de bits por disco y por tarea) solo en memoria.** Al apagar la VM se pierde, y la copia siguiente es completa. A cambio, el mapa nunca puede quedar anticuado por algo que se haga con la VM apagada (restaurar, volver a una instantánea, mover discos).
- **D3. El nombre del mapa lleva el de la copia de la que parte.** Si no hay mapa para esa copia, o falta su fichero, ese disco se copia entero.
- **D4. El mapa nuevo empieza en la misma transacción que la copia, y el viejo se quita cuando la nueva está publicada.** Si la copia falla, la siguiente sigue partiendo de la última buena.
- **D5. Cada copia incremental es un qcow2 apoyado en el de la anterior**, con ruta relativa: están siempre en el mismo almacén. Restaurar, crear una VM nueva y convertir en imagen no cambian.
- **D6. Una copia de la que parten otras no se borra** (409 a mano; la retención la deja hasta que sobren las que dependen de ella). Una cadena no pasa de `keep_last` copias ni de 30; después se hace una completa. Así una tarea guarda como mucho el doble de copias, menos una.
- **D7. Orden nueva entre nodos** (`BackupIncremental`): un nodo sin actualizar la rechaza. Las tareas sin la opción siguen como antes.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: mapas de bits, copia apoyada en la anterior | real del agente |
| S2 | Control: cadena, retención y borrado | API |
| S3 | Web: casilla en la tarea y marca en la lista | check, vitest |
| S4 | Cierre: README, sitio, openapi, versión 0.33.0 | CI e ISO en verde |
