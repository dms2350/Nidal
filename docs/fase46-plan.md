# Nidal: plan de la v0.46 (ficha de VM: cabecera, Resumen y consola)

> Fecha: 2026-12-24. Punto de partida: v0.45.0.
> Objetivo: que lo de todos los días con una VM se haga desde la cabecera de su ficha, y que el Resumen diga de un vistazo cómo va.

## Partes

- **v0.46.0. Cabecera.** Reiniciar y forzar reinicio, menú «Más» y etiquetas que se editan ahí mismo.
- **v0.46.1. Resumen.** Barras de uso, notas y periodo de las gráficas.
- **v0.46.2. Hibernar y consola.**

## Decisiones de la v0.46.0

- **D1. Reiniciar es apagar y volver a encender**, no `system_reset`: QEMU arranca de nuevo y así se aplican la CPU y la RAM pendientes. Si el invitado no se apaga en 30 segundos, la VM sigue en marcha y se ofrece cortar la corriente (`force`).
- **D2. Lo que puede impedir el arranque se mira antes de apagar:** si la RAM pendiente no cabe en el nodo, da 400 y la VM no se toca. Si aun así no arranca, consta como apagada.
- **D3. Forzar reinicio es el botón de reset** (`system_reset` de QEMU): el mismo proceso, sin aplicar cambios. Es una llamada nueva al nodo; uno anterior a la v0.46 la rechaza.
- **D4. Las dos piden la VM en marcha.** Una en pausa no atiende al apagado.
- **D5. El menú «Más»** lleva a clonar y migrar, y convierte en plantilla, pone o quita HA y borra ahí mismo. Lo que no se puede con la VM encendida sale apagado y dice por qué.

## Fuera de la v0.46.0

- Cancelar un apagado que se quedó esperando: aquí el apagado espera 30 segundos y después pregunta.
- Reinicios y traslados máximos de HA, vuelta al nodo de origen y comentario: irán con la página de HA.
- Almacén y formato de destino al clonar o migrar, identificador numérico y pools: no existen en Nidal.

## Pruebas

API con `FakeNode`, lógica de la web, y reset y reboot con QEMU real en `tests/e2e-fase1.sh` (paso 7b). La web, sin mirar en el navegador.
