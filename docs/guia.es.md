# Guía de instalación y primeros pasos

*[Read in English](guide.en.md)*

De un equipo vacío a una VM en marcha y con copia. Al final está lo que [no se ha probado](#qué-no-está-probado): léelo antes de confiarle algo importante. Nidal es experimental.

## 1. Lo que hace falta

- Un equipo x86_64 de 64 bits con virtualización (casi todos desde 2010) y un disco de 16 GB o más, que **se borra entero**.
- 4 GB de RAM como mínimo. Cada VM usa la suya: con 16 GB caben varias.
- Cable de red. El instalador no configura wifi.
- Un USB de 2 GB o más, y monitor y teclado solo para instalar.

## 2. Preparar la BIOS

Al encender, entra en la BIOS o UEFI (suele ser Supr, F2 o F10) y activa la virtualización:

| Procesador | Cómo se llama | Dónde suele estar |
|---|---|---|
| AMD | SVM Mode | Avanzado, configuración de la CPU, u «OC» |
| Intel | Intel Virtualization Technology o VT-x | Avanzado, configuración de la CPU |

Sin ella Nidal se instala, pero no enciende ninguna VM y lo avisa en el resumen. El IOMMU (AMD-Vi o VT-d) solo sirve para dar tarjetas PCI a una VM, que Nidal todavía no hace: no lo necesitas.

## 3. Instalar

1. Descarga la ISO y `SHA256SUMS` de la [última versión](https://github.com/dms2350/Nidal/releases/latest), y comprueba que llegó bien: `sha256sum -c SHA256SUMS --ignore-missing`. En Windows, `Get-FileHash` y compara a ojo.
2. Grábala en el USB con balenaEtcher, con Rufus en **modo DD**, o con `dd`.
3. Arranca desde el USB y contesta: teclado, disco, red, nombre, zona horaria y contraseña. Con DHCP vale para empezar; para un servidor es mejor una IP fija, que también se puede poner después en «Red del equipo».
4. Confirma escribiendo el nombre del disco. Al terminar, quita el USB y reinicia.
5. La pantalla enseña la dirección: `https://<ip>:8443`. Ábrela desde otro equipo. El navegador avisa porque el certificado lo firma tu propio Nidal: acepta la excepción. Entra como `admin` con la contraseña que pusiste.

¿Ya tienes un Debian 13 o un Ubuntu 24.04? Instala el `.deb`: está en el [README](../README.es.md#instalar-en-un-debian-13--ubuntu-2404-existente).

## 4. La primera VM

La forma rápida es una imagen «cloud», un Linux ya instalado:

1. En «Imágenes», «Descargar con un clic», pulsa «Debian 13» o un Ubuntu. Nidal baja la última versión de su web oficial y comprueba que llega entera.
2. ¿Otra distribución? Pega su dirección en «Descargar por URL», o sube su fichero en «Importar un disco».
3. «Crear VM»: elige esa imagen. El siguiente paso enseña lo que tiene libre el equipo y propone un tamaño.
4. En «Acceso», pega tu clave pública SSH. Si no tienes ninguna, `ssh-keygen -t ed25519` la crea; la pública es el fichero que acaba en `.pub`. **Sin clave no podrás entrar** en una imagen cloud: no trae contraseña.
5. Crea la VM. En menos de un minuto su ficha enseña la orden para entrar, `ssh nidal@<ip>`, con un botón para copiarla.

Cada VM lleva un número delante del nombre, como 100 (web). Sirve para buscarla y para nombrarla en la CLI.

Con la red `default`, la VM sale a internet pero solo se llega a ella desde el propio nodo. Para verla desde tu red como un equipo más, elige la red `lan` al crearla.

Para instalar desde una ISO (Windows, por ejemplo), súbela en «Imágenes» y elígela en «Crear VM». Windows necesita además la ISO `virtio-win` como segundo CD si quieres sus controladores rápidos.

### Un contenedor en vez de una VM (en pruebas)

Para un servicio Linux que no necesita un equipo entero, un contenedor gasta mucho menos. Aísla menos que una VM, porque comparte el núcleo del equipo: para lo que no sea de fiar, usa una VM.

1. Pulsa «Crear contenedor» y baja una plantilla ahí mismo; Alpine tarda unos segundos.
2. Ponle una contraseña de root, o tu clave SSH: con la clave se instala el servidor SSH en el primer arranque.
3. Elige CPU, RAM, disco y red. Entras por la pestaña «Consola», o con `ssh root@IP` si pusiste la clave.

Sus copias de seguridad, instantáneas y clones son como los de una VM (apartado 5), y en «Hardware» se le añaden más discos y carpetas del equipo. Dentro puedes usar Docker sin tocar nada.

## 5. Copias de seguridad

1. En la ficha de la VM, haz una copia. No hace falta apagarla.
2. En «Copias», crea una tarea programada: qué días, a qué hora y cuántas guardar.
3. **Una copia en el mismo disco no salva de un disco roto.** Añade en «Almacenes» un NFS, un S3 u otro disco, y elígelo en la tarea.
4. Prueba a restaurar antes de necesitarlo: en «Copias», «Como VM nueva» no toca la original.

## 6. Actualizar

«Acerca de» avisa cuando hay una versión nueva y la instala con un botón. Las VMs siguen encendidas; la web se corta unos segundos. Antes de cambiar la base de datos se guarda una copia en `/var/lib/nidal/backups`. Las actualizaciones de Debian están en la ficha del nodo. Con varios nodos, actualízalos todos.

## 7. Entrar sin el aviso del navegador (opcional)

Hace falta un nombre propio: uno gratuito de DuckDNS o un dominio en Cloudflare.

1. Apunta el nombre a la IP de este equipo en tu red, en la web de DuckDNS o de Cloudflare (sin su proxy, la nube gris). Algunos routers no dejan que un nombre de internet lleve a una IP de casa («DNS rebinding»): hay que permitirlo para ese nombre.
2. En «Certificado», «Certificado automático», pon el dominio, el proveedor, su clave y un correo. Empieza con el entorno de pruebas.
3. «Ver las condiciones», léelas, acéptalas y guarda.
4. «Pedir el certificado». Tarda alrededor de un minuto; los pasos están en «Tareas».
5. Si ha ido bien, cambia a «Let's Encrypt», acepta otra vez las condiciones, guarda y vuelve a pedirlo. Entra por `https://tu-nombre:8443`.

Se renueva solo. El nombre queda en registros públicos de certificados, aunque a la web solo se llegue desde tu casa.

## 8. Problemas frecuentes

| Qué pasa | Qué hacer |
|---|---|
| «Este equipo no puede encender VMs: falta /dev/kvm» | Activa SVM o VT-x en la BIOS (paso 2). Si Nidal está dentro de otra VM, activa la virtualización anidada |
| Se desactivó sola | La pila de la placa puede estar gastada: si el reloj también se atrasa, cámbiala |
| Cambié la IP del equipo y no vuelvo a entrar | Espera un minuto: sin confirmar, vuelve solo a la de antes. Si ya la confirmaste, en la pantalla del equipo, como root: `nidal-server --recover-network` |
| La web no abre | Comprueba el `https://` y el puerto 8443. En el nodo: `systemctl status nidal-server` y `journalctl -u nidal-server -n 50` |
| «No queda memoria en el nodo» | Apaga otra VM o baja la RAM de esta. Nidal reserva algo para el equipo |
| No entro por SSH en la VM | Usa el usuario `nidal` y la clave que pegaste. En la red `default`, entra desde el nodo |
| La VM no tiene IP en la red `lan` | La da tu router. Dentro de Hyper-V o VirtualBox hay que permitir otras MAC: está en el [README](../README.es.md#instalar-desde-la-iso) |
| Olvidé la contraseña y soy el único administrador | Todavía no hay forma de cambiarla sin entrar. Ten un segundo administrador |
| Un contenedor da errores de disco (Input/output error) | El disco del nodo se llenó. Haz sitio, y apágalo y enciéndelo: sus datos siguen ahí |
| Perdí el teléfono del doble factor | Usa una clave de recuperación o, en el nodo, `nidal-server --remove-2fa <usuario>` |

## Qué no está probado

- Los contenedores en un equipo real: una primera prueba con la v0.67.0; sus arreglos, los de la v0.67.1, solo en máquinas virtuales con Debian 13.
- Cambiar la red o el cortafuegos de un equipo real: solo en máquinas virtuales instaladas con la ISO.
- Encender un equipo real por la red, y quitar un almacén de un disco físico: solo con discos de prueba.
- Los certificados automáticos con Let's Encrypt, DuckDNS y Cloudflare de verdad: solo con unos simulados.
- Instalar en un equipo real se ha hecho una vez, en un Ryzen 5 con arranque BIOS. Con UEFI, solo en máquinas virtuales.
- Varios servidores reales a la vez: la réplica, la migración en vivo y la alta disponibilidad se prueban con dos nodos en un mismo equipo o en máquinas virtuales.
- Instalar un Windows completo, y las carpetas compartidas en Windows.
- Cientos de VMs encendidas a la vez. Con 500 apagadas, la web y la API responden bien.
