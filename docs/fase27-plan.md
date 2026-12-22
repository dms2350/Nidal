# Nidal: plan de la v0.27 (restaurar una copia como VM nueva)

> Fecha: 2026-12-22. Punto de partida: v0.26.0 (`027aa55`).
> Objetivo: recuperar una VM borrada, o probar una copia sin tocar la original, en un solo paso y con todos sus discos, sus variables UEFI y su TPM. Hasta ahora había que convertir los discos en imágenes uno a uno, y las claves del TPM se perdían.

## Decisiones

- **D1. La copia guarda la configuración de la VM** (`backups.config`, JSON): firmware, buses, CPU, TPM, Secure Boot, cortafuegos, notas, usuario y claves de cloud-init, imagen, CDs y tarjetas. Imágenes y redes van por nombre: su id cambia si se borran y se vuelven a subir.
- **D2. Las copias anteriores no la llevan**: si la VM original sigue existiendo se usa su configuración actual; si no, 409 y queda «A imagen».
- **D3. `POST /api/backups/{id}/instance`** `{name, node?, store?}`, tarea `backup_to_vm`. Reutiliza `create_instance` y `restore_backup` del nodo: sin cambios en el agente ni en el protocolo.
- **D4. Es otra VM**: MAC nuevas, IP nueva en la red interna y DHCP en la puente, como al clonar. No hereda la protección, la HA ni la marca de plantilla, y nace apagada.
- **D5. Hace falta la imagen de la que salió la VM** en el nodo de destino (409 con su nombre si falta), porque toda VM apunta a una; los discos restaurados no dependen de ella. Un CD que ya no esté se queda sin poner. Una red que ya no exista se cambia por `default`.
- **D6. Nodo**: las copias del almacén `local` solo se restauran en el nodo que las hizo; las de un NFS, en cualquiera. Los discos van a la carpeta local del nodo o al almacén que se pida.
- **D7. Permisos**: `VM.Allocate` global, y ver la copia (`Datastore.Audit`, o `VM.Audit` sobre su VM).

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Control: configuración en la copia y ruta nueva | API |
| S2 | Web: «Como VM nueva» en Copias | check, vitest |
| S3 | e2e multinodo: borrar la VM y recuperarla con su disco de datos, sus variables UEFI y su TPM | e2e |
| S4 | Cierre: README, sitio, versión 0.27.0 | CI e ISO en verde |
