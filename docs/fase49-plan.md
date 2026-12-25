# Nidal: plan de la v0.49 (el nodo)

> Fecha: 2026-12-24. Punto de partida: v0.48.5.
> Objetivo: saber desde la web cómo está el equipo donde corren las VMs, y cuidarlo sin entrar por SSH.

## Partes

- **v0.49.0. Resumen del nodo:** % de CPU, espera de disco, carga, swap, tiempo encendido, modelo de CPU, modo de arranque y gráficas por periodo.
- **v0.49.1. Discos físicos con su salud.** Solo ver.
- **v0.49.2. Registro y servicios de Nidal.**
- **v0.49.3. Reiniciar y apagar el equipo,** escribiendo su nombre.
- **v0.49.4. DNS y zona horaria.**
- **v0.49.5. Actualizaciones de Debian.**

## Decisiones de la v0.49.0

- **D1. Cada nodo tiene sus gráficas,** no solo el del control: la última hora en memoria, y hasta un año en `node_metrics`, con los mismos tramos que las VMs.
- **D2. Un nodo que deja de responder conserva sus puntos:** al volver se ve el hueco, no una gráfica vacía.
- **D3. La red es la de las tarjetas físicas.** Los puentes y las tarjetas de las VMs contarían lo mismo dos veces.
- **D4. La espera de disco va junto a la CPU,** porque se mide igual: una CPU libre con mucha espera es un disco que no da más.
- **D5. La gráfica del centro de datos no cambia:** sigue en vivo y solo del nodo local.

Campos dejados fuera de la v0.49.0:

- KSM y ARC de ZFS: Nidal no usa ninguno de los dos.
- Presión de CPU, disco y memoria (PSI): la carga y la espera de disco ya dicen si falta algo.
- Lista de versiones de los paquetes: bastan Nidal, QEMU y el kernel.
- Estado de los repositorios: con las actualizaciones de Debian.

## Decisiones de la v0.49.1

- **D6. Página propia en el menú del nodo,** «Discos físicos». «Discos» sigue siendo la de los discos de las VMs.
- **D7. No se despierta un disco dormido** para mirarlo: ese no dice su salud hasta que se use.
- **D8. Un disco que no contesta en 10 segundos sale sin salud,** y no deja sin ver los demás.
- **D9. El desgaste es la vida gastada, en %.** Un NVMe la dice; en un SSD SATA se saca de los atributos cuyo valor es la vida que le queda, y si no tiene ninguno conocido, no sale.
- **D10. Nada se guarda:** se lee al abrir la página.

Campos dejados fuera de la v0.49.1:

- Inicializar con GPT y borrar un disco: van con crear un almacén en un disco vacío (v0.50).
- Listas de LVM, carpetas y ZFS: el uso de cada disco ya lo dice, y los almacenes tienen su versión (v0.50).
- Las «flags» de cada atributo S.M.A.R.T.: no ayudan a decidir nada.
- Avisar por webhook de un disco que falla: con las notificaciones (v0.52).
- Discos detrás de un RAID por hardware: cada controladora se pregunta de una forma.

## Decisiones de la v0.49.2

- **D11. Una página, «Sistema»,** con los servicios y el registro. Ahí irán también la hora, el DNS y reiniciar el equipo.
- **D12. Solo los servicios de Nidal.** Los de cada VM no salen: se manejan desde su ficha.
- **D13. Reiniciar espera a que no haya tareas,** en ningún nodo: una copia o una migración a medias se cortaría.
- **D14. El registro pide `Sys.Modify`,** no `Sys.Audit`: el de todo el equipo puede decir cosas que no son para quien solo mira. La contraseña inicial de `admin` se quita siempre.
- **D15. Nidal escribe en journald con su prioridad y sin colores.** Antes, todo entraba como información, y filtrar por avisos no habría dado nada.
- **D16. En directo es volver a preguntar cada 3 segundos,** sin otra conexión abierta.

Campos dejados fuera de la v0.49.2:

- Arrancar y parar servicios: parar Nidal dejaría la web sin forma de volver a arrancarlo.
- Los demás servicios del equipo (SSH, hora, red): su registro sí se ve, en «Todo el equipo».
- Buscar un texto: el navegador ya busca en las líneas que se ven.
- «Mostrar solo los instalados»: los que no están no salen.

## Decisiones de la v0.49.3

- **D17. Se escribe el nombre del equipo,** no el del nodo: el del control se llama siempre `local`. El servidor lo comprueba también, para que una orden por la API no caiga en otro nodo.
- **D18. Las VMs las apaga lo que ya había** (v0.48.3): aquí solo se pide a systemd que reinicie o apague.
- **D19. Se niega con tareas en marcha,** como reiniciar un servicio.

Campos dejados fuera de la v0.49.3:

- Encender un nodo por la red (Wake on LAN): hace falta guardar su MAC y otro nodo en la misma red.
- Acciones sobre todas las VMs del nodo: ya están en la lista de VMs, marcándolas.

