import { afterEach, describe, expect, it, vi } from 'vitest';
import { setLang } from '#lib/i18n/index.svelte.ts';
import { api, ApiError, errorText, setUnauthorizedHandler } from './client';

function reply(status: number, body?: unknown) {
	const fetchMock = vi.fn().mockResolvedValue(
		new Response(body === undefined ? null : JSON.stringify(body), {
			status,
			headers: { 'content-type': 'application/json' }
		})
	);
	vi.stubGlobal('fetch', fetchMock);
	return fetchMock;
}

afterEach(() => {
	vi.unstubAllGlobals();
	setUnauthorizedHandler(() => {});
});

describe('api', () => {
	it('envía JSON con la cookie del mismo origen y devuelve el cuerpo', async () => {
		const f = reply(200, { id: 'x' });
		expect(await api('POST', '/api/instances', { name: 'a' })).toEqual({ id: 'x' });
		const [path, init] = f.mock.calls[0];
		expect(path).toBe('/api/instances');
		expect(init).toMatchObject({
			method: 'POST',
			credentials: 'same-origin',
			headers: { 'content-type': 'application/json' },
			body: '{"name":"a"}'
		});
	});

	it('un 204 devuelve undefined y no manda cabecera de JSON sin cuerpo', async () => {
		const f = reply(204);
		expect(await api('DELETE', '/api/images/a.iso')).toBeUndefined();
		expect(f.mock.calls[0][1].headers).toBeUndefined();
	});

	it('un 201 sin cuerpo no es un error', async () => {
		reply(201);
		expect(await api('POST', '/api/networks', {})).toBeUndefined();
	});

	it('un 400 con campos se convierte en ApiError con los campos, en el idioma de quien mira', async () => {
		const body = { error: 'datos no válidos', fields: [{ field: 'vcpus', message: 'debe estar entre 1 y 64' }] };
		setLang('en');
		reply(400, body);
		expect(errorText(await api('POST', '/api/instances', {}).catch((x) => x))).toBe('invalid data: vcpus (it must be between 1 and 64)');
		setLang('es');
		reply(400, body);
		const e = await api('POST', '/api/instances', {}).catch((x) => x);
		expect(e).toBeInstanceOf(ApiError);
		expect(e.status).toBe(400);
		expect(e.field('vcpus')).toBe('debe estar entre 1 y 64');
		expect(e.field('name')).toBeUndefined();
		expect(errorText(e)).toBe('datos no válidos: vcpus (debe estar entre 1 y 64)');
	});

	it('un error sin cuerpo JSON usa el texto del estado', async () => {
		vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('boom', { status: 502, statusText: 'Bad Gateway' })));
		const e = await api('GET', '/api/node').catch((x) => x);
		expect([e.status, e.message, e.fields]).toEqual([502, 'Bad Gateway', []]);
	});

	it('un 401 llama al manejador de sesión caducada, salvo en el login', async () => {
		const redirect = vi.fn();
		setUnauthorizedHandler(redirect);
		reply(401, { error: 'no autorizado' });
		await expect(api('GET', '/api/instances')).rejects.toBeInstanceOf(ApiError);
		expect(redirect).toHaveBeenCalledTimes(1);
		reply(401, { error: 'no autorizado' });
		await expect(api('POST', '/api/auth/login', {})).rejects.toBeInstanceOf(ApiError);
		expect(redirect).toHaveBeenCalledTimes(1);
	});
});
