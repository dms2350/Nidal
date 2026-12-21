import type { Instance, NodeEntry } from '#lib/api/client.ts';

export type TreeNode = { id: string; name: string; vms: Instance[] };

/** Agrupa las VMs por nodo para el árbol del menú. Sin permiso para listar nodos (`nodes`
 * vacío) salen solo los nodos que tienen alguna VM visible, con su id como nombre. */
export function buildTree(nodes: NodeEntry[], vms: Instance[]): TreeNode[] {
	const out = new Map<string, TreeNode>(nodes.map((n) => [n.id, { id: n.id, name: n.name, vms: [] }]));
	for (const vm of vms) {
		let n = out.get(vm.node);
		if (!n) out.set(vm.node, (n = { id: vm.node, name: vm.node, vms: [] }));
		n.vms.push(vm);
	}
	const byName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name);
	for (const n of out.values()) n.vms.sort(byName);
	// El nodo local primero; los demás por nombre.
	return [...out.values()].sort((a, b) => (a.id === 'local' ? -1 : b.id === 'local' ? 1 : byName(a, b)));
}
