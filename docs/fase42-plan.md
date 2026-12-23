# Nidal: plan de la v0.42 (copias en S3)

> Fecha: 2026-12-23. Punto de partida: v0.41.0 (`da7ef81`).
> Objetivo: que un almacén de copias pueda ser un bucket S3 (de cualquier proveedor compatible, o uno propio), para tener las copias fuera del sitio sin montar un NFS.

## Decisiones

- **D1. La copia se hace entera en el disco del nodo y después se sube**; para restaurar, comprobar o sacar una imagen, se baja. QEMU y `qemu-img` necesitan ficheros en los que escribir a saltos, y montar el bucket como carpeta escondería los fallos de subida. Todo pasa por una carpeta temporal (`backups/.s3.part-*`) que se borra al acabar, así que el nodo necesita sitio para una copia.
- **D2. De las transferencias se encarga `rclone`** (dependencia nueva del paquete): subidas por partes, reintentos y comprobación de lo transferido. Las claves van en variables de entorno, nunca en los argumentos.
- **D3. Las copias incrementales funcionan sin bajar la anterior.** Al nodo le basta un qcow2 vacío con su nombre y su tamaño, que vive en el directorio de ejecución de la VM: dura lo mismo que el mapa de bits de QEMU. Si la subida falla, la copia siguiente es completa.
- **D4. Las claves se guardan en la base de datos del control** (0600) y viajan a los demás nodos por el canal cifrado de siempre; ellos solo las tienen en memoria. La API nunca devuelve la secreta. Se pueden cambiar sin quitar el almacén.
- **D5. Al añadir un almacén o cambiar sus claves se prueba a escribir y borrar un objeto.** Unas claves malas se ven ahí, no la noche de la primera copia.
- **D6. Lo que se baja no es de fiar:** el agente corre como root, así que solo acepta qcow2 cuya base sea otra copia del mismo almacén, nunca otro fichero del nodo.
- **D7. Solo copias.** Los discos de una VM no pueden ir a un almacén S3.
- **D8. Orden nueva entre nodos** (`SetS3Store`): un nodo sin actualizar la rechaza y las copias de sus VMs a ese almacén fallan con «no está montado».

Fuera de la v0.42: cifrar las copias antes de subirlas, límite de ancho de banda, soltar la VM durante la subida (sigue ocupada, como con un NFS), limpiar las subidas por partes que deje a medias un corte (el bucket suele tener una regla para eso).

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: `s3.rs`, copia, restauración, comprobación y borrado | real, con `rclone serve s3` |
| S2 | Control: migración 0042, alta, cambio de claves, reparto a los nodos | API con `FakeNode` |
| S3 | Web, e2e multinodo, dependencia, README, versión 0.42.0 | CI e ISO en verde |
