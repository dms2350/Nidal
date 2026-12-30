import { expect, test } from 'vitest';
import { textOn } from './options.svelte.ts';

test('el texto de una etiqueta contrasta con su color', () => {
	expect(textOn('#ffff00')).toBe('#000000');
	expect(textOn('#1d4ed8')).toBe('#ffffff');
	expect(textOn('#000000')).toBe('#ffffff');
});
