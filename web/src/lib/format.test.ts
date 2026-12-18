import { describe, expect, it } from 'vitest';
import { formatBytes, formatPct, formatRate } from './format';

describe('format', () => {
	it('bytes en unidades binarias', () => {
		expect(formatBytes(0)).toBe('0 B');
		expect(formatBytes(1023)).toBe('1023 B');
		expect(formatBytes(1536)).toBe('1,5 KiB');
		expect(formatBytes(512 * 1024 * 1024)).toBe('512 MiB');
		expect(formatBytes(10 * 1024 ** 3)).toBe('10 GiB');
		expect(formatBytes(3 * 1024 ** 5)).toBe('3072 TiB');
		expect(formatBytes(-1)).toBe('–');
		expect(formatBytes(NaN)).toBe('–');
	});
	it('tasas y porcentajes', () => {
		expect(formatRate(2048)).toBe('2,0 KiB/s');
		expect(formatPct(5.25)).toBe('5,3 %');
		expect(formatPct(73.4)).toBe('73 %');
		expect(formatPct(NaN)).toBe('–');
	});
});
