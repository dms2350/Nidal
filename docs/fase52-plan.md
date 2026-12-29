# Nidal: plan de la v0.52 (avisos)

> Fecha: 2026-12-29. Punto de partida: v0.51.2.
> Objetivo: decidir desde la web a quién avisa Nidal y de qué, sin entrar en el servidor.

## Partes

- **v0.52.0. Destinos:** varios webhooks y servidores Gotify, con su botón de prueba.
- **v0.52.1. Reglas:** qué avisos recibe cada destino.
- **v0.52.2. Correo** por SMTP.

## Decisiones de la v0.52.0

- **D1. `NIDAL_NOTIFY_WEBHOOK` sigue valiendo.** Sale en la lista como un destino más, que se puede probar pero no cambiar: su sitio es la configuración del servidor.
- **D2. Las claves no salen de la API.** De un webhook solo se enseña el servidor, porque el resto de la URL suele llevar la clave; de Gotify, la dirección pero no la clave. Al editar, lo que se deja en blanco no cambia.
- **D3. El tipo de un destino no se cambia,** para que la clave de uno no acabe en otro servicio.
- **D4. Los avisos los manda solo el nodo de control,** y un fallo no se reintenta: queda en el registro. Para saber si un destino funciona está «Probar».
- **D5. Un webhook puede apuntar a la red local.** Es lo normal en casa, y solo los pone quien puede cambiar la configuración (Sys.Modify).

Campos del mapeo dejados fuera de la v0.52.0:

- Método, cabeceras y cuerpo propios en un webhook: siempre POST en JSON. La clave va en la URL.
- Sendmail: pide un servidor de correo en el equipo.
- Restaurar los destinos de fábrica: no hay ninguno.

## Pruebas

v0.52.0: que cada aviso llega a todos los destinos activos y a ninguno desactivado, que las claves no salen por la API, los permisos, y cambiar un destino sin mandar su clave. En un navegador: crear uno de cada tipo contra un servidor de pruebas, probarlos, editar, desactivar y quitar.
