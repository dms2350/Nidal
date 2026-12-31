// Cómo se ve el árbol: vista, orden y ramas plegadas. Se guarda en este navegador.
import type { TreeSort, TreeView } from '#lib/tree.ts';

const KEY = 'nidal.tree';
type Prefs = { view: TreeView; sort: TreeSort; closed: string[] };

function load(): Prefs {
	const def: Prefs = { view: 'server', sort: 'number', closed: [] };
	try {
		const p = JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}');
		return {
			view: ['folder', 'tag'].includes(p.view) ? p.view : def.view,
			sort: ['name', 'state'].includes(p.sort) ? p.sort : def.sort,
			closed: Array.isArray(p.closed) ? p.closed.filter((c: unknown) => typeof c === 'string') : def.closed
		};
	} catch {
		return def;
	}
}

export const treePrefs = $state(load());

export function saveTree(change: Partial<Prefs>) {
	Object.assign(treePrefs, change);
	localStorage.setItem(KEY, JSON.stringify(treePrefs));
}

export function toggleBranch(id: string) {
	saveTree({ closed: treePrefs.closed.includes(id) ? treePrefs.closed.filter((c) => c !== id) : [...treePrefs.closed, id] });
}
