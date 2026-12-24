// Panel inferior: alto, pestaña y si está abierto. Se guarda en este navegador; el layout deja debajo
// de la página el sitio que ocupa.
const KEY = 'nidal.panel';
/** Cabecera del panel, lo único que se ve plegado. */
const BAR = 34;
export const MIN = 80;
export const MAX = 600;

export const clampHeight = (h: number) => Math.round(Math.min(MAX, Math.max(MIN, h)));

type Panel = { open: boolean; height: number; tab: 'tasks' | 'events' };

function load(): Panel {
	const def: Panel = { open: true, height: 144, tab: 'tasks' };
	try {
		const p = JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}');
		return { open: p.open !== false, height: Number.isFinite(p.height) ? clampHeight(p.height) : def.height, tab: p.tab === 'events' ? 'events' : 'tasks' };
	} catch {
		return def;
	}
}

export const panel = $state(load());
/** Alto total que ocupa ahora, en píxeles. */
export const panelSpace = () => BAR + (panel.open ? panel.height : 0);

export function savePanel(change: Partial<Panel> = {}) {
	Object.assign(panel, change);
	localStorage.setItem(KEY, JSON.stringify(panel));
}
