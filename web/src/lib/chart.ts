/** Puntos que dibujan un `polyline`: la serie ocupa la parte derecha, como una ventana que avanza. */
export function linePoints(
	values: number[],
	width: number,
	height: number,
	max: number,
	capacity = 720
): string {
	if (values.length === 0 || max <= 0) return '';
	const offset = capacity - values.length;
	return values
		.map((v, i) => {
			const x = (width * (offset + i)) / Math.max(capacity - 1, 1);
			const y = height - (Math.min(Math.max(v, 0), max) / max) * height;
			return `${x.toFixed(1)},${y.toFixed(1)}`;
		})
		.join(' ');
}

/** Máximo "redondo" del eje: 1, 2, 5 por una potencia de 10, con un mínimo para series planas. */
export function niceMax(values: number[], floor = 1): number {
	const m = Math.max(floor, ...values);
	const p = 10 ** Math.floor(Math.log10(m));
	for (const k of [1, 2, 5, 10]) if (m <= k * p) return k * p;
	return 10 * p;
}

/** Añade un punto y descarta los más antiguos para no pasar de `cap`. No muta el original. */
export function appendCapped<T>(series: T[], point: T, cap = 720): T[] {
	const out = series.length >= cap ? series.slice(series.length - cap + 1) : series.slice();
	out.push(point);
	return out;
}

/** Historial del servidor seguido de los puntos en vivo que lo superan (por `ts`), sin duplicados. */
export function mergeSeries<T extends { ts: number }>(history: T[], live: T[], cap = 720): T[] {
	const last = history.at(-1)?.ts ?? -Infinity;
	return [...history, ...live.filter((p) => p.ts > last)].slice(-cap);
}
