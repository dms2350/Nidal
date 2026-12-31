# Nidal: plan de la v0.63 (el nodo completo)

> Fecha: 2026-12-31. Punto de partida: v0.62.0. Sale en la v0.63.0, de una vez.
> Objetivo: que cada nodo tenga su menú y sus páginas, que las imágenes cloud sean fáciles y que cada VM tenga un número corto.

## Partes

1. Menú del nodo en árbol, con «Sistema» y «Discos» partidos en apartados.
2. Notas, fichero hosts, espera al arrancar, encender otro nodo por la red, servicios del sistema, cambios de un paquete, presión y filtros de las tareas.
3. LVM-thin y carpetas con su uso, y quitar lo que creó Nidal.
4. Imágenes cloud: por URL, con un clic, y cómo se entra en la VM.
5. Número corto de cada VM.

## Decisiones

- **D1. Un grupo del menú es también una página,** con un botón aparte para desplegarlo. Las direcciones de antes siguen valiendo: `/system` son los servicios y `/disks` los discos físicos; lo demás de «Sistema» va en `/system/dns`, `/system/hosts`, `/system/ssh`, `/system/options` y `/system/log`.
- **D2. El número lo da la base de datos** en la misma transacción que crea la VM, con un índice único: dos altas a la vez no pueden recibir el mismo. En `projects.last_number` queda el más alto usado, así el de una VM borrada no se propone, pero se puede pedir. Las VMs que ya había lo reciben por orden de creación. El id interno, las carpetas, las unidades y las direcciones de la web siguen con el UUID.
- **D3. La API, la CLI y el buscador admiten el número** donde admitían el nombre: un nombre nunca empieza por una cifra. Una copia guarda el número que tenía su VM. Un clon o una copia restaurada como VM nueva lleva uno nuevo. Esto anula lo que decía el plan de la v0.55 de que las VMs solo llevan nombre.
- **D4. Un disco se descarga por URL como una ISO,** con las mismas protecciones, y luego pasa por la misma comprobación y conversión que uno subido. Lo decide el nombre: si acaba en `.iso` es una ISO. Se rechazan los ficheros comprimidos y las páginas web, que `qemu-img` tomaría por un disco en crudo.
- **D5. La lista de un clic apunta a «la última versión»** de Ubuntu LTS y Debian estable, y la suma se lee del fichero oficial al descargar. Si cambian la imagen entre una cosa y otra, se intenta una vez más. Ubuntu publica SHA-256; Debian, solo SHA-512, que se comprueba igual.
- **D6. El fichero hosts se comprueba en el nodo:** cada línea, y que sigan `127.0.0.1 localhost` y el nombre del equipo. Si alguien lo cambió mientras se editaba, no se pisa.
- **D7. Servicios del sistema: una lista corta y fija** de los que Nidal necesita. Se pueden parar la hora, cron, SMART y rpcbind; el DNS, solo reiniciar. Nunca Nidal, el SSH, la red ni la base de systemd.
- **D8. El paquete de encendido lo mandan los demás nodos** a todas sus redes. La MAC se guarda en el control: con el equipo apagado no se le puede preguntar.
- **D9. Quitar un almacén: solo si está vacío, y escribiendo su nombre.** El nodo lo vuelve a comprobar, y que el almacén ocupe un disco entero, como los hace Nidal. Su disco queda vacío.
- **D10. La presión** es la media de 10 segundos que da Linux (PSI). Solo se ve en el Resumen, sin historial.

## Fuera

- Del mapeo: terminal web, ZFS, Ceph, OVS, LVM sin thin, repositorios, suscripción, reparto de RAM (ballooning) por nodo y KSM.
- Borrar un disco con datos para usarlo: hay que preguntarlo antes.
- La red y el cortafuegos del equipo: v0.64.
- Cambiar el número de una VM que ya existe, y elegir el de un clon o de una copia restaurada: se puede pedir solo al crear.
- Columnas ocultas en las tablas del nodo.
- Activar el encendido por la red en la tarjeta: se hace en la BIOS y, según la tarjeta, en Linux.

## Pruebas

De Rust: los números (dos a la vez, repetidos, borrados, al actualizar), las descargas con sus sumas, el fichero hosts, los servicios, los filtros de las tareas y los permisos de cada ruta. Con discos de prueba y LVM de verdad: quitar un almacén vacío y negarse con uno lleno. En un navegador, en español e inglés, escritorio y móvil: el menú, cada página nueva, el asistente y las imágenes.

**Sin probar:** encender por la red un equipo de verdad, y quitar un almacén de un disco físico.
