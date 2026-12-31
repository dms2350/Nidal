# Nidal: plan de la v0.64 (red y cortafuegos del equipo)

> Fecha: 2026-12-31. Punto de partida: v0.63.0. Sale en la v0.64.0, de una vez.
> Objetivo: cambiar la red de un nodo y quién puede entrar en él desde la web, sin poder quedarse fuera.

## La vuelta atrás

- **D1. Todo cambio está a prueba 60 segundos.** Si nadie lo confirma desde la web, con el cambio ya puesto, el equipo vuelve solo a lo de antes.
- **D2. Lo lleva el equipo, no el navegador ni Nidal.** Se guarda en el disco qué había y qué se pone, y una unidad de systemd aparte (`nidal-guard`) lo aplica, espera y lo deshace. Si Nidal se cae, la unidad sigue. Si el equipo se reinicia a mitad, `nidal-boot.service` pone lo de antes antes de levantar la red.
- **D3. Confirmar y deshacer compiten por cambiar el nombre del mismo fichero:** solo gana uno, así que un cambio no puede quedar confirmado y deshecho a la vez.
- **D4. Se confirma con un enlace a la dirección nueva** que lleva una clave de un solo uso: en otra dirección no hay sesión abierta, y no daría tiempo a entrar. La clave solo sirve para confirmar ese cambio.
- **D5. Desde la pantalla del equipo,** como root: `nidal-server --recover-network` vuelve a lo de antes del último cambio, también si se confirmó; `nidal-server --recover-network dhcp` deja un puente `br0` con la primera tarjeta con cable y por DHCP. Los dos quitan el cortafuegos.

## Red

- **D6. Solo con systemd-networkd,** lo que deja la ISO. Si la red la lleva otro programa, o hay en `/etc/systemd/network` algo que Nidal no entiende, se ve pero no se cambia, y se dice por qué.
- **D7. Los cambios se acumulan en la página** hasta «Aplicar», con vista previa de cada fichero. Se comprueban antes: nombres, direcciones, puertas, puertos repetidos, ciclos, y que quede alguna dirección por la que entrar.
- **D8. Se avisa antes** si la dirección por la que se está entrando desaparece, con la nueva, y si el cambio quita un puente con VMs conectadas.
- **D9. En un nodo unido por su IP, esa IP no se cambia:** el centro de datos dejaría de encontrarlo.

## Cortafuegos del equipo

- **D10. Tres listas de direcciones:** quién entra a la web (en otro nodo, el centro de datos), al SSH y a las migraciones entre nodos. Una lista vacía es «cualquiera». Apagado por defecto.
- **D11. Tabla de nft propia,** que solo mira esos puertos: ni las VMs, ni las redes NAT, ni el cortafuegos que ya trae la ISO se enteran. También corta las conexiones ya abiertas de quien queda fuera: si no, se podría confirmar por una vieja un cambio que no deja abrir otra.
- **D12. Las migraciones en vivo usan los puertos 49152 a 49215** en vez de uno al azar, y Nidal los abre en el cortafuegos de la ISO, que hasta ahora las cortaba entre dos equipos instalados con ella.
- **D13. Lo rechazado se apunta** en el registro del equipo, con un tope por minuto, y se ve en la página.

## Fuera

- OVS, puentes con filtrado de VLAN, reglas libres con protocolo y puerto, y límites de conntrack.
- Equipos con ifupdown, netplan o NetworkManager.

## Pruebas

Solo en máquinas virtuales instaladas con la ISO: una IP equivocada, un puente sin tarjeta, cortar Nidal y reiniciar en mitad del minuto, y reglas que cierran la web. **Sin probar en un equipo real.**
