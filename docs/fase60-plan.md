# Nidal: plan de la v0.60 (límites de velocidad, proxy de salida y Crear VM según los recursos)

> Fecha: 2026-12-30. Punto de partida: v0.59.0. Estado: programada. Las tres partes salen en la v0.60.0.
> Objetivo: que una copia o una migración no se coman el disco y la red del nodo, y que Nidal funcione donde solo se sale a internet por un proxy.

## 1. Límites de velocidad

- En «Opciones», en MiB por segundo: uno general y uno para cada cosa: copias, restauraciones, migraciones y mover discos. Vacío en uno de estos, vale el general; 0, sin límite. Sin nada puesto, como hasta ahora.
- Por tarea: cada tarea programada de copias y cada réplica puede llevar el suyo. Vacío, el del centro de datos; 0, sin límite.
- Es por tarea, no por nodo: dos copias a la vez van cada una a su límite. Con varios discos, se reparte entre los que se copian a la vez.

| Qué | Cómo se frena |
|---|---|
| Copia con la VM encendida | `speed` del trabajo de QEMU y, al comprimir, `qemu-img convert -r` |
| Copia con la VM apagada y restaurar | `qemu-img convert -r` |
| Subir y bajar de S3 | `rclone --bwlimit` |
| Migración en frío y réplicas | el control lee del origen al ritmo del límite |
| Migración en vivo | `max-bandwidth` de QEMU, que se pone siempre: sin límite, los 128 MiB/s de siempre |
| Mover discos | `qemu-img convert -r`; entre carpetas, una copia propia en lugar de `cp` |

- Lo que se mide son los datos del disco, sin comprimir: el fichero de una copia crece más despacio.
- El límite viaja con cada orden al nodo. Un nodo anterior a la v0.60 no lo conoce y va sin límite: hay que actualizarlos todos.
- Una migración en vivo con un límite más bajo que lo que la VM escribe en su memoria no acaba nunca. El plazo de una hora se alarga con el límite, y la ayuda lo dice.
- Preparar los ficheros antes de mandarlos (aplanar un disco, comparar una réplica) es trabajo del disco del nodo y no se frena.

- **Decidido al medirlo:** la copia de una VM encendida tardaba 129 s en vez de 20, porque QEMU descuenta del límite los huecos vacíos del disco. Ahora la primera pasada copia solo lo que la VM ha escrito, apoyado en su imagen base (como los clones), también sin límite; el resultado, aplanado, es el mismo.
- Mandar una VM apagada tarda más que su límite: antes hay que aplanar el disco.

## 2. Proxy de salida

- Uno para todo el centro de datos: dirección (`http://servidor:puerto`), usuario y contraseña opcionales. Apagado por defecto. Lo ve quien tiene `Sys.Audit` y lo cambia quien tiene `Sys.Modify`.
- La contraseña se guarda como las claves de los servidores de métricas: en la base de datos, y no vuelve a salir por la API ni en los registros. Al cambiar de dirección o de usuario hay que escribirla otra vez.
- **Por él van:** las descargas de imágenes, mirar si hay versión nueva, actualizar Nidal, las actualizaciones de Debian que lanza Nidal, los avisos por webhook y Gotify, InfluxDB y S3.
- **No van:** el tráfico entre nodos, NFS, el correo y Graphite (no son HTTP). En lo que configura el administrador (avisos, métricas y S3), un destino de la red local va directo.
- **La protección de las descargas se mantiene.** Si el proxy resolviera los nombres, uno que apunte a la red interna serviría para entrar en ella. Por eso el nodo resuelve el nombre, exige que todas sus direcciones sean públicas y pide al proxy un túnel (`CONNECT`) a esa IP, nunca al nombre. El certificado se comprueba con el nombre. Cada redirección pasa por lo mismo.
- Lo que cuesta: el nodo tiene que poder resolver nombres de internet, y el proxy tiene que admitir `CONNECT` a una IP. Muchos solo lo admiten al puerto 443: una descarga por `http://` puede fallar. El error dice qué pasó.
- El control da el proxy a cada nodo en cada vuelta, como las claves de S3.
- apt lo recibe en un fichero que solo lee root (`apt-proxy.conf`), con `APT_CONFIG`: la contraseña no sale en la unidad de systemd. Lo que diga `/etc/apt` manda sobre él.

## 3. Crear VM según los recursos

- `GET /api/capacity` da, por nodo que responde, zócalos, CPU, RAM total y libre, la que se puede dar a una VM (el cálculo que se hace al encender) y el disco local libre, y cuál se elegiría solo para esa imagen y ese almacén. Pide `Sys.Audit`; sin él, el asistente funciona sin esos datos.
- Tamaños: en Linux, 1 vCPU, 1 GB y 10 GB; 2, 4 y 20; 4, 8 y 40. En Windows, 2, 4 y 64; 4, 8 y 100; 6, 16 y 200. Solo se ofrecen los que caben. Se propone el mediano si se lleva como mucho la cuarta parte de la RAM libre; si no, el pequeño.
- Pasarse solo avisa: el servidor deja crear la VM con más vCPU que CPU tiene el nodo (hasta 64) y con un disco mayor que lo libre, que crece poco a poco. Sin RAM no la enciende, y eso ya lo impedía.
- La RAM se pide y se enseña en GB, con decimales, y la unidad es la misma para el disco: 1 GB son 1024 MB. La API y la CLI siguen en MiB.
- Fuera: elegir zócalos y núcleos dentro de la VM.

## Pruebas

- Una copia, una restauración, un movimiento y una migración reales, con tiempos medidos con y sin límite.
- Descargas por un proxy de verdad en la prueba: por `CONNECT` a la IP, y negadas las privadas, también tras una redirección, sin que el proxy llegue a recibir nada.
- La contraseña no sale en la API, y sin `Sys.Modify` no se cambia.

Medido el 2026-12-30 en WSL, a 32 MiB/s (`tests/e2e-multinodo.sh`, paso 3a): copia apagada de 960 MiB, 30,7 s; restaurar, 29,6 s; migrar, 55,1 s; en caliente, 1370 MiB en 50,7 s. Los 960 MiB son 30 s al límite. rclone, 40 MB a 8 MiB/s: 5,1 s. La migración en vivo se mide con un QEMU que manda su memoria a 64 MiB/s. Descarga de una ISO por HTTPS a través de un proxy con contraseña: el proxy solo vio la IP.

Sin probar: migración en vivo entre dos equipos de verdad con límite, S3 e InfluxDB por un proxy, y un proxy de empresa (squid o similar).

## Fuera

- Límite al clonar y por almacén: están en el mapeo, no en el encargo.
- Proxy con TLS hasta el propio proxy, SOCKS y uno distinto por nodo.
