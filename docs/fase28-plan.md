# Nidal: plan de la v0.28 (reglas de salida del cortafuegos)

> Fecha: 2026-12-22. Punto de partida: v0.27.0 (`2498c55`).
> Objetivo: limitar a dónde puede conectarse una VM (por ejemplo, cerrar el correo saliente o dejarla hablar solo con su base de datos). Hasta ahora el cortafuegos solo filtraba lo que entra.

## Decisiones

- **D1. Cada regla tiene un sentido**: `direction` `in` (por defecto: las reglas ya guardadas no cambian) u `out`. Entrada y salida comparten la lista y el orden, en cada VM y en el centro de datos.
- **D2. La dirección de una regla de salida es `dest`**, no `source`. Poner `source` en una de salida, o `dest` en una de entrada, da 400: una regla que se lee al revés no protege.
- **D3. Sin reglas de salida, la VM sale como siempre.** Para permitir solo lo indicado, se termina con «Salida · Bloquear · Todo». No hay otra opción de política por defecto: sería lo mismo dicho de dos maneras.
- **D4. Siempre pasan** las respuestas a conexiones que entraron, ARP, la petición de DHCP y el descubrimiento de vecinos IPv6. El DNS no: al bloquearlo todo hay que permitir el 53.
- **D5. Permitir la salida no salta la entrada de otra VM.** En nft, `accept` termina la cadena base entera; las reglas de salida que permiten usan `return`, y después se mira la entrada de la VM de destino.
- **D6. Un nodo sin actualizar rechaza las reglas de salida** (orden nueva `ApplyFirewallOut`): con la orden de siempre las tomaría por reglas de entrada y abriría la VM. Sin reglas de salida se usa la orden de siempre.

## Pasos

| ID | Paso | Pruebas |
|---|---|---|
| S1 | Modelo, validación, guion nft (`iifname` en `forward` e `input`) y protocolo | unidades, API, prueba real del agente (CI) |
| S2 | Web: columna Sentido en el editor de reglas | check, vitest |
| S3 | e2e de la fase 1: bloquear un puerto de salida y lista cerrada con Debian real | e2e |
| S4 | Cierre: README, sitio, versión 0.28.0 | CI e ISO en verde |
