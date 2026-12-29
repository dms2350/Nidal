# Nidal: plan de la v0.52 (avisos)

> Fecha: 2026-12-29. Punto de partida: v0.51.2.
> Objetivo: decidir desde la web a quién avisa Nidal y de qué, sin entrar en el servidor.

## Partes

- **v0.52.0. Destinos:** varios webhooks y servidores Gotify, con su botón de prueba.
- **v0.52.1. Reglas:** qué avisos recibe cada destino.
- **v0.52.2. Correo** por SMTP.
- **v0.52.3. Acceso SSH del nodo:** llaves y contraseña de root, desde la web.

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

## Decisiones de la v0.52.1

- **D6. Las reglas son casillas en cada destino,** no una lista aparte: con cuatro temas se dice lo mismo sin tener que casar reglas y destinos.
- **D7. Un destino sin temas no se guarda:** para eso está desactivarlo.
- **D8. «Probar» no mira los temas,** solo si el destino funciona.

Campos del mapeo dejados fuera de la v0.52.1:

- Condiciones por equipo, por tarea, por gravedad, por horario y con expresiones regulares.
- Avisar también cuando una copia sale bien: Nidal solo avisa de problemas y de que se han arreglado.

## Decisiones de la v0.52.2

- **D9. Con la biblioteca `lettre`,** no a mano: el correo necesita TLS, autenticación y cabeceras bien codificadas.
- **D10. Con usuario hace falta cifrado,** y con STARTTLS no se envía si el servidor no lo admite. Sin usuario se puede enviar sin cifrar, a un servidor de la red local.
- **D11. La contraseña guardada no va a otro servidor:** al cambiar de servidor o de puerto hay que escribirla otra vez.
- **D12. El certificado se comprueba** con las autoridades del equipo. Uno propio se añade a Debian con `update-ca-certificates`.

Campos del mapeo dejados fuera de la v0.52.2:

- Destinatarios elegidos entre los usuarios de Nidal: no tienen dirección de correo.
- Autor: se escribe en el remitente, «Nidal <nidal@ejemplo.com>».

## Decisiones de la v0.52.3

- **D13. La llave se crea en el control y en memoria.** Al nodo solo va la pública, y ni la privada ni la frase tocan el disco, un registro o los argumentos de un proceso. Por eso no se usa `ssh-keygen`, sino la biblioteca `ssh-key`.
- **D14. La llave de Nidal se reconoce por su comentario.** Crear otra quita la anterior; las demás líneas de `authorized_keys` no se tocan.
- **D15. La contraseña va en `/etc/ssh/sshd_config.d/05-nidal-root.conf`,** que manda sobre el fichero de la ISO y solo afecta a root. Antes de recargar se comprueba con `sshd -T` que la configuración es válida y hace lo pedido; si no, se vuelve a la de antes.
- **D16. Solo administradores** (`User.Modify`, que ningún rol propio puede tener): entrar como root da más que cualquier rol.
- **D17. Cada cambio queda en «Tareas»,** con quién lo hizo. El panel «Eventos» es solo de VMs.
- **D18. Actualizar no cambia nada:** sin tocarlo, la contraseña sigue desactivada.

Fuera de la v0.52.3: otros usuarios que no sean root, cambiar la contraseña de root y el puerto de SSH.

## Pruebas

v0.52.0: que cada aviso llega a todos los destinos activos y a ninguno desactivado, que las claves no salen por la API, los permisos, y cambiar un destino sin mandar su clave. En un navegador: crear uno de cada tipo contra un servidor de pruebas, probarlos, editar, desactivar y quitar.

v0.52.1: el tema de cada aviso, que un destino solo recibe los suyos y que uno anterior los recibe todos. En un navegador: elegir temas, verlos en la tabla y al editar.

v0.52.2: el mensaje que llega a un servidor de mentira, los datos no válidos, que se ve lo que responde el servidor y que la contraseña ni sale ni va a otro servidor. En un navegador, contra un servidor con certificado propio: STARTTLS, TLS, contraseña equivocada y certificado de otro nombre.

v0.52.3: que solo cambia la llave pedida, los permisos del fichero, que solo entra un administrador y que ni la privada ni la frase llegan al nodo o a la base de datos. En un equipo instalado con la ISO, desde un navegador y con `ssh` de verdad: contraseña apagada, encendida y apagada; crear dos llaves; añadir y quitar otra. Lo mismo por la API en `tests/iso-install.sh`.
