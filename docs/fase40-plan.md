# Nidal: plan de la v0.40 (el agente invitado se instala solo)

> Fecha: 2026-12-23. Punto de partida: v0.39.0 (`ddbf15c`).
> Objetivo: sin `qemu-guest-agent`, Nidal no ve las IPs que tiene el invitado ni congela sus discos al copiar, e instalarlo a mano en cada VM se olvida.

## Decisiones

- **D1. Lo instala cloud-init** en el primer arranque (`packages`, con la lista de paquetes al día, y `runcmd` para encenderlo sin reiniciar). Sirve para cualquier distribución con cloud-init y systemd que lo llame `qemu-guest-agent`.
- **D2. Por defecto sí**, con casilla en el alta, `guest_agent` en la API y `--no-guest-agent` en la CLI. Solo cuenta en imágenes cloud con claves: una ISO o un disco importado no llevan cloud-init.
- **D3. Las VMs anteriores no cambian** (migración 0041, `0` por defecto): ni ellas ni sus clones instalan nada que no se pidiera. Un clon o una copia como VM nueva heredan el valor.
- **D4. Sin Internet no pasa nada grave:** la instalación falla, cloud-init lo apunta en su registro y la VM funciona igual, sin agente.
- **D5. Sin cambios en el protocolo:** un nodo anterior ignora el campo y no lo instala.

Fuera de la v0.40: instalarlo en una VM ya creada, Windows, avisar en la ficha de si la instalación falló.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente, control y CLI | unidad; e2e multinodo con Debian real |
| S2 | Web, README, versión 0.40.0 | CI e ISO en verde |
