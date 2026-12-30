# Nidal: plan de la v0.55 (cortafuegos y opciones)

> Fecha: 2026-12-29. Punto de partida: v0.54.2.
> Objetivo: no repetir las mismas reglas en cada VM, y una página con las opciones generales.

## Partes

- **v0.55.0. Cortafuegos:** grupos de reglas, listas de direcciones, servicios corrientes, y desactivar o duplicar una regla.
- **v0.55.1. Opciones:** los ajustes generales que tengan sentido en Nidal.

## Decisiones de la v0.55.0

- **D1. El control despliega grupos y listas en reglas sueltas,** una por dirección. El agente y su protocolo no cambian, y un nodo sin actualizar aplica lo mismo.
- **D2. Una sola cosa para «alias» y «conjunto de IPs»:** una lista con nombre, de 1 a 100 direcciones. En una regla se escribe `@nombre`.
- **D3. Los grupos van detrás de las reglas propias,** en orden alfabético en la web: así una regla de la VM es una excepción.
- **D4. Lo que se usa no se borra** (409). Una copia restaurada puede citar algo ya borrado; entonces se bloquea en vez de abrir: sin el grupo no pasa lo que las reglas de la VM no permitan, y sin la lista una regla de permitir no permite nada y una de bloquear bloquea a todos.
- **D5. Los servicios son un atajo de la web:** añaden las reglas ya escritas, que se pueden cambiar.
- **D6. El nombre no se cambia:** es lo que citan las reglas.

Campos del mapeo dejados fuera de la v0.55.0:

- Rechazar (además de bloquear), sentido «forward», interfaz, puerto de origen, tipo de ICMP y los 51 protocolos: no hacen falta para el uso normal.
- Excepciones dentro de una lista: una regla de bloqueo delante hace lo mismo.
- Insertar un grupo en medio de las reglas, y cambiar la política por defecto.
- Registro de paquetes y su límite: habría que decidir dónde se guarda y cuánto.

## Decisiones de la v0.55.1

- **D7. Tres opciones:** el aviso al entrar, el principio de la MAC de las tarjetas nuevas y el color de las etiquetas. Van en un JSON en `projects`.
- **D8. El aviso se lee sin entrar** (`GET /api/login-notice`) y se enseña como texto, sin interpretar nada. No hay que aceptarlo.
- **D9. El color del texto de una etiqueta lo elige la web,** negro o blanco, el que más contrasta.

Campos del mapeo dejados fuera de la v0.55.1:

- Límites de velocidad de copias, migraciones y movimientos: tocan el agente y su protocolo; van aparte.
- Proxy HTTP: las descargas lo evitan a propósito, para que no sirvan de salto a la red interna. Hay que decidirlo antes.
- Red de migración, y tareas a la vez: sin uso claro con pocos nodos.
- Remitente del correo: va en cada destino de «Avisos». Teclado y visor de consola: la consola usa el del navegador.
- Quién puede poner qué etiquetas, y su orden. Rango de números de VM: aquí son nombres.

## Pruebas

v0.55.0: el despliegue en orden, y que lo que falta no abre nada; cambiar una lista se nota en las VMs que la usan; lo que se usa no se borra; sin permisos no se ve. En un navegador: crear listas y grupos, añadir servicios, duplicar y desactivar reglas, y usar un grupo en una VM. El filtrado de verdad lo cubre la prueba del agente en la CI, que no cambia.

v0.55.1: valores malos rechazados, la MAC nueva lleva el prefijo, el aviso se lee sin entrar y las opciones no, y solo las cambia quien tiene `Sys.Modify`. En un navegador: guardar, ver los colores en la lista, la ficha y el buscador, y el aviso con HTML dentro, que sale como texto.