## Decisiones de la v0.49.4

- **D20. El DNS se pone en `systemd-resolved`,** en un fichero propio, y no en la red del equipo: las tarjetas no se reconfiguran, y borrar el fichero devuelve los de la red.
- **D21. Los elegidos mandan sobre los de la red,** en vez de sumarse: es lo que espera quien los escribe.
- **D22. Las copias programadas leen la zona cada vez.** Sin eso, seguirían con la vieja hasta reiniciar Nidal.
- **D23. Las zonas válidas las dice el propio nodo,** no una lista de Nidal.
- **D24. La ISO dejaba `/etc` a nombre del usuario 1001,** el de la máquina que la construye, y por eso systemd no podía cambiar la zona. Se corrige en la ISO y, en los equipos ya instalados, al instalar el paquete.

Campos dejados fuera de la v0.49.4:

- Editar `/etc/hosts`: un error ahí puede dejar un nodo sin encontrar a los demás, y el DNS ya cubre los nombres.
- Elegir el servidor de hora: el de Debian sirve; solo se avisa si el reloj no está en hora.
- Red, certificado propio y opciones del nodo (espera al arrancar, encendido por la red, RAM objetivo): la red necesita el sí del usuario, y el certificado va con ACME (v0.57).

## Decisiones de la v0.49.5

- **D25. Todas o ninguna.** Elegir paquetes sueltos deja mezclas que Debian no prueba.
- **D26. Trae paquetes nuevos, pero no quita ninguno** (`apt-get upgrade --with-new-pkgs`): cada kernel es un paquete nuevo.
- **D27. apt corre en su propia unidad, `nidal-apt`:** sigue aunque Nidal se reinicie, y su salida queda en el registro.
- **D28. No se reinicia ni se apaga el equipo con apt a medias:** podría no volver a arrancar.
- **D29. No espera a las tareas de Nidal:** apt no corta las VMs ni las copias, y Debian ya instala por su cuenta casi todas, cada día.

Campos dejados fuera de la v0.49.5:

- Repositorios: cambiarlos puede dejar el equipo sin actualizaciones o con las de otra versión.
- Lista de cambios de cada paquete: hay que descargarla de Debian de una en una.
- Consola con la salida de apt: necesitaría un terminal de root; la salida está en el registro.
- Avisar de que hay actualizaciones: con las notificaciones (v0.52).

## Fuera, salvo que el usuario diga que sí

- Terminal de root en la web.
- Cambiar la red del equipo.

## Pruebas

v0.49.0: en un navegador, con el equipo real de desarrollo: los datos del equipo, las cuatro gráficas, los periodos y el móvil. El guardado por tramos de un segundo nodo, con el nodo de pruebas. Sin probar: un equipo con varios zócalos o arrancado con UEFI, un nodo remoto real y las gráficas con días de historial.

v0.49.1: en un navegador, con los discos del equipo de desarrollo y un `smartctl` de mentira que da los datos de un NVMe sano y de un SSD que falla; los nombres de los campos, comprobados en el código de smartmontools 7.4. Sin probar: discos reales con S.M.A.R.T., dormidos o por USB, y un nodo remoto real.

v0.49.2: en un navegador, con Nidal como servicio de systemd: los filtros, el directo, que la contraseña inicial no sale, y reiniciar Nidal desde su propia página, que espera a que vuelva. Que con una tarea en marcha se niega y que un auditor no ve el registro, con el nodo de pruebas. Sin probar: con VMs encendidas durante el reinicio desde la web (reiniciar el servicio ya se probó en la v0.48.3) y un nodo remoto real.

v0.49.3: en un navegador, con un `systemctl` de mentira que solo apunta la orden: que no deja confirmar sin el nombre exacto, que la API lo rechaza con otro nombre y que la orden llega. Que con una tarea en marcha se niega, y que un auditor no puede, con el nodo de pruebas. Sin probar: reiniciar un equipo de verdad desde la web (el apagado ordenado de sus VMs se probó en la v0.48.3) y un nodo remoto real.

v0.49.4: en un navegador, con un `timedatectl` y un `systemd-resolved` de mentira, para no cambiar los del equipo de desarrollo. Con los de verdad, en la prueba de la ISO: la zona y el DNS cambian, la red queda igual y se vuelve al DNS de la red. Que un auditor no puede y que no llega al nodo nada mal escrito, con el nodo de pruebas. Sin probar: un nodo remoto real.

v0.49.5: en un navegador, con un apt de mentira: la lista, buscar con un fallo, instalar, y que no deja lanzar dos a la vez. Con el apt de verdad, en la prueba de la ISO: buscar e instalar lo pendiente en un equipo recién instalado. Y en uno instalado con una ISO antigua: un kernel nuevo con su aviso de reinicio, que se niega a reiniciar mientras instala y que sin red sale el fallo. Sin probar: con VMs encendidas y un nodo remoto real.
