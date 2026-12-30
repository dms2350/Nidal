import { api, type Me, type Priv } from '#lib/api/client.ts';
import { loadOptions } from '#lib/options.svelte.ts';

/** Usuario de la sesión actual (`null` si no hay). */
export const session = $state<{ me: Me | null; ready: boolean }>({ me: null, ready: false });

export async function loadSession() {
	try {
		session.me = await api<Me>('GET', '/api/auth/me');
		loadOptions();
	} catch {
		session.me = null;
	}
	session.ready = true;
}

/** ¿Tiene el privilegio para todo el nodo o, si se da `vmId`, para esa VM? Solo para ocultar
 * botones: quien decide es la API. */
export function can(p: Priv, vmId?: string): boolean {
	const me = session.me;
	if (!me) return false;
	return me.privileges.includes(p) || (!!vmId && !!me.vm_privileges[vmId]?.includes(p));
}
