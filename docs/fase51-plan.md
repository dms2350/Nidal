# Nidal: plan de la v0.51 (copias)

> Fecha: 2026-12-29. Punto de partida: v0.50.4.
> Objetivo: saber qué se copia y cuándo, y decidir qué copias se quedan.

## Partes

- **v0.51.0. Cuándo toca:** próxima ejecución de cada tarea, sus fechas antes de guardarla y las VMs sin copia.
- **v0.51.1. Notas y protección** de una copia: una protegida no se borra, ni a mano ni al sobrar.
- **v0.51.2. Retención** por días, semanas y meses, además de las últimas copias.

## Decisiones de la v0.51.0

- **D1. Las fechas las calcula el servidor,** en su hora local, porque es él quien lanza las tareas. La web las enseña en la hora del navegador, como las demás.
- **D2. El simulador va dentro del formulario,** con las 10 próximas fechas: el horario son días y una hora, y no pide una ventana aparte.
- **D3. Una VM tiene copia si alguna tarea activa la incluye.** Una tarea que guarda en el disco de otro nodo no cuenta. Las plantillas no se avisan: no cambian.

Campos del mapeo dejados fuera de la v0.51.0:

- Horarios de texto libre: días y hora cubren lo normal.
- Ventana de detalle de una tarea: la tabla ya lo dice todo.
- Correo por tarea: los avisos van por webhook.

## Decisiones de la v0.51.1

- **D4. Una copia protegida no cuenta para las que guarda su tarea.** Si contara, proteger las suficientes dejaría a la tarea sin sitio para copias nuevas.
- **D5. Proteger pide el mismo permiso que borrar** (Datastore.Allocate): si no, quien solo usa una VM podría llenar el almacén con copias que nadie tira. Las notas, con hacer copias de la VM basta.
- **D6. Una tarea sin ejecutar no tiene «Última».** La primera sigue siendo en la próxima hora programada: se cuenta desde su creación.

Campos del mapeo dejados fuera de la v0.51.1:

- Plantilla de notas en las tareas: la copia ya guarda el nombre de la VM y el de la tarea.
- Modo y compresión al copiar: siempre sin parar la VM y comprimida.

## Pruebas

v0.51.0: que cada fecha calculada es una en la que el planificador lanza la tarea. En un navegador: las fechas al cambiar días y hora, crear una tarea y las VMs sin copia antes y después.

v0.51.1: que la tarea no borra una protegida ni la cuenta, los permisos, y que una tarea nueva espera a su hora. En un navegador: copia con nota y protegida desde la ficha de la VM, cambiar la nota, quitar la protección y borrar.
