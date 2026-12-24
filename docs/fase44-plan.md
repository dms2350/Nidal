# Nidal: plan de la v0.44 (marco de la web y Resumen del centro de datos)

> Fecha: 2026-12-23. Punto de partida: v0.43.0 (`275cb37`).
> Objetivo: que el centro de datos se vea y se maneje como un conjunto de nodos, no como el nodo local.

## Partes

Es grande: se publica en varias versiones.

| Versión | Contenido |
|---|---|
| 0.44.0 | Resumen a todo el ancho: salud, suma de todos los nodos y tabla de nodos con su uso |
| 0.44.1 | Acciones en bloque y menú de botón derecho en el árbol |
| 0.44.2 | Vistas del árbol por carpeta y etiqueta, plegar y ordenar; buscador con resultados flotantes |
| 0.44.3 | Menú de usuario desplegable, ayuda por sección y panel inferior redimensionable con registro de eventos |

## Decisiones de la 0.44.0

- **D1. El colector de métricas mide todos los nodos**, cada 5 s y a la vez, con la llamada que ya existía (`host_sample`). Guarda solo el último uso de cada uno; el historial de 1 h y las gráficas siguen siendo del nodo local.
- **D2. `GET /api/nodes` lleva `usage`** (CPU, memoria, disco, carga, CPUs y tiempo encendido), `null` si el nodo no responde. La web hace la suma: no hay otra ruta.
- **D3. La CPU del conjunto pesa según las CPUs de cada nodo.** Un nodo sin datos no entra en la suma.
- **D4. Un agente anterior a la v0.44 no dice sus CPUs ni su tiempo encendido:** su memoria y su disco cuentan; su CPU, no, hasta que se actualice.
- **D5. Salud:** error si algún nodo no responde; aviso si a alguno le queda poco disco o memoria, o si hay VMs con error.
- **D6. Todo el ancho en paneles y tablas;** las páginas con formularios siguen con un ancho máximo.

## Decisiones de la 0.44.1

- **D7. Las acciones en bloque están en la lista de VMs** (con filtros de nombre, estado y etiqueta), no en una ventana aparte. Ninguna VM empieza marcada, solo cuentan las marcadas que están a la vista y cada botón dice cuántas son.
- **D8. Las lanza la web** con las rutas de siempre: tres a la vez, y las migraciones de una en una. Siguen al cambiar de página; cerrar o recargar la pestaña deja sin hacer las que falten, y el navegador avisa antes.
- **D9. Cortar la corriente a la que no se apague es una casilla sin marcar.**
- **D10. El menú del botón derecho no borra ni corta la corriente.** También se abre con el teclado (Mayús+F10).

Fuera de la 0.44.1: elegir el plazo de apagado (30 s fijos) y cuántas a la vez, filtrar por estado de HA, «Crear VM» en un nodo concreto desde su menú (irá con el asistente), Wake-on-LAN y terminal del nodo, y reiniciar o hibernar (irán con la ficha de la VM).

Fuera de la 0.44.0: sumar los almacenes NFS y los pools LVM-thin (irá con la página de almacenamiento), elegir el número de columnas, contar las plantillas aparte y las gráficas de los demás nodos (irán con la ficha del nodo).

## Decisiones de la 0.44.2

- **D11. El árbol tiene tres vistas** (nodo, tipo y etiqueta) y dos órdenes. Una VM con varias etiquetas sale en cada una. La vista, el orden y las ramas plegadas se guardan en el navegador.
- **D12. El buscador flotante usa los datos que el menú ya tiene cargados:** no hace peticiones al escribir. Enseña diez resultados y un enlace a todos.

Fuera de la 0.44.2: vista por pool (Nidal no tiene pools) y la barrita de uso de los almacenes en el árbol (la API no da su espacio; irá con la página de almacenamiento).

## Decisiones de la 0.44.3

- **D13. El registro de eventos sale del historial que ya se guardaba** de cada VM (`GET /api/events`, las 100 últimas de las VMs que cada uno puede ver). Al borrar una VM se borran las suyas.
- **D14. La ayuda va dentro de Nidal**, corta y en los dos idiomas: no hace falta Internet.
- **D15. El alto del panel, su pestaña y si está plegado se guardan en el navegador.**

Fuera de la 0.44.3: eventos que no son de una VM (inicios de sesión, nodos, almacenes), gravedad y servicio de cada evento, el nodo de cada tarea, y ajustes de la consola y del Resumen (la consola irá con la ficha de la VM).
