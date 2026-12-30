# Nidal: plan de la v0.54 (permisos)

> Fecha: 2026-12-29. Punto de partida: v0.53.1.
> Objetivo: gestionar quién entra y qué puede hacer, una cosa por página, y proteger la entrada con un segundo factor.

## Partes

- **v0.54.0. Páginas y usuarios:** usuarios, grupos, roles y roles asignados, cada uno en su página; datos de cada usuario, activarlo o desactivarlo, y su último día.
- **v0.54.1. Tokens de API y permisos reales:** página de tokens con caducidad y comentario, y qué puede hacer de verdad un usuario, sumando lo suyo y lo de sus grupos.
- **v0.54.2. Doble factor:** códigos de un solo uso (TOTP) y claves de recuperación.

## Decisiones de la v0.54.0

- **D1. Desactivado y caducado son lo mismo para el servidor:** ni entra, ni valen sus sesiones, ni sus tokens. Se mira en cada petición, y el inicio de sesión contesta lo mismo que con un usuario que no existe.
- **D2. Siempre queda un administrador activo que no caduca.** Se comprueba al cambiar o borrar un usuario y al quitar un rol, en la misma transacción. Nadie se desactiva ni se pone caducidad a sí mismo.
- **D3. Un solo nombre,** no nombre y apellidos por separado.
- **D4. Los roles asignados salen de la misma pieza** que la pestaña «Permisos» de una VM, sin limitarla a una.

Campos del mapeo dejados fuera de la v0.54.0:

- Dominio de cada usuario (LDAP, OpenID) y pools: hay que preguntar antes.
- Permisos sobre un nodo, una red o un almacén concretos, y no propagarlos: los roles son para todo o para una VM.
- Comentario de cada grupo.
- Claves de llaves físicas: van con el doble factor, si se hacen.

## Decisiones de la v0.54.1

- **D5. Un token puede lo mismo que su usuario.** Cada uno ve, cambia y revoca los suyos; con `User.Modify`, los de todos, y se pueden crear para otro.
- **D6. Un token que caduca no alarga su acceso:** no crea ni cambia tokens, ni cambia la contraseña de su usuario. El de un administrador sí puede gestionar a los demás usuarios.
- **D7. Revocar no borra la fila,** pero la página solo enseña los que no están revocados.
- **D8. Los permisos reales salen del mismo cálculo** que usa el servidor en cada petición, y cada uno puede ver los propios.

Campos del mapeo dejados fuera de la v0.54.1:

- Separación de privilegios (un token con menos permisos que su usuario): para eso se crea un usuario con los roles justos y un token suyo.
- Ver los permisos de un token: son los de su usuario.

## Decisiones de la v0.54.2

- **D9. El código se pide después de comprobar la contraseña,** en la misma petición de entrada: si falta o no vale, 400 en el campo `code`. Con una contraseña mala no se dice si hay doble factor.
- **D10. Topes:** un código vale una vez, con un margen de 30 segundos a cada lado por los relojes. Tras 5 fallos seguidos, un intento cada 5 minutos. Las claves de recuperación (80 bits) no se bloquean: así nadie que sepa la contraseña deja fuera al dueño.
- **D11. La clave se guarda en claro** en la base de datos, que solo lee root: hace falta para calcular los códigos. De las claves de recuperación solo se guarda el hash.
- **D12. Activarlo, quitarlo y pedir claves nuevas exigen la contraseña;** a otro usuario se lo quita un administrador. En el equipo, `nidal-server --remove-2fa <usuario>`.
- **D13. Los tokens de API no lo piden:** son para programas.
- **D14. Dependencias nuevas:** `qrcodegen` (el QR, sin dependencias propias); `hmac`, `sha1` y `data-encoding` ya estaban en el árbol.

Campos del mapeo dejados fuera de la v0.54.2:

- Varios códigos por usuario, con descripción: uno, y las claves de recuperación.
- Llaves físicas (WebAuthn) y Yubico OTP: con el nombre o la IP que cambia de un equipo a otro, una llave registrada deja de valer.
- Obligar a todos a tenerlo.

## Pruebas

v0.54.0: un usuario desactivado o caducado no entra ni con su token; un administrador que caduca no puede desactivar, borrar ni quitar el rol al único que no; el último día entra entero. En un navegador, con el servidor de verdad: crear, editar y desactivar usuarios, grupos, roles y roles asignados.

v0.54.1: un token caducado o revocado no entra; uno que caduca no puede crear ni cambiar tokens ni la contraseña; nadie ve ni toca los de otro sin `User.Modify`. En un navegador: crear, cambiar y revocar tokens, usarlos con `curl`, ver los permisos de un usuario, y la página de un usuario sin permisos.

v0.54.2: los vectores del RFC 6238; sin código, con uno repetido o tras 5 fallos no se entra, y una clave de recuperación vale una vez. En un navegador y con la CLI: activarlo, entrar con código y con clave, renovar las claves, quitárselo a otro y quitarlo en el equipo. Sin probar: leer el QR con un teléfono de verdad.
