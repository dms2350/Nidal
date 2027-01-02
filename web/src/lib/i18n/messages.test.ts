import { expect, test } from 'vitest';
import { setLang } from './index.svelte.ts';
import cases from './messages.cases.json';
import catalog from './messages.json';
import { english, tr } from './messages.ts';

// Los mismos casos que `messages.rs`.
test.each(cases)('%s', (es, en) => expect(english(es)).toBe(en));

test('cada mensaje del catálogo sale en inglés con sus huecos llenos', () => {
	for (const [es, en] of Object.entries(catalog as Record<string, string>)) {
		const fill = (s: string) => s.replace(/\{\{|\}\}|\{[^{}]*\}/g, (m) => (m.length === 2 && m[0] === m[1] ? m[0] : 'X1'));
		expect(english(fill(es)), es).toBe(fill(en));
	}
});

test('sigue el idioma activo, línea a línea', () => {
	setLang('es');
	expect(tr('no autorizado')).toBe('no autorizado');
	setLang('en');
	expect(tr('bajando la copia\notra cosa\ncomprobando y convirtiendo el disco')).toBe('downloading the backup\notra cosa\nverifying and converting the disk');
	setLang('es');
});
