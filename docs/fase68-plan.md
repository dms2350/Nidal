# Nidal: plan de la v0.68 (rediseño gráfico de la web)

> Fecha: 2027-01-01. Punto de partida: v0.67.1. Sale en la v0.68.0, de una vez.
> Objetivo: una web que se entienda de un vistazo y no canse, en claro y en oscuro. Solo aspecto: la API, los permisos y las confirmaciones no cambian.

- **D1. Colores** en `web/src/app.css`, con la paleta de Tailwind reasignada en los dos modos: así las clases ya escritas toman los tonos nuevos. Sin blanco ni negro puros. El turquesa fuerte es del botón principal; lo seleccionado usa `bg-sel`. Contraste AA medido en todas las pantallas.
- **D2. Un solo componente para las acciones,** `Actions.svelte`: iconos sin borde, tres a la vista como mucho y el resto en el menú de tres puntos. Lo que borra, siempre el último y en rojo; si hay menú, en él. Por debajo de 640 px, todas en el menú, porque sin ratón no hay letrero. Cómo se reparten, en `actions.ts`, con su prueba.
- **D3. El letrero** (`tip.ts`) sale también al llegar con el teclado, cosa que el `title` del navegador no hace, y dice por qué una acción está apagada. El menú y el letrero van en la capa de arriba del navegador (`popover`): ninguna tabla los recorta.
- **D4. Las acciones no se pierden** en una tabla que no cabe: su columna se queda fija a la derecha.
- **D5. El estado** es `StateDot.svelte`: lleno, hueco, dos barras, luna o aspa. Vale también para nodos, almacenes, servicios, usuarios, tokens y avisos. La columna «Estado» se va de las listas de máquinas; en «Buscar» se ordena por él desde la primera columna.
- **D6. «OK»** en todo resultado correcto. Un fallo sigue enseñando su motivo.
- **D7. Siguen con texto** los botones de crear, guardar y cancelar, los asistentes y las confirmaciones. Añadir hardware o una red del equipo es un botón «Añadir» con un menú: un icono por cada cosa no se entendería.

## Pruebas

Todas las pantallas en claro y oscuro, ancho y móvil, con VMs de verdad y una máquina en cada estado, miradas una a una; teclado, menú, letrero, filtros y acciones en un navegador, en español e inglés. Los avisos y las acciones de contenedores en marcha se vieron con uno apagado. **Sin probar** en Safari ni en Firefox.
