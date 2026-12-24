# Nidal: plan de la v0.46 (ficha de VM: cabecera, Resumen y consola)

> Fecha: 2026-12-24. Punto de partida: v0.45.0.
> Objetivo: que lo de todos los días con una VM se haga desde la cabecera de su ficha, y que el Resumen diga de un vistazo cómo va.

## Partes

- **v0.46.0. Cabecera.** Reiniciar y forzar reinicio, menú «Más» y etiquetas que se editan ahí mismo.
- **v0.46.1. Resumen.** Barras de uso, notas y periodo de las gráficas.
- **v0.46.2. Consola.** Más teclas, escribir un texto, solo ver y ventana propia.
- **v0.46.3. Hibernar.** Pendiente.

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

## Decisiones de la v0.46.1

- **D6. El historial se guarda en la base de datos**, sin otro programa: cada 5 minutos, la media y el máximo de cada VM. De esos tramos salen otros de 30 minutos, 2 horas y un día. Se conservan lo justo para las gráficas (2 días, 8 días, 32 días y un año): unas 1.700 filas por VM.
- **D7. La última hora sigue en memoria**, con un punto cada 5 segundos y en vivo. Si Nidal se reinicia, se pierde como mucho el tramo de 5 minutos en curso.
- **D8. Los huecos se ven:** si la VM o Nidal estaban apagados, la línea se corta.
- **D9. Las notas y las etiquetas salen de Opciones:** se leen y se editan en el Resumen y en la cabecera.

## Fuera de la v0.46.1

- Notas con formato (Markdown): haría falta otra dependencia; se respetan los saltos de línea.
- Gráficas de espera por falta de CPU, disco o memoria (*pressure stall*): interesan más del host que de una VM; se verá con la página del nodo.
- Periodos en las gráficas del nodo: van con la página del nodo.

## Decisiones de la v0.46.2

- **D10. Las teclas que el navegador no deja pasar** (Windows, Alt+Tab, Ctrl+Alt+F2...) van en un desplegable; se pulsan en orden y se sueltan al revés.
- **D11. Escribir un texto en vez de compartir el portapapeles:** el portapapeles exige un agente dentro de la VM y no sirve en una pantalla de inicio de sesión ni en un instalador. Se teclea con las teclas de un teclado de EE. UU., y se avisa de los caracteres que no tiene.
- **D12. La consola en su ventana** (`/console/<id>`) lleva solo la pantalla y las acciones de energía. Si se corta, se reintenta cada 5 segundos durante un minuto, así que un reinicio se ve entero.

## Fuera de la v0.46.2

- SPICE: haría falta otra pantalla virtual y otro cliente.
- Calidad, compresión, recorte y registro de la pantalla: con la red local no hacen falta; la escala ya es automática.
- Apuntar en el historial cada consola que se abre.

## Pruebas

La traducción de texto a teclas tiene pruebas. Que QEMU las reciba y la ventana aparte, sin probar en el navegador.
