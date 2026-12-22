# Nidal: plan de la v0.36 (cerco por watchdog)

> Fecha: 2026-12-22. Punto de partida: v0.35.0 (`4237d3e`).
> Objetivo: que dos nodos nunca escriban el disco de la misma VM HA, tampoco si el agente muere o no consigue apagarla. Hasta ahora el cerco (v0.9, D3) dependía de que el propio agente siguiera vivo y de que QEMU terminara al pedírselo (con un NFS colgado, no termina). El control enciende la VM en otro nodo a los 120 s sin comprobarlo.

## Decisiones

- **D1. Opcional: `NIDAL_WATCHDOG=/dev/watchdog` en el nodo secundario.** Reiniciar un host apaga también sus VMs sin HA: lo elige quien lo administra. Vale un watchdog de hardware o `softdog`.
- **D2. Solo cuenta mientras haya VMs HA encendidas.** Sin ellas se para, y parar el servicio no reinicia nada.
- **D3. Plazo de 40 s.** El agente lo renueva cada 5 s mientras tiene noticias del control. A los 60 s de silencio deja de renovarlo y apaga sus VMs HA: si lo consigue, lo para; si no, el host se reinicia a los 100 s como mucho, antes de los 120 s del control. Un watchdog que no admite un plazo así (más de 50 s) no se usa.
- **D4. Si el agente muere, el watchdog sigue contando.** systemd lo levanta en 2 s y sigue renovándolo, así que actualizar Nidal no reinicia el host. `systemctl stop nidal-server` con VMs HA encendidas sí: el control ya las da por perdidas.
- **D5. Al apagar el host se para**, para no cortar el apagado ordenado de las VMs.
- **D6. Si no se puede abrir, se avisa en el registro y todo sigue como hasta ahora.** Negarse a arrancar sería peor: el control daría el nodo por caído con sus VMs en marcha.
- **D7. Una unidad que systemd está parando cuenta como encendida** hasta que QEMU termina.

Fuera de la v0.36: cerco por IPMI, elegir los plazos y mostrar el watchdog en la página Nodos.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: `watchdog.rs`, cerco con watchdog, D7 | unidad y prueba real con `softdog` sin reinicio |
| S2 | Cierre: README, sitio, `nidal.default`, versión 0.36.0 | CI e ISO en verde |
