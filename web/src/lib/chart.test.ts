import { describe, expect, it } from 'vitest';
import { appendCapped, linePoints, mergeSeries, niceMax } from './chart';

describe('linePoints', () => {
	it('sin datos o sin máximo no dibuja nada', () => {
		expect(linePoints([], 100, 50, 10)).toBe('');
		expect(linePoints([1], 100, 50, 0)).toBe('');
	});
	it('alinea la serie a la derecha y escala a la altura', () => {
		// capacidad 5: dos puntos ocupan las posiciones 3 y 4 (x = 75 y 100)
		expect(linePoints([0, 10], 100, 50, 10, 5)).toBe('75.0,50.0 100.0,0.0');
	});
	it('recorta los valores fuera del eje', () => {
		expect(linePoints([-5, 99], 100, 10, 10, 2)).toBe('0.0,10.0 100.0,0.0');
	});
});

describe('niceMax', () => {
	it('redondea a 1, 2, 5 por una potencia de 10', () => {
		expect(niceMax([3], 1)).toBe(5);
		expect(niceMax([1500, 70], 1024)).toBe(2000);
		expect(niceMax([], 1024)).toBe(2000);
		expect(niceMax([9_000_000])).toBe(10_000_000);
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
