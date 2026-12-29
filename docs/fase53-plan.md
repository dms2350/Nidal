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

## Decisiones de la v0.53.1

- **D4. Las reglas solo cuentan al recuperar.** Encender y migrar a mano hacen lo que se pide; la página dice qué reglas no se cumplen ahora, y se arreglan migrando.
- **D5. Preferente u obligatoria, en los tres tipos.** De fábrica, preferente: es mejor una VM en otro nodo que apagada.
- **D6. Cuentan las VMs en marcha de los nodos que responden,** protegidas o no. Las apagadas y las del nodo caído, no.
- **D7. De una en una.** Las VMs con reglas de ir juntas o separadas se recuperan por turnos, porque cada una mira dónde quedaron las otras. El turno se espera 5 minutos como mucho y, si mientras tanto vuelve su nodo, la VM no se enciende en otro.
- **D8. Dos VMs no pueden estar juntas en una regla activa y separadas en otra.**

Límite conocido: al elegir nodo no se miran las reglas de nodos de las VMs que van con ella. Si dos VMs van juntas y una solo puede ir a ciertos nodos, hay que poner las dos en la regla de nodos.

Campos del mapeo dejados fuera de la v0.53.1:

- Prioridad de cada nodo: entre los elegidos gana el que tiene menos VMs, y una regla preferente ya separa unos nodos de los demás.
- Migrar solo para cumplir una regla: la página avisa y se migra a mano.
- Cerco por nodo: el del agente, como en la v0.53.0.

## Pruebas

v0.53.0: qué pasaría con cada VM y cuáles se pueden proteger. En un navegador: con un solo nodo, y con varios nodos y VMs de mentira, proteger una y quitar otra.

v0.53.1: el nodo que elige cada tipo de regla, dos VMs separadas que se recuperan a la vez, una preferente y una obligatoria que nadie cumple, y las comprobaciones de la API. En un navegador, con el servidor de verdad: crear, editar y quitar reglas. Con nodos de verdad, sin probar.
