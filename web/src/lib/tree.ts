import type { Instance, NodeEntry } from '#lib/api/client.ts';

export type TreeNode = { id: string; name: string; vms: Instance[] };

/** Agrupa las VMs por nodo para el árbol del menú. Sin permiso para listar nodos (`nodes`
 * vacío) salen solo los nodos que tienen alguna VM visible. */
export function buildTree(nodes: NodeEntry[], vms: Instance[]): TreeNode[] {
	const out = new Map<string, TreeNode>(nodes.map((n) => [n.id, { id: n.id, name: n.name, vms: [] }]));
	for (const vm of vms) {
		let n = out.get(vm.node);
		if (!n) out.set(vm.node, (n = { id: vm.node, name: vm.node_name, vms: [] }));
		n.vms.push(vm);
	}
	const byName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name);
	for (const n of out.values()) n.vms.sort(byName);
	// El nodo local primero; los demás por nombre.
	return [...out.values()].sort((a, b) => (a.id === 'local' ? -1 : b.id === 'local' ? 1 : byName(a, b)));
}

export type TreeView = 'server' | 'folder' | 'tag';
export type TreeSort = 'number' | 'name' | 'state';

const STATE_ORDER = ['error', 'running', 'paused', 'hibernated', 'stopped'];

/** Por número, por nombre, o por estado (con error y en marcha primero) y dentro por nombre. */
export function sortVms(vms: Instance[], by: TreeSort): Instance[] {
	const rank = (v: Instance) => (by === 'state' ? STATE_ORDER.indexOf(v.observed_state) : 0);
	if (by === 'number') return [...vms].sort((a, b) => a.number - b.number);
	return [...vms].sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}

/** Vista por etiqueta: una VM con varias sale en cada una; las que no tienen, en `untagged`. */
export function byTag(vms: Instance[]): { tags: { tag: string; vms: Instance[] }[]; untagged: Instance[] } {
	const names = [...new Set(vms.flatMap((v) => v.tags))].sort((a, b) => a.localeCompare(b));
	return {
		tags: names.map((tag) => ({ tag, vms: vms.filter((v) => v.tags.includes(tag)) })),
		untagged: vms.filter((v) => !v.tags.length)
	};
}
