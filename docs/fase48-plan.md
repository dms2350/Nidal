# Nidal: plan de la v0.48 (ficha de VM: Opciones y resto)

> Fecha: 2026-12-24. Punto de partida: v0.47.5.
> Objetivo: poder cambiar después de crear la VM lo que hoy solo se elige al crearla, y completar las demás pestañas de su ficha.

## Partes

- **v0.48.0. Nombre, reloj en hora local y orden de arranque.**
- **v0.48.1. Usuario y claves de cloud-init después de crear.**
- **v0.48.2. Espera entre VMs y plazo de apagado.**
- **v0.48.3. Apagado ordenado con el nodo.** Hasta la v0.48.2, al apagar el nodo systemd terminaba QEMU y para la VM era un corte de corriente.
- **v0.48.4. Instantáneas con RAM** y editar su descripción.
- **v0.48.5. Historial con filtros, duración y detalle, y permisos en la ficha.**

## Decisiones de la v0.48.0

- **D1. El nombre cambia en cualquier estado de la VM,** porque solo es de Nidal: discos, tarjetas y unidad se llaman por su id. En la red interna cambia también el nombre que da el DNS. El del sistema instalado no se toca.
- **D2. El reloj en hora local es una casilla,** no un tipo de sistema guardado: el asistente la marca al elegir Windows.
- **D3. El orden de arranque es la lista entera de dispositivos,** sin casillas para apagar uno: los que no están en ella también se prueban, detrás. Uno que se quita deja su sitio vacío, sin mover a los demás.
- **D4. Reloj y orden, solo con la VM apagada:** QEMU los lee al arrancar.

## Decisiones de la v0.48.1

- **D5. Va en su propia ruta,** `GET` y `PUT /api/instances/{id}/cloud-init`: así las claves no viajan en cada lista de VMs. El agente rehace `seed.iso`, también en marcha, y el invitado lo lee al arrancar.
- **D6. El identificador de cloud-init no cambia.** Cambiarlo repetiría el primer arranque entero: claves nuevas del servidor SSH (el cliente avisaría de un posible ataque) y otro `machine-id`. En su lugar, un `bootcmd` aplica la lista solo cuando no es la última que aplicó; por eso no vuelve a poner una clave que alguien quitó dentro de la VM.
- **D7. Solo añade.** No borra el usuario anterior ni las claves que ya tenía la VM, porque Nidal no sabe cuáles puso él; la web lo dice.
- **D8. Siempre queda al menos una clave,** y una VM sin cloud-init (ISO, o disco importado sin claves) no se puede pasar a tenerlo: puede que su sistema no lo traiga.

Campos dejados fuera:

- Contraseña: habría que guardarla, y con claves SSH no hace falta. Se pone dentro de la VM.
- Dominio y servidores DNS: los da la red.
- Instalar el agente después: el Resumen ya da el comando.
- Actualizar los paquetes en el primer arranque: lo alarga varios minutos.
- IPv6: Nidal no lo gestiona. La IP fija ya se cambia en Hardware.

## Decisiones de la v0.48.2

- **D9. La espera es de la VM que se enciende,** no de la que espera: se suma por nodo, en el orden de arranque. Las que esperan se encienden en segundo plano, para no retrasar la web ni el estado de las demás. Si Nidal se reinicia a mitad, las enciende al volver sin esperar más.
- **D10. Las VMs de alta disponibilidad no esperan,** y las que esperaban a su NAS se encienden una tras otra, sin espera, cuando vuelve.
- **D11. El plazo de apagado, de 10 a 300 s,** porque la petición web queda abierta mientras tanto y algún navegador la da por perdida a los 5 minutos. Forzar el apagado corta la espera.

## Decisiones de la v0.48.3

- **D12. Lo hace una unidad de systemd aparte,** `nidal-guests.service`, al parar. `nidal-server` para antes, para que la reconciliación no las dé por apagadas por el usuario; las VMs y sus TPM, después. Solo actúa si el host se está apagando: actualizar o reiniciar Nidal no apaga nada.
- **D13. Al revés que al arrancar,** y las del mismo número a la vez. La espera entre VMs no cuenta aquí: cada grupo empieza cuando ha acabado el anterior.
- **D14. El nodo guarda el orden y el plazo de cada VM en marcha,** porque al apagarse ya no hay plano de control al que preguntar. El control se los manda al encenderla, al cambiarlos, al migrarla en vivo y al arrancar Nidal. Si no los tiene, 30 s y orden 0.
- **D15. En un nodo secundario, las de alta disponibilidad van las primeras** y tienen lo que quede del minuto del autocerco: a los dos minutos otro nodo las enciende, y no puede haber dos escribiendo en el mismo disco. En el nodo del control nadie las recupera, y siguen el orden normal.
- **D16. Una VM en pausa se corta.** No atiende a la orden, y reanudarla es peligroso: puede ser el destino de una migración a medias.

## Decisiones de la v0.48.4

