# Nidal: plan de la v0.31 (migración en vivo con TPM)

> Fecha: 2026-12-22. Punto de partida: v0.30.0 (`bec0a89`).
> Objetivo: quitar el 409 de la v0.24. Una VM con TPM (un Windows 11, por ejemplo) y los discos en un almacén NFS se mueve a otro nodo sin apagarla.

## Decisiones

- **D1. El estado del TPM viaja con la RAM.** QEMU lo pide al `swtpm` del origen y lo carga en el del destino: claves, contadores y PCR. Nidal no copia nada.
- **D2. El `swtpm` del destino escribe en su propio fichero, `tpm.state.incoming`.** `swtpm` tiene el suyo mapeado en memoria y lo vuelca al terminar: con los dos en `tpm.state`, el del origen pisaría al acabar lo que ya hubiera escrito el del destino.
- **D3. Al reanudar en el destino, ese fichero pasa a ser `tpm.state`**, solo cuando QEMU confirma que cargó el estado entero. Hasta entonces `tpm.state` sigue siendo el del origen, y si algo falla la VM sigue allí con sus claves. Una marca en el directorio de ejecución dice qué nodo es el destino; sin ella, reanudar no toca nada.
- **D4. Orden nueva del protocolo, `StartIncomingTpm`**: un nodo anterior la rechaza, en vez de abrir el `tpm.state` del origen. La VM sigue donde estaba.
- **D5. Prueba en una sola máquina**: la prueba real del agente guarda el envío de la VM, la apaga y se lo entrega a un destino nuevo. El invitado tiene que seguir vivo y con los mismos PCR.
- **Fuera**: con discos locales, la migración en vivo sigue sin existir, con TPM o sin él.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: fichero propio del destino y relevo al reanudar | real del agente |
| S2 | API y web: quitar el 409 y sus avisos | API, check |
| S3 | Cierre: README, sitio, versión 0.31.0 | CI e ISO en verde |
