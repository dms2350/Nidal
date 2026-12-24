# Nidal: plan de la v0.48 (ficha de VM: Opciones y resto)

> Fecha: 2026-12-24. Punto de partida: v0.47.5.
> Objetivo: poder cambiar después de crear la VM lo que hoy solo se elige al crearla, y completar las demás pestañas de su ficha.

## Partes

- **v0.48.0. Nombre, reloj en hora local y orden de arranque.**
- **v0.48.1. Usuario y claves de cloud-init después de crear.**
- **v0.48.2. Espera entre VMs y plazo de apagado.**
- **Apagado ordenado con el nodo.** Pendiente: hoy, al apagar el nodo, systemd termina QEMU y para la VM es un corte de corriente.
- **v0.48.3. Instantáneas con RAM** y editar su descripción. Pendiente.
- **v0.48.4. Historial con filtros, duración y detalle, y permisos en la ficha.** Pendiente.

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

## Fuera de la v0.48

- Monitor de QEMU: permite romper una VM.
- SPICE, SEV, TDX, ACPI, KVM, congelar la CPU al arrancar y el puntero de tableta: Nidal pone lo que hace falta.
- Fecha inicial del reloj y datos SMBIOS: casi nadie los usa.
- Elegir qué se conecta en caliente: siempre se puede.

## Pruebas

v0.48.0: con QEMU real, en un navegador: cambiar el nombre con la VM parada y en marcha, subir el CD en el orden de arranque, comprobar los `bootindex` con que arranca y que su reloj da la hora local del nodo. Que el clon y la VM hecha desde una copia los conservan, con el nodo de pruebas. Sin probar: arrancar de verdad por red (PXE) y un Windows con el reloj en hora local.

v0.48.1: con QEMU real (Debian 13) y en un navegador: añadir una clave con la VM en marcha y entrar con ella tras reiniciar; que la contraseña, las claves puestas a mano, el `machine-id` y las claves del servidor SSH no cambian; que una clave quitada dentro de la VM no vuelve sola; que volver a poner una lista anterior sí se aplica; y un usuario nuevo, con `sudo`. Sin probar: otras distribuciones (en Fedora y Rocky, SELinux) y un nodo remoto con una versión anterior.

v0.48.2: con QEMU real y en un navegador: un invitado que no atiende a la orden de apagado da el aviso a su plazo (10 s) y, con uno de 300 s, «Forzar apagado» lo corta al momento; tres VMs, la primera con 8 s de espera, se encienden en orden al simular un arranque del nodo (sin su marca en `/run`). Que la reconciliación no da por apagada a la que espera, y que no se enciende la que el usuario apagó mientras tanto, con el nodo de pruebas. Sin probar: el arranque de un nodo de verdad y cortar la espera en un nodo remoto.
