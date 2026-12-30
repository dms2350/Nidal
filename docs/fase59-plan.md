# Nidal: plan de la v0.59 (carpetas del nodo, USB y PCI)

> Fecha: 2026-12-29. Punto de partida: v0.58.0. Estado: diseñado, sin programar.
> Objetivo: dar a una VM algo de su nodo: una carpeta, un USB o una tarjeta PCI.

## Qué hay ya

- **USB:** desde la v0.47.5 se pasan a una VM los USB de su nodo, en caliente. Falta ponerles nombre para todo el centro de datos, que solo sirve para que una VM encuentre «el mismo» USB en otro nodo.

## Partes

1. **Carpetas compartidas** (virtiofs). No dependen del equipo: se pueden programar y probar en WSL.
   - Una carpeta compartida es un nombre, un nodo, una ruta y un comentario. Solo la crea quien puede cambiar el sistema (`Sys.Modify`): da acceso a ficheros del nodo.
   - Rutas permitidas: absolutas, ya resueltas (sin enlaces a otro sitio) y nunca `/`, `/etc`, `/boot`, `/root`, `/proc`, `/sys`, `/dev`, `/run`, `/usr` ni la carpeta de datos de Nidal o algo que la contenga.
   - Por VM se eligen las carpetas y si son de solo lectura. Se cambian con la VM apagada.
   - Un `virtiofsd` por carpeta y VM, en su propia unidad de systemd, como el TPM. QEMU necesita la memoria compartida (`memory-backend-memfd,share=on`), que hay que comprobar con la memoria que crece en caliente.
   - Con una carpeta, la VM no se migra en vivo, no se hiberna ni tiene instantáneas con RAM ni alta disponibilidad: la carpeta es de un nodo. Igual que hoy con los USB.
   - Windows necesita WinFsp y el controlador de virtio-win: decirlo en la ayuda.
2. **PCI** (gráficas, controladoras, tarjetas de red). Necesita el PC de pruebas del usuario.
   - Lista de dispositivos del nodo, de solo lectura, leída de `/sys/bus/pci`: dirección, fabricante, modelo, clase, controlador en uso y grupo IOMMU. Aviso claro si no hay IOMMU: se activa en la BIOS (AMD-Vi o VT-d) y, en Intel, con `intel_iommu=on` al arrancar.
   - Se pasa el grupo IOMMU entero. Se niega si en él está el disco del sistema, la tarjeta de red por la que se entra al nodo o la única gráfica en uso.
   - Al encender la VM, el agente suelta el controlador del equipo y pone `vfio-pci`; al apagarla, lo devuelve.
   - La memoria de la VM queda fija: sin balón ni crecer en caliente.
   - Las mismas limitaciones que las carpetas para migrar, hibernar y proteger.
3. **Nombres para USB y PCI en varios nodos:** solo si alguien los necesita. Hoy la VM no se puede mover a otro nodo con ellos puestos.

## Pendiente del usuario

- Tener encendido el PC de pruebas, con SVM e IOMMU activados en la BIOS, y monitor y teclado a mano: soltar la gráfica del equipo puede dejarlo sin imagen.
- Decir qué dispositivo quiere pasar: la gráfica dedicada, la integrada u otra tarjeta.

## Fuera

- Dispositivos mediados (una gráfica repartida entre varias VMs) y migración en vivo con PCI: dependen de tarjetas muy concretas.
