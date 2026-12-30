import { expect, test } from 'vitest';
import { joinInfo, joinUrl } from '#lib/cluster.ts';

test('el texto para unirse lleva la dirección, aunque se copie partido', () => {
	const info = joinInfo(' https://10.0.0.1:8443/ ', { token: 't', ca: 'CA' });
	expect(JSON.parse(atob(info))).toEqual({ url: 'https://10.0.0.1:8443', token: 't', ca: 'CA' });
	expect(joinUrl(`${info.slice(0, 9)}\n${info.slice(9)}`)).toBe('https://10.0.0.1:8443');
	expect(joinUrl('nada')).toBe('');
	expect(joinUrl(btoa(JSON.stringify({ url: 'javascript:alert(1)' })))).toBe('');
});