- **D17. La VM se para mientras se guarda.** Hacerlo en marcha obliga a reescribir la memoria que cambia y a casar ese instante con el de los discos. Parada, se escribe una vez: primero la instantánea de los discos y después la RAM, porque al acabar de migrar QEMU ya no deja tocar los discos. Pase lo que pase, la VM sigue.
- **D18. Volver la deja hibernada en aquel momento,** y encenderla es despertarla: se reutiliza todo lo de la v0.46.3. La RAM se enlaza, no se copia, y se puede volver las veces que haga falta.
- **D19. Solo si el hardware es el de entonces.** Con otro, QEMU no puede cargar la memoria. Nidal lo comprueba antes de tocar los discos y ofrece «Solo los discos». El nombre, las claves o la red a la que va cada tarjeta sí pueden haber cambiado.
- **D20. Sin su `hibernate.json`, está a medias:** la borra el agente al arrancar, o la VM al encenderse.

Campos dejados fuera:

- Árbol de instantáneas con «estás aquí»: Nidal no guarda de cuál sale cada una, y la lista por fecha basta.
- Guardar la memoria marcado de entrada: ocupa mucho y para la VM; se elige.

Una actualización mayor de QEMU en el nodo puede impedir cargar una memoria antigua. La VM queda hibernada; se descarta la memoria y arranca con los discos de la instantánea.

## Decisiones de la v0.48.5

- **D21. Los filtros los aplica el servidor,** sobre todo el historial. Hacerlo en la web solo miraría las 100 últimas acciones.
- **D22. La duración se cuenta desde que llega la petición,** o desde que empieza la tarea. Lo que hace Nidal solo no la lleva.
- **D23. El detalle es el de la tarea,** que ya tenía página con su registro. Las acciones inmediatas no tienen más que contar que su error. El enlace solo sale si quien mira puede ver esa tarea.
- **D24. La pestaña Permisos enseña también los roles de todo el nodo,** porque valen en la VM, pero se cambian en Usuarios.

Campos dejados fuera:

- Resultado «desconocido» o «aviso»: en Nidal una acción sale bien o falla.
- Descargar el registro de una tarea: se puede copiar de su página.
- Permisos para un token: en Nidal un token tiene los de su usuario. Va con la v0.54.

## Fuera de la v0.48

- Monitor de QEMU: permite romper una VM.
- SPICE, SEV, TDX, ACPI, KVM, congelar la CPU al arrancar y el puntero de tableta: Nidal pone lo que hace falta.
- Fecha inicial del reloj y datos SMBIOS: casi nadie los usa.
- Elegir qué se conecta en caliente: siempre se puede.

## Pruebas

v0.48.0: con QEMU real, en un navegador: cambiar el nombre con la VM parada y en marcha, subir el CD en el orden de arranque, comprobar los `bootindex` con que arranca y que su reloj da la hora local del nodo. Que el clon y la VM hecha desde una copia los conservan, con el nodo de pruebas. Sin probar: arrancar de verdad por red (PXE) y un Windows con el reloj en hora local.

v0.48.1: con QEMU real (Debian 13) y en un navegador: añadir una clave con la VM en marcha y entrar con ella tras reiniciar; que la contraseña, las claves puestas a mano, el `machine-id` y las claves del servidor SSH no cambian; que una clave quitada dentro de la VM no vuelve sola; que volver a poner una lista anterior sí se aplica; y un usuario nuevo, con `sudo`. Sin probar: otras distribuciones (en Fedora y Rocky, SELinux) y un nodo remoto con una versión anterior.

v0.48.2: con QEMU real y en un navegador: un invitado que no atiende a la orden de apagado da el aviso a su plazo (10 s) y, con uno de 300 s, «Forzar apagado» lo corta al momento; tres VMs, la primera con 8 s de espera, se encienden en orden al simular un arranque del nodo (sin su marca en `/run`). Que la reconciliación no da por apagada a la que espera, y que no se enciende la que el usuario apagó mientras tanto, con el nodo de pruebas. Sin probar: el arranque de un nodo de verdad y cortar la espera en un nodo remoto.

v0.48.3: con QEMU real y un systemd completo dentro de un contenedor, que se apaga de verdad: tres Debian 13 (una con TPM), una VM sin sistema que no atiende y una en pausa. Paran en su orden, la que no atiende se corta a sus 10 s, el TPM dura lo que su VM, y reiniciar `nidal-server` y `nidal-guests` no apaga ninguna. Las unidades de VMs que ya estaban en marcha también toman el orden nuevo. Con la marca de alta disponibilidad y la de nodo secundario puestas a mano, esa VM se apaga la primera. Sin probar: un host físico, discos en un NFS y la recuperación en otro nodo tras un apagado.

v0.48.4: con QEMU real, UEFI y TPM: la VM sigue tras la instantánea, volver dos veces a la misma devuelve la memoria y los discos de entonces, con otro hardware se niega sin cambiar nada, y una cortada a medias se limpia con la VM en marcha. En un navegador, el ciclo entero, y «Solo los discos» tras cambiar la RAM. Con los discos en LVM, volver y despertar una VM sin sistema. Sin probar: con los discos en un NFS, Windows, VMs con mucha memoria y un nodo remoto real.

v0.48.5: con QEMU real y en un navegador: los cinco filtros del historial, la duración, abrir la tarea desde una hibernación, y dar y quitar un rol a un usuario y a un grupo desde la ficha.
