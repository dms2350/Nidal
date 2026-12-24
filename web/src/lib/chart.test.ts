import { describe, expect, it } from 'vitest';
import { setLang } from './i18n/index.svelte.ts';
import {
	ageLabel,
	appendCapped,
	axisMax,
	chartPoints,
	mergeSeries,
	niceMax,
	pick,
	splitGaps,
	timeWindow
} from './chart';

setLang('es');

const s = (ts: number, v: number) => ({ ts, v });

describe('timeWindow', () => {
	it('sin datos, 5 minutos', () => {
		expect(timeWindow([[]])).toEqual({ start: 0, end: 300_000 });
	});
	it('con pocos datos mantiene el mínimo de 5 min, terminando en la última muestra', () => {
		expect(timeWindow([[s(1000_000, 1), s(1060_000, 2)]])).toEqual({ start: 760_000, end: 1060_000 });
	});
	it('crece con los datos hasta la hora', () => {
		expect(timeWindow([[s(1000_000, 1), s(1900_000, 2)]])).toEqual({ start: 1000_000, end: 1900_000 });
		expect(timeWindow([[s(0, 1), s(9000_000, 2)], [s(8000_000, 1)]])).toEqual({ start: 5400_000, end: 9000_000 });
	});
});

describe('chartPoints', () => {
	const win = { start: 0, end: 100 };
	it('mapea el tiempo al ancho y deja margen arriba y abajo', () => {
		// alto 100, pad 10: el máximo cae en y=10 y el cero en y=90
		expect(chartPoints([s(0, 0), s(100, 10)], win, 200, 100, 10, 10)).toBe('0.0,90.0 200.0,10.0');
	});
	it('un valor igual al máximo no se pega al borde', () => {
		const y = Number(chartPoints([s(50, 8)], win, 100, 100, 8, 6).split(',')[1]);
		expect(y).toBeGreaterThanOrEqual(6);
	});
	it('recorta valores fuera del eje, descarta las muestras fuera de ventana y tolera max 0', () => {
		expect(chartPoints([s(0, -5), s(100, 99)], win, 100, 100, 10, 0)).toBe('0.0,100.0 100.0,0.0');
		expect(chartPoints([s(-10, 1), s(10, 1)], win, 100, 10, 1, 0).split(' ')).toHaveLength(1);
		expect(chartPoints([s(1, 1)], win, 100, 10, 0)).toBe('');
	});
});

describe('splitGaps', () => {
	it('corta donde falta un punto y repite los sueltos', () => {
		const at = (segs: { ts: number }[][]) => segs.map((g) => g.map((p) => p.ts));
		expect(at(splitGaps([s(0, 1), s(10, 1), s(20, 1), s(50, 1)], 10))).toEqual([[0, 10, 20], [50, 50]]);
		expect(splitGaps([], 10)).toEqual([]);
	});
});

describe('axisMax', () => {
	it('los valores bajos usan un eje bajo y los porcentajes no pasan de 100', () => {
		expect(axisMax([3], 'pct')).toBe(10);
		expect(axisMax([42], 'pct')).toBe(50);
		expect(axisMax([99], 'pct')).toBe(100);
	});
	it('un valor igual al máximo deja holgura y el máximo fijo se respeta', () => {
		expect(axisMax([5], 'bytes')).toBe(2000);
		expect(axisMax([2000], 'rate')).toBe(5000);
		expect(axisMax([1], 'bytes', 4096)).toBe(4096);
		expect(axisMax([0.2], 'number')).toBe(1);
	});
});

describe('niceMax y etiquetas', () => {
	it('redondea a 1, 2, 5 por una potencia de 10', () => {
		expect(niceMax([3], 1)).toBe(5);
		expect(niceMax([1500, 70], 1024)).toBe(2000);
		expect(niceMax([9_000_000])).toBe(10_000_000);
	});
	it('ageLabel', () => {
		expect(ageLabel(0)).toBe('ahora');
		expect(ageLabel(45)).toBe('hace 45 s');
		expect(ageLabel(300)).toBe('hace 5 min');
	});
	it('pick conserva ts', () => {
		expect(pick([{ ts: 1, x: 2 }], (p) => p.x)).toEqual([s(1, 2)]);
	});
});

describe('series', () => {
	it('appendCapped no pasa de la capacidad y no muta', () => {
		const a = [1, 2, 3];
		expect(appendCapped(a, 4, 3)).toEqual([2, 3, 4]);
		expect(appendCapped(a, 4, 5)).toEqual([1, 2, 3, 4]);
		expect(a).toEqual([1, 2, 3]);
	});
	it('mergeSeries añade solo los puntos en vivo posteriores al historial', () => {
		const p = (ts: number) => ({ ts });
		expect(mergeSeries([p(1), p(2)], [p(2), p(3)])).toEqual([p(1), p(2), p(3)]);
		expect(mergeSeries([], [p(5)])).toEqual([p(5)]);
		expect(mergeSeries([p(1), p(2), p(3)], [], 2)).toEqual([p(2), p(3)]);
	});
});
