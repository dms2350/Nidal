# Nidal: plan de la v0.25 (Secure Boot en las VMs)

> Fecha: 2026-12-22. Punto de partida: v0.24.0 (`b14c4ea`).
> Objetivo: que una VM UEFI arranque con Secure Boot, el requisito de Windows 11 que faltaba tras el TPM.

## Decisiones

- **D1. Firmware y claves del paquete `ovmf`**: `OVMF_CODE_4M.secboot.fd` y una copia de `OVMF_VARS_4M.ms.fd`, con las claves de Microsoft y Secure Boot ya activado. Arrancan Windows y las distribuciones con shim firmado. Sin dependencias nuevas.
- **D2. `smm=on` solo en esas VMs.** Ese firmware lo exige: junto con `cfi.pflash01.secure`, impide que el sistema invitado cambie las variables saltándose el firmware. Las demás siguen con `smm=off` (el arranque BIOS se reinicia en bucle con SMM bajo KVM anidado).
- **D3. Variables en un fichero aparte, `OVMF_VARS.ms.fd`**, que se crea al arrancar o copiar la VM si falta. Poner o quitar Secure Boot no borra nada: cada modo conserva sus entradas de arranque. Entra en `is_vm_file`: acompaña a la VM en clones, migración, cambio de almacén y HA. Como las otras variables, no va en instantáneas ni copias.
- **D4. Solo con UEFI (400 si es BIOS)**, al crear la VM o después con ella apagada (409 si está encendida). El firmware sigue sin poder cambiarse.
- **D5. La migración en vivo se permite**: el estado de SMM y de las variables viaja con la VM. Comprobado con QEMU 8.2 a mano, en una sola máquina y fuera de Nidal.
- **D6. Sin claves propias ni desactivación desde la API**: quien las necesite las gestiona en el menú del firmware de la VM.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Agente: firmware, `smm`, variables aparte | unidades y e2e |
| S2 | API (migración 0035) y web; la ficha de la VM vuelve a mostrar el firmware, perdido en la v0.24 | API y web |
| S3 | e2e multinodo: la VM arranca con Secure Boot y lo conserva al migrar en frío. Cierre: README, sitio, versión 0.25.0 | CI e ISO en verde |
