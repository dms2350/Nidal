# Nidal: plan de la v0.58 (réplica entre nodos)

> Fecha: 2026-12-29. Punto de partida: v0.57.2. Estado: programada entera. Sale en una sola versión, la v0.58.0.
> Objetivo: tener en otro nodo una copia reciente de los discos de una VM, sin almacén compartido, para encenderla allí si su nodo se rompe.

## Partes

- **Réplica y encendido a mano:** tareas de réplica (VM, nodo de destino, cada cuánto) y «encender la réplica» cuando el nodo de origen no responde.
- **Alta disponibilidad** con réplicas.
- **Migrar con la réplica:** que solo viaje lo que cambió.

## Cómo funciona

- **D1. Reutiliza los mapas de cambios de QEMU** de las copias incrementales (`BackupChain`, `copy_to_temps` en `backup.rs`), con un trabajo propio, `replica-<destino>`, para no mezclarse con los de las copias.
- **D2. El origen exporta** a `replicas/out-<id>/` un qcow2 por disco: entero la primera vez; después, `blockdev-backup` con `sync=bitmap` a un qcow2 **sin disco base**, que solo lleva los bloques cambiados. Con todos los discos van las variables UEFI y el TPM, del mismo instante. No queda una segunda copia entera en el origen.
- **D3. El control lo lleva** de un nodo a otro con el mismo mecanismo que `read_vm_file` y `write_vm_file`, a `replicas/<id>/in/` en el destino.
- **D4. El destino lo aplica en dos pasos que aguantan un corte:** cada disco con cambios se apoya en el de la réplica (`qemu-img rebase -u`), la carpeta `in/` se renombra a `ready/`, y solo entonces se vuelca (`qemu-img commit`). Repetir el volcado tras un corte da lo mismo. Hasta el renombrado, la réplica buena es la anterior.
- **D5. Cada envío lleva la marca del anterior.** Si el destino no tiene esa marca, o QEMU perdió su mapa (la VM se apagó, se cambió un disco de tamaño), se comparan los discos por bloques (más abajo). El mapa viejo se quita solo cuando el destino confirma.
- **D6. Con la VM apagada** se manda entera una vez, y no se repite mientras no cambien sus ficheros: la marca sale de su tamaño, su fecha y su inodo.
- **D7. Encender la réplica** exige que el nodo de origen no responda y que el usuario lo confirme, diciendo de cuándo es: se pierde lo posterior. La VM pasa al destino (`adopt_instance`) y, cuando el de origen vuelve, suelta la suya (`cleanup` en `ha.rs`) y aparta sus discos en `replaced/`, para que no estén las dos en marcha ni se pierda nada sin preguntar.
- **D8. Se ve cuándo fue la última,** cuánto tardó y cuánto se mandó; si falla, avisa al empezar a fallar y al volver a ir bien, no en cada intento.

Límites conocidos: discos en la carpeta local del nodo (no en LVM-thin en la primera parte), sin instantáneas en la réplica, y un solo destino por VM.

Decidido al programarla:

- Las réplicas programadas no son tareas: cada pocos minutos llenarían la lista. «Copiar ahora» y «Encender aquí» sí. Van de una en una.
- La VM solo queda bloqueada mientras se saca la copia, no mientras viaja.
- Encender la réplica exige que el nodo lleve un minuto sin responder. Las VMs del nodo de control se replican, pero si cae él no hay web desde la que encenderlas.
- Si se añadió un disco después de la última réplica, el otro nodo no lo tiene: la VM no arranca hasta quitarlo de su hardware.
- Una ISO que el otro nodo no tiene se quita de la VM al encender la réplica, para que arranque.
- Quitar la réplica o borrar la VM borra la copia en cuanto su nodo responda.
- Fuera, de los campos del mapeo: límite de velocidad (pendiente de preguntar, como el de las copias), identificador de la tarea y horario con calendario (basta con cada cuántos minutos).

## Alta disponibilidad con réplicas

- Proteger una VM exige sus discos en un almacén compartido o, si están en la carpeta local, una réplica. Mientras esté protegida, la réplica no se puede quitar.
- La recuperación es la de siempre (2 minutos sin respuesta, y el nodo aislado apaga la VM al minuto), pero enciende la réplica en el nodo que la guarda. No hay otro nodo donde elegir, así que las reglas de afinidad no cuentan.
- Solo es automática si, al caer el nodo, la réplica tenía menos de una hora o de tres periodos. Con una más vieja la tarea falla y lo dice: la decisión es de una persona.
- Tras encender una réplica, la tarea de réplica se queda con el sentido cambiado. El nodo averiado tiene a la vez los discos apartados y la réplica nueva: hace falta sitio para los dos.

## Comparar por bloques, y migrar con la réplica

QEMU olvida lo que cambió al apagarse la VM. Guardar los mapas en el propio disco (`persistent`) se descartó: si una operación con la VM apagada (volver a una instantánea, agrandar, restaurar) no los pone al día, la réplica saldría mala sin avisar.

- Si el origen saca un disco entero y el destino ya tiene una réplica, el destino calcula la huella SHA-256 de cada bloque de 256 KiB (`delta.rs`) y el origen manda solo los distintos. Los ceros no se leen. No depende de saber qué pasó entre medias.
- Cuesta leer el disco entero en los dos nodos y, en el origen, una copia temporal. Solo pasa tras apagar o encender la VM; en marcha se siguen usando los mapas.
- Los discos se leen y se escriben con `qemu-nbd`, por un socket privado.
- Migrar la VM apagada al nodo que guarda su réplica manda lo que falta y convierte la réplica en la VM. La réplica pasa a guardarla el nodo que deja, desde cero: lo que tenía se borra, como en cualquier migración.

## Pruebas que hacen falta antes de publicar

- Agente, con QEMU de verdad: escribir en la VM, exportar, aplicar y comparar los discos con `qemu-img compare`; dos vueltas incrementales; varios discos; cortar entre el renombrado y el volcado y volver a aplicar; una marca que no es la esperada.
- Control, con nodos de mentira: la programación, el paso a entera, los fallos y los permisos.
- Dos nodos (como `tests/e2e-multinodo.sh`): replicar una VM encendida, parar el agente del origen, encender la réplica, leer dentro lo escrito antes de la última y comprobar que al volver el origen no hay dos.
- Entre dos equipos de verdad: pendiente del usuario.

## PCI, USB y carpetas compartidas

Quedan para cuando el PC del usuario esté encendido: pasar una gráfica o una controladora exige IOMMU y soltar su controlador en el equipo. Sin tocar ese equipo se puede preparar la lista de dispositivos por grupo IOMMU, de solo lectura.
