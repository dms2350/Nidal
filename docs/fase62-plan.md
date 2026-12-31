# Nidal: plan de la v0.62 (certificados automáticos)

> Fecha: 2026-12-31. Punto de partida: v0.61.0. Sale en la v0.62.0, de una vez.
> Objetivo: que el navegador entre sin avisos con un certificado que Nidal pide y renueva solo (ACME, RFC 8555).

## Cómo queda

- En «Certificado»: correo, autoridad (Let's Encrypt o su entorno de pruebas), dominio, proveedor de DNS (DuckDNS o Cloudflare) y su clave. Se guarda, y luego un botón lo pide.
- Pedirlo es una tarea más: se ve en «Tareas» con sus pasos y quién la lanzó, y si falla sale por «Avisos» como cualquier otra.
- Lo ve quien tiene `Sys.Audit` y lo cambia quien tiene `Sys.Modify`.

## Decisiones

- **D1. Solo por DNS (DNS-01).** No hay que abrir ningún puerto. Por HTTP haría falta el 80 abierto a internet.
- **D2. El cliente ACME es `instant-acme`**, del autor de rustls: firma, números de un solo uso y pedidos. Sale a internet con el mismo `reqwest` que el resto, y por el proxy de salida si lo hay.
- **D3. Un nombre por certificado.** DuckDNS guarda un solo TXT por dominio, así que un comodín junto al nombre no se podría comprobar.
- **D4. Las condiciones las acepta el usuario.** La dirección del texto la da la propia autoridad, y Nidal la pide al ir a rellenar el formulario. La casilla sale sin marcar. Se guarda qué texto se aceptó y cuándo. Con otro correo u otra autoridad la cuenta es otra y hay que aceptar de nuevo.
- **D5. El certificado va por el mismo camino que `PUT /api/certificate`:** se comprueba (la clave es la suya, no ha caducado, vale para el dominio) y solo entonces sustituye al anterior, desde la siguiente conexión. Si algo falla, sigue el que había. No toca los certificados entre nodos.
- **D6. Se renueva cuando queda un tercio de su vida** (la mitad si dura menos de 10 días), como recomienda Let's Encrypt.
- **D7. Si falla, se reintenta** al cabo de 1, 2, 4, 8 y 16 horas, y después una vez al día, el máximo que recomiendan. Si la autoridad dice «vuelve más tarde», se espera lo que diga, también con el botón. El fallo se apunta antes de empezar: si Nidal se reinicia a medias, cuenta como uno y no puede entrar en bucle.
- **D8. No se vuelve a pedir uno que aún sirve:** Let's Encrypt da cinco iguales por semana.
- **D9. Poner uno a mano o quitarlo apaga la renovación.** Si no, Nidal lo volvería a cambiar. La cuenta y la clave se quedan hasta que se borran con su botón.
- **D10. Las claves** (la de la cuenta y la del proveedor) se guardan en la base de datos, como las demás, y no salen por la API, el historial ni los registros. DuckDNS la lleva en la dirección de cada petición: los errores salen sin ella. Al cambiar de proveedor hay que escribirla otra vez.
- **D11. En Cloudflare, un token limitado** a editar el DNS de esa zona (`DNS Write`); la clave global no vale. Los TXT llevan el comentario «Nidal ACME», y Nidal solo borra los suyos, también los que dejara un corte.
- **D12. Espera antes de avisar a la autoridad:** 30 segundos, y se puede cambiar. Preguntar a un DNS público si ya se ve daría el dominio a un tercero y no garantiza lo que ve la autoridad.

## Fuera

- HTTP-01, más proveedores, varios nombres o comodines, y varias cuentas.
- ARI (la autoridad propone cuándo renovar): no hace falta con un solo certificado.
- Actualizar la IP en DuckDNS o en Cloudflare: el dominio lo apunta el usuario.
- Revocar: se puede hacer desde la autoridad.

## Pruebas

Con una autoridad y unos DNS simulados: pedir, renovar, un DNS que rechaza la clave, una comprobación que falla, el límite alcanzado, un corte a medias, y que las claves no salen. En un navegador, con el servidor de verdad y todo lo de internet simulado detrás de un proxy.

**Sin probar:** Let's Encrypt, DuckDNS y Cloudflare de verdad. Hacen falta un dominio y una cuenta, y eso es cosa del usuario.
