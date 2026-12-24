import { t } from '#lib/i18n/index.svelte.ts';

/** Una muestra de una serie: milisegundos Unix (como el API de métricas) y valor. */
export interface Sample {
	ts: number;
	v: number;
}

export const MIN_WINDOW = 300_000; // el eje X cubre al menos 5 min (en ms)
export const MAX_WINDOW = 3_600_000; // y crece hasta la hora que guarda el servidor

/** Periodos de las gráficas que guarda el servidor: lo que abarcan y cada cuánto hay un punto, en ms. */
export const PERIODS = {
	day: { span: 86_400_000, step: 300_000 },
	week: { span: 7 * 86_400_000, step: 1_800_000 },
	month: { span: 31 * 86_400_000, step: 7_200_000 },
	year: { span: 366 * 86_400_000, step: 86_400_000 }
} as const;
export type Period = 'hour' | keyof typeof PERIODS;

/** Proyecta una lista de puntos del API a muestras de una de sus magnitudes. */
export function pick<T extends { ts: number }>(points: T[], f: (p: T) => number): Sample[] {
	return points.map((p) => ({ ts: p.ts, v: f(p) }));
}

/** Ventana de tiempo del eje X: los datos disponibles, entre 5 min y 1 h, terminando en el último. */
export function timeWindow(series: Sample[][]): { start: number; end: number } {
	const all = series.flat();
	if (all.length === 0) return { start: 0, end: MIN_WINDOW };
	const end = Math.max(...all.map((s) => s.ts));
	const first = Math.min(...all.map((s) => s.ts));
	const span = Math.min(Math.max(end - first, MIN_WINDOW), MAX_WINDOW);
	return { start: end - span, end };
}

/** Puntos de un `polyline`. `pad` deja margen arriba y abajo para que el trazo nunca se recorte. */
export function chartPoints(
	samples: Sample[],
	win: { start: number; end: number },
	width: number,
	height: number,
	max: number,
	pad = 6
): string {
	if (max <= 0 || win.end <= win.start) return '';
	return samples
		.filter((s) => s.ts >= win.start)
		.map((s) => {
			const x = ((s.ts - win.start) / (win.end - win.start)) * width;
			const y = pad + (height - 2 * pad) * (1 - Math.min(Math.max(s.v, 0), max) / max);
			return `${x.toFixed(1)},${y.toFixed(1)}`;
		})
		.join(' ');
}

/**
 * Parte la serie donde faltan puntos (la VM o Nidal estaban apagados), para no unir con una línea lo que no
 * se midió. Un punto suelto se repite: así el trazo pinta un punto.
 */
export function splitGaps(samples: Sample[], step: number): Sample[][] {
	const out: Sample[][] = [];
	for (const s of samples) {
		const last = out.at(-1);
		if (last && s.ts - last[last.length - 1].ts <= step * 1.5) last.push(s);
		else out.push([s]);
	}
	return out.map((seg) => (seg.length === 1 ? [seg[0], seg[0]] : seg));
}

/** Máximo "redondo" del eje: 1, 2, 5 por una potencia de 10, con un mínimo para series planas. */
export function niceMax(values: number[], floor = 1): number {
	const m = Math.max(floor, ...values);
	const p = 10 ** Math.floor(Math.log10(m));
	for (const k of [1, 2, 5, 10]) if (m <= k * p) return k * p;
	return 10 * p;
}

/**
 * Máximo del eje Y. Con `fixed` (p. ej. la RAM de la VM) se respeta. Si no, se ajusta a los datos
 * con un 10 % de holgura, para que los valores bajos se vean y un pico no los aplaste; los
 * porcentajes nunca pasan de 100.
 */
export function axisMax(values: number[], unit: 'pct' | 'bytes' | 'rate' | 'number', fixed?: number): number {
	if (fixed && fixed > 0) return fixed;
	const m = Math.max(0, ...values) * 1.1;
	if (unit === 'number') return niceMax([m]);
	return unit === 'pct' ? Math.min(100, niceMax([m], 10)) : niceMax([m], 1024);
}

/** "ahora", "hace 45 s", "hace 5 min", "hace 24 h", "hace 7 d" (o en inglés). */
export function ageLabel(seconds: number): string {
	const s = Math.round(seconds);
	if (s <= 0) return t('chart.now');
	const n =
		s < 90 ? `${s} s` : s <= 5400 ? `${Math.round(s / 60)} min` : s <= 172_800 ? `${Math.round(s / 3600)} h` : `${Math.round(s / 86_400)} d`;
	return t('chart.ago', { n });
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
