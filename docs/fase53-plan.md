# Nidal: plan de la v0.53 (alta disponibilidad)

> Fecha: 2026-12-29. Punto de partida: v0.52.3.
> Objetivo: ver y manejar la alta disponibilidad desde una página, y decidir en qué nodos se enciende cada VM.

## Partes

- **v0.53.0. Página:** estado de los nodos, VMs protegidas y últimas recuperaciones.
- **v0.53.1. Reglas de afinidad:** en qué nodos puede encenderse una VM protegida, y qué VMs van juntas o separadas.

## Decisiones de la v0.53.0

- **D1. Solo la web.** Los nodos, las VMs, su casilla de HA y las tareas ya están en la API.
- **D2. Se dice qué pasaría con cada VM,** no solo que está protegida: una VM en el nodo de control tiene la casilla puesta y aun así no se recupera (D7 de `fase9-plan.md`).
- **D3. Quitar y poner siguen pidiendo la VM apagada** (D2 de `fase9-plan.md`): el agente decide al arrancarla si tiene que cercarla.

Campos del mapeo dejados fuera de la v0.53.0:

- Quórum y gestor: hay un solo nodo de control.
- Reintentos y cambios de nodo máximos: Nidal prueba todos los nodos y vuelve a empezar a los 5 minutos.
- Volver al nodo de antes: la VM se queda donde se recuperó, y se migra a mano.
- Estado pedido: es el de la VM, encendida o apagada.
- Orden de cerco por nodo: el cerco es el del agente, con watchdog o sin él.

## Pruebas

v0.53.0: qué pasaría con cada VM y cuáles se pueden proteger. En un navegador: con un solo nodo, y con varios nodos y VMs de mentira, proteger una y quitar otra.
