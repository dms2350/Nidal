import type { Instance, NodeEntry } from '#lib/api/client.ts';

export type SearchRow = {
	kind: 'node' | 'vm';
	id: string;
	name: string;
	href: string;
	node: string;
	vm?: Instance;
	vms?: number;
};

/** Filas de la página Buscar: nodos y VMs, filtradas por texto en nombre, tipo, nodo,
 * estado o etiquetas (sin distinguir mayúsculas; varias palabras deben aparecer todas). */
export function searchRows(nodes: NodeEntry[], vms: Instance[], q: string): SearchRow[] {
	const rows: SearchRow[] = [
		...nodes.map((n) => ({ kind: 'node' as const, id: n.id, name: n.name, href: `/nodes/${n.id}`, node: n.name, vms: n.instances })),
		...vms.map((v) => ({ kind: 'vm' as const, id: v.id, name: v.name, href: `/vms/${v.id}`, node: nodes.find((n) => n.id === v.node)?.name ?? v.node, vm: v }))
	];
	const words = q.toLowerCase().split(/\s+/).filter(Boolean);
	const text = (r: SearchRow) =>
		[r.name, r.kind === 'node' ? 'nodo' : 'vm', r.node, r.vm?.observed_state ?? '', ...(r.vm?.tags ?? [])].join(' ').toLowerCase();
	return rows.filter((r) => words.every((w) => text(r).includes(w)));
}
