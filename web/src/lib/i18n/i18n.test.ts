import { describe, expect, it } from 'vitest';
import en from './en.ts';
import es from './es.ts';
import { detect, i18n, setLang, t } from './index.svelte.ts';

describe('i18n', () => {
	it('en y es tienen las mismas claves', () => {
		expect(Object.keys(en).sort()).toEqual(Object.keys(es).sort());
	});

	it('detecta el idioma: guardado, navegador en español o inglés', () => {
		expect(detect('es', ['en-US'])).toBe('es');
		expect(detect(null, ['es-ES', 'en'])).toBe('es');
		expect(detect(null, ['fr-FR'])).toBe('en');
		expect(detect('xx', [])).toBe('en');
	});

	it('traduce y sustituye variables', () => {
		globalThis.document ??= { documentElement: {} } as Document;
		setLang('en');
		expect(t('tree.node', { name: 'rack2' })).toBe('Node rack2');
		setLang('es');
		expect(i18n.lang).toBe('es');
		expect(t('tree.node', { name: 'rack2' })).toBe('Nodo rack2');
	});
});
