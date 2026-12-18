import { describe, expect, it } from 'vitest';
import { isIsoName, isoNameFromUrl } from './upload';

describe('isoNameFromUrl', () => {
	it('toma el último segmento sin consulta ni fragmento', () => {
		expect(isoNameFromUrl('https://dl-cdn.alpinelinux.org/x/alpine-virt-3.25.1-x86_64.iso?x=1#f')).toBe(
			'alpine-virt-3.25.1-x86_64.iso'
		);
		expect(isoNameFromUrl('https://h/a%20b.iso')).toBe('a b.iso');
	});
	it('devuelve vacío si no hay segmento o la URL no es válida', () => {
		expect(isoNameFromUrl('https://h/')).toBe('');
		expect(isoNameFromUrl('no es una url')).toBe('');
	});
});

describe('isIsoName (misma regla que is_iso_name)', () => {
	it('acepta nombres válidos', () => {
		for (const n of ['a.iso', 'virtio-win-0.1.271.iso', 'A_b-1.iso']) expect(isIsoName(n)).toBe(true);
	});
	it('rechaza el resto', () => {
		for (const n of ['', 'a.txt', '.a.iso', '../a.iso', 'a/b.iso', 'a b.iso', 'A.ISO', `${'a'.repeat(61)}.iso`])
			expect(isIsoName(n)).toBe(false);
	});
});
