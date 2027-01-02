# Nidal: plan de la v0.69 (los mensajes del servidor, en inglés)

> Fecha: 2027-01-01. Punto de partida: v0.68.1. Sale en la v0.69.0, de una vez.
> Objetivo: con la web o la terminal en inglés, nada de lo que dice Nidal sale en español.

## Inventario

Unos 970 mensajes distintos en los crates: 380 del agente, 480 de la API, 75 de la validación y 30 de la terminal, más 42 textos de la ayuda de `nidal`. Llegan al usuario como errores de la API y de sus campos, error y registro de las tareas, historial, eventos, problemas de un almacén, motivo de un cambio de red deshecho, descripción de los servicios, avisos y salida de la terminal.

**Fuera:** el diario del servicio, los comentarios, el instalador de la ISO, `nidal-server` en la terminal y lo que escriben apt, QEMU o LXC, que se enseña como viene.

## Decisiones

- **D1. Un catálogo español → inglés,** `web/src/lib/i18n/messages.json`. La clave es el mensaje tal como está en el código, con sus huecos (`la imagen {name} ya existe`). Quien enseña el mensaje busca de qué plantilla sale y la rellena en inglés. Un código estable por mensaje obligaba a tocar unos 900 sitios, la base de datos y el protocolo entre nodos, y no servía para las tareas ya guardadas.
- **D2. Se traduce al enseñar, no al guardar.** La base de datos, la API y lo que va entre nodos siguen en español: no cambia nada para quien usa la API, dos personas ven la misma tarea cada una en su idioma y las tareas y el historial de antes también salen en inglés.
- **D3. Dos traductores iguales:** `nidal_common::english` (terminal y avisos) y `messages.ts` (web), con los mismos casos de prueba, `messages.cases.json`. Gana la plantilla con más texto fijo. Lo que llena un hueco se traduce si también es un mensaje, y un error con sus causas (`a: b: c`), por partes.
- **D4. Lo que no está en el catálogo se queda en español,** nunca vacío: un nodo de otra versión o lo que escribe otro programa.
- **D5. Correo, webhook y Gotify** no tienen a nadie mirando: su idioma se elige en «Opciones» (`notice_lang`), uno para todo el centro de datos, y es español si no se cambia.
- **D6. La terminal** usa `LC_ALL`, `LC_MESSAGES` o `LANG`: inglés si empieza por `en`; si no, español, como hasta ahora. Su ayuda está en `crates/nidal-cli/src/help-en.json`.

## Pruebas

- `crates/nidal-common/tests/messages.rs` lee el código de los crates y falla si un mensaje no tiene su inglés, si sobra uno en el catálogo o si los huecos no coinciden. Reconoce los mensajes porque van a un error o porque están en español; no mira las pruebas, los atributos ni lo que va al diario.
- `messages.test.ts` rellena los huecos de cada mensaje y comprueba que sale el inglés suyo y no el de otro.
- La ayuda de la terminal, entera; los avisos, con un webhook de verdad.

**Límite:** un nombre puesto por el usuario que coincida entero con un mensaje (una carpeta llamada «la lista») saldría traducido dentro de otro.
