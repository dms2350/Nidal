# Nidal: plan de la v0.26 (copias de seguridad con las variables UEFI y el TPM)

> Fecha: 2026-12-22. Punto de partida: v0.25.0 (`8759e73`).
> Objetivo: que restaurar una copia devuelva la VM entera. Hasta ahora solo volvían los discos: si se perdían las claves del TPM, un disco cifrado con ellas no se podía abrir sin su clave de recuperación.

## Decisiones

- **D1. Un fichero por pieza, al lado de los discos**: `<copia>.OVMF_VARS.fd`, `<copia>.OVMF_VARS.ms.fd` y `<copia>.tpm.state`, los que tenga la VM (`VM_STATE_FILES`, `backup_state_file`). Se publican y se borran junto con los discos: todos o ninguno.
- **D2. Con la VM encendida se leen justo antes de fijar el instante de los discos.** QEMU y swtpm pueden estar escribiendo, así que una lectura solo vale si la siguiente coincide (`copy_state`). El clonado de una VM encendida usa la misma función.
- **D3. Restaurar devuelve lo que la copia lleva**; lo que no lleva se queda como está en la VM y el registro de la tarea lo dice. Así las copias anteriores siguen sirviendo.
- **D4. No cambia los ajustes de la VM**: si el TPM o Secure Boot se quitaron después de la copia, siguen quitados, con sus ficheros listos para cuando se vuelvan a poner.
- **D5. Permisos 0600 en esos ficheros**: el TPM guarda claves. Quien pueda leer el almacén de copias puede leerlas; se avisa en las notas.
- **D6. Sin cambios en la base de datos ni en el protocolo entre nodos.** Un nodo sin actualizar hace y restaura copias solo de los discos.
- **Fuera**: las instantáneas siguen sin llevarlos, y «A imagen» sigue dando solo un disco.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: guardar, restaurar y borrar | unidades |
| S2 | e2e multinodo: tras borrar las variables y el TPM de la VM, restaurar los devuelve | e2e |
| S3 | Cierre: README, sitio, versión 0.26.0 | CI e ISO en verde |
