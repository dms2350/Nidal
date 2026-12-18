import { api, type Me } from '#lib/api/client.ts';

/** Usuario de la sesión actual (`null` si no hay). */
export const session = $state<{ me: Me | null; ready: boolean }>({ me: null, ready: false });

export async function loadSession() {
	try {
		session.me = await api<Me>('GET', '/api/auth/me');
	} catch {
		session.me = null;
	}
	session.ready = true;
}
