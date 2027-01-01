// Columnas y orden de la página de búsqueda. Se guardan en este navegador.
import { COLUMNS, DEFAULT_COLUMNS, type Column } from '#lib/search.ts';

const KEY = 'nidal.search';
type Prefs = { columns: Column[]; sort: Column | null; desc: boolean };

function load(): Prefs {
	const known = (c: unknown): c is Column => c === 'name' || c === 'state' || (COLUMNS as readonly unknown[]).includes(c);
	try {
		const p = JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}');
		return { columns: Array.isArray(p.columns) ? p.columns.filter(known) : DEFAULT_COLUMNS, sort: known(p.sort) ? p.sort : null, desc: p.desc === true };
	} catch {
		return { columns: DEFAULT_COLUMNS, sort: null, desc: false };
	}
}

export const columnPrefs = $state(load());

export function saveColumns(change: Partial<Prefs>) {
	Object.assign(columnPrefs, change);
	localStorage.setItem(KEY, JSON.stringify(columnPrefs));
}
