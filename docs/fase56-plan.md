# Nidal: plan de la v0.56 (redes, buscador y nodos)

> Fecha: 2026-12-29. Punto de partida: v0.55.1.
> Objetivo: ver y ajustar cada red desde su ficha, un buscador con columnas y orden, y unir un nodo sin tanta consola.

## Partes

- **v0.56.0. Redes:** ficha de cada red, con sus tarjetas, y qué IPs reparte Nidal.
- **v0.56.1. Buscador:** elegir columnas, ordenar por ellas y ver el uso.
- **v0.56.2. Unir un nodo desde la web.**

## Decisiones de la v0.56.0

- **D1. El rango dice qué IPs reparte Nidal,** no cuáles acepta el DHCP: el DHCP solo responde a las tarjetas que Nidal conoce. Lo que queda fuera del rango sirve para poner IPs a mano dentro de una VM.
- **D2. Cambiar el rango no toca las IPs ya asignadas,** aunque queden fuera.
- **D3. La ficha sale de `GET /api/networks`,** que ahora trae cada tarjeta con su VM, su MAC y su modelo.

Campos del mapeo dejados fuera de la v0.56.0:

- Aislar entre sí las VMs de una red: hay que cambiar el agente (puertos aislados del puente), y va aparte.
- Permisos por red: los roles son para todo o para una VM.
- Cambiar la subred, la puerta o el DNS de una red con VMs: les cambiaría la IP.
- DNS externo, IPAM externo, QinQ, VXLAN, EVPN, BGP y fabrics: fuera por ligereza.

## Decisiones de la v0.56.1

- **D4. Columnas y orden se guardan en el navegador,** como la vista del árbol.
- **D5. El uso de cada VM llega en vivo;** el de nodos y almacenes es el de cuando se abre la página. Una VM apagada no enseña el último que tuvo.
- **D6. Lo que no tiene un dato va al final,** se ordene como se ordene.
- **D7. Los almacenes salen de `/api/stores`:** así están también el de cada nodo y sus pools, con su espacio.

Campos del mapeo dejados fuera de la v0.56.1: totales de disco y red (se ven en las gráficas de cada VM), uso de la VM sobre el equipo, plantilla y bloqueo.

## Decisiones de la v0.56.2

- **D8. Se pega un texto,** con la dirección del control, el token de un solo uso y su CA. Con la CA dentro, el equipo nuevo sabe con quién habla sin aceptar un certificado a ciegas.
- **D9. Solo se une un Nidal vacío,** sin VMs ni nodos, y solo lo hace un administrador: el control manda en el equipo desde entonces.
- **D10. Lo recibido va en `<datos>/node`,** aparte de los certificados propios. Al arrancar, si está esa carpeta, el servidor es un nodo. Borrándola y reiniciando vuelve a ser independiente, con sus usuarios.
- **D11. El servidor se vuelve a ejecutar a sí mismo,** en el mismo proceso para systemd: así no queda en marcha nada del plano de control.
- **D12. La orden de consola sigue valiendo** y no cambia.

Campos del mapeo dejados fuera de la v0.56.2: nombre del clúster, votos y varios enlaces de red, que aquí no existen; y pedir la contraseña del otro equipo, que el token hace innecesaria.

## Pruebas

v0.56.0: el rango limita la IP siguiente y las que quedan, no toca las asignadas y no admite IPs de fuera de la subred ni al revés. En un navegador: la lista, la ficha, el rango, el comentario, borrar una red y llegar desde el árbol.

v0.56.1: el orden por número, texto e IP, lo que falta al final, y una VM apagada sin uso. En un navegador, con una VM en marcha: ordenar, elegir columnas, recargar y volver a las de fábrica.

v0.56.2: textos malos, direcciones que no sirven, un Nidal con VMs y quien no es administrador, rechazados. Con dos servidores completos y un navegador: unir el segundo desde su web, verlo en línea, y crear y encender en él una VM desde el primero. Sin probar: entre dos equipos de verdad.
