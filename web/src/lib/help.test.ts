import { expect, test } from 'vitest';
import { HELP, helpHref } from '#lib/help.ts';

test('cada página lleva a su apartado', () => {
	expect(helpHref('/')).toBe('/help#summary');
	expect(helpHref('/vms/new')).toBe('/help#create');
	expect(helpHref('/vms/abc')).toBe('/help#vms');
	expect(helpHref('/about')).toBe('/help');
});

test('los dos idiomas tienen los mismos párrafos', () => {
	for (const h of Object.values(HELP)) expect(h.en.body.length).toBe(h.es.body.length);
});
