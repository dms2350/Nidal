# Nidal: plan de la v0.24 (TPM virtual)

> Fecha: 2026-12-22. Punto de partida: v0.23.0 (`21f2201`).
> Objetivo: dar a una VM un TPM 2.0 virtual, uno de los requisitos de Windows 11.

## Decisiones

- **D1. `swtpm`, uno por VM**, en su propia unidad `nidal-tpm-<id>`, y en QEMU `tpm-crb`. Dependencia nueva del `.deb` (Debian 13 trae la 0.7.1; probado también con la 0.7.3 de Ubuntu). Con `--terminate` acaba cuando QEMU cierra la conexión. No hace falta `swtpm_setup`: un estado vacío se inicializa solo.
- **D2. El estado va en un fichero, `tpm.state`, en la carpeta de la VM**, y entra en `is_vm_file`: viaja en los clones, la migración en frío, el cambio de almacén y la HA. Si la VM aún no ha arrancado, viaja vacío.
- **D3. Las instantáneas y las copias de seguridad no lo llevan**, igual que las variables UEFI: guardan solo discos. Volver atrás o restaurar en la misma VM conserva sus claves; una imagen sacada de una copia no las tiene.
- **D4. Se elige al crear la VM y se cambia con ella apagada.** Quitarlo no borra `tpm.state`: volver a ponerlo recupera las claves. La excepción es migrar en frío una VM con disco local mientras está quitado: solo se copia lo que la VM usa.
- **D5. Sin migración en vivo (409).** El estado del TPM tendría dos `swtpm` abiertos sobre el mismo fichero, y no se puede probar en una sola máquina.
- **D6. El perfil AppArmor de `swtpm` en Ubuntu solo admite las rutas de libvirt**: la unidad lo sustituye por el aislamiento de systemd, más estrecho (sin privilegios ni red, y solo puede escribir en las carpetas de su VM). Debian 13 no trae perfil.
- **D7. Secure Boot, aparte**: exige `smm=on` y otras variables UEFI. Será el paso siguiente.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: unidad de swtpm, argumentos de QEMU y copia del estado | unidades y prueba real del agente |
| S2 | API (migración 0034) y web | API y web |
| S3 | e2e multinodo: el TPM sobrevive a la migración en frío. Cierre: README, sitio, openapi, versión 0.24.0 | CI e ISO en verde |
