# Nidal: plan de la v0.48 (ficha de VM: Opciones y resto)

> Fecha: 2026-12-24. Punto de partida: v0.47.5.
> Objetivo: poder cambiar después de crear la VM lo que hoy solo se elige al crearla, y completar las demás pestañas de su ficha.

## Partes

- **v0.48.0. Nombre, reloj en hora local y orden de arranque.**
- **v0.48.1. Cloud-Init después de crear.** Pendiente.
- **v0.48.2. Espera entre VMs y plazo de apagado.** Pendiente.
- **v0.48.3. Instantáneas con RAM** y editar su descripción. Pendiente.
- **v0.48.4. Historial con filtros, duración y detalle, y permisos en la ficha.** Pendiente.

## Decisiones de la v0.48.0

- **D1. El nombre cambia en cualquier estado de la VM,** porque solo es de Nidal: discos, tarjetas y unidad se llaman por su id. En la red interna cambia también el nombre que da el DNS. El del sistema instalado no se toca.
- **D2. El reloj en hora local es una casilla,** no un tipo de sistema guardado: el asistente la marca al elegir Windows.
- **D3. El orden de arranque es la lista entera de dispositivos,** sin casillas para apagar uno: los que no están en ella también se prueban, detrás. Uno que se quita deja su sitio vacío, sin mover a los demás.
- **D4. Reloj y orden, solo con la VM apagada:** QEMU los lee al arrancar.

## Fuera de la v0.48

- Monitor de QEMU: permite romper una VM.
- SPICE, SEV, TDX, ACPI, KVM, congelar la CPU al arrancar y el puntero de tableta: Nidal pone lo que hace falta.
- Fecha inicial del reloj y datos SMBIOS: casi nadie los usa.
- Elegir qué se conecta en caliente: siempre se puede.

## Pruebas

v0.48.0: con QEMU real, en un navegador: cambiar el nombre con la VM parada y en marcha, subir el CD en el orden de arranque, comprobar los `bootindex` con que arranca y que su reloj da la hora local del nodo. Que el clon y la VM hecha desde una copia los conservan, con el nodo de pruebas. Sin probar: arrancar de verdad por red (PXE) y un Windows con el reloj en hora local.
