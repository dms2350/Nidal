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

## Decisiones de la v0.51.2

- **D7. Las reglas se aplican en orden: últimas, días, semanas y meses.** Cada una guarda la copia más reciente de cada periodo que no tenga ya otra guardada, así que «3 últimas y 7 días» son 7 días más, no los mismos.
- **D8. Los periodos van en la hora local del servidor,** como los horarios, y la semana empieza el lunes.
- **D9. Cuentan los periodos con copia,** no los del calendario: si una VM pasa un mes sin copiarse, las viejas no caducan.
- **D10. La cadena de incrementales llega hasta las últimas más las diarias,** con 30 como mucho. Si solo contaran las últimas, «1 última y 7 días» haría siempre copias completas. A cambio, una copia semanal o mensual puede retener las anteriores de las que parte.

Campos del mapeo dejados fuera de la v0.51.2:

- Retención por horas y por años: las tareas van una vez al día como mucho, y 12 meses o más ya cubren el año.
- Guardar todas: 365 últimas es lo mismo en la práctica.
- Retención por almacén y borrar a mano las que sobran de una VM: la retención es de cada tarea, y se aplica sola.
- Límite de velocidad, excluir VMs y «ejecutar si se perdió»: lo último ya pasa si el servidor vuelve ese mismo día; lo demás no se ha pedido.

## Pruebas

v0.51.0: que cada fecha calculada es una en la que el planificador lanza la tarea. En un navegador: las fechas al cambiar días y hora, crear una tarea y las VMs sin copia antes y después.

v0.51.1: que la tarea no borra una protegida ni la cuenta, los permisos, y que una tarea nueva espera a su hora. En un navegador: copia con nota y protegida desde la ficha de la VM, cambiar la nota, quitar la protección y borrar.

v0.51.2: qué copias quedan con cada regla, sueltas y juntas, también con varias el mismo día, y una tarea que ejecuta y borra. En un navegador: crear una tarea con los cuatro valores, editarla y verla en la tabla.
