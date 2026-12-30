# Nidal: plan de la v0.57 (métricas fuera y certificados)

> Fecha: 2026-12-29. Punto de partida: v0.56.2.
> Objetivo: llevar el uso de nodos y VMs a otro programa, y que el navegador se fíe del certificado sin instalar nada.

## Partes

- **v0.57.0. Servidores de métricas:** InfluxDB y Graphite.
- **v0.57.1. Certificado propio.**
- **ACME,** para pedirlo y renovarlo solo: pendiente de decidir cómo (ver abajo).

## Decisiones de la v0.57.0

- **D1. Dos tipos:** InfluxDB por su API de escritura v2, que aceptan también la 3 y otros programas, y Graphite en texto por TCP.
- **D2. Un envío cada 10 segundos con el último punto de cada cosa,** si es reciente: una VM apagada o un nodo que no responde no mandan nada.
- **D3. Sin cola.** Lo que no llega mientras el servidor está caído se pierde; Nidal conserva su propio historial.
- **D4. La clave no sale nunca de la API,** no se manda a otra dirección (al cambiarla hay que volver a darla) ni sigue redirecciones.
- **D5. El fallo del último envío se ve en la página,** y al registro solo va cuando cambia.

Campos del mapeo dejados fuera de la v0.57.0:

- OpenTelemetry: InfluxDB cubre lo mismo con cualquier recolector, y su formato es mucho mayor.
- UDP (Graphite e InfluxDB 1), MTU, tamaño de lote y plazos: no hacen falta con tan pocas medidas.
- No comprobar el certificado del servidor: con un InfluxDB sin certificado bueno, HTTP dentro de la red.
- Uso de los almacenes: solo el disco de datos de cada nodo.

## Decisiones de la v0.57.1

- **D6. Dos certificados a la vez.** El propio sale solo al entrar por uno de sus nombres; por la IP u otro nombre, el de Nidal. Así no se rompe lo que se fía de su CA: la CLI y los equipos que se unen.
- **D7. Vale desde la siguiente conexión,** sin reiniciar. Certificado y clave van en un solo fichero, `tls/custom.pem`, que solo lee root.
- **D8. Se comprueba antes de guardarlo:** que la clave sea la suya, que lleve algún nombre y que no haya caducado. Si el fichero se estropea, el servidor arranca con el de Nidal.
- **D9. Solo lo cambia un administrador:** con él se puede escuchar a quien entra.

Pendiente de decidir, ACME. La autoridad tiene que comprobar que el nombre es de quien lo pide, y hay dos maneras: por HTTP, con el puerto 80 abierto a Internet, que casi nadie quiere en un equipo de casa; o por DNS, con una clave del proveedor del dominio y un conector para cada proveedor. Hay que elegir proveedores, y aceptar las condiciones de la autoridad es cosa de cada usuario. Mientras, cualquier programa de ACME puede dejar el certificado con `PUT /api/certificate` y un token.

## Pruebas

v0.57.0: nombres raros que no rompen el formato, datos no válidos, la clave que se conserva y no se manda a otra dirección, y el fallo que se ve y se borra. En un navegador, con un InfluxDB y un Graphite de mentira y una VM en marcha: lo que llega, cada cuánto, y una clave mala. Sin probar: un InfluxDB o un Graphite de verdad.

v0.57.1: clave que no es la suya, certificado caducado o sin nombres, rechazados; el fichero estropeado no impide arrancar; un comodín cubre un solo nivel. En un navegador, con `openssl` y `curl`: qué certificado sale por el nombre nuevo, por otro y por la IP, antes, con él puesto y al quitarlo. Sin probar: uno de una autoridad de verdad.
