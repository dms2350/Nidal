import type { BackupStore, Instance, NetworkView, NodeEntry } from '#lib/api/client.ts';
import { storeHref } from './storage.ts';

export type SearchRow = {
	kind: 'node' | 'vm' | 'net' | 'store';
	id: string;
	name: string;
	href: string;
	node: string;
	vm?: Instance;
	vms?: number;
};

const KIND = { node: 'nodo node', vm: 'vm', net: 'red network', store: 'almacén almacen store' };

/** Resultados del buscador: nodos, VMs, redes y almacenes, filtrados por texto en nombre, tipo, nodo,
 * estado o etiquetas (sin distinguir mayúsculas; varias palabras deben aparecer todas). */
export function searchRows(nodes: NodeEntry[], vms: Instance[], q: string, networks: NetworkView[] = [], stores: BackupStore[] = []): SearchRow[] {
	const rows: SearchRow[] = [
		...nodes.map((n) => ({ kind: 'node' as const, id: n.id, name: n.name, href: `/nodes/${encodeURIComponent(n.id)}`, node: n.name, vms: n.instances })),
		...vms.map((v) => ({ kind: 'vm' as const, id: v.id, name: v.name, href: `/vms/${v.id}`, node: nodes.find((n) => n.id === v.node)?.name ?? v.node, vm: v })),
		...networks.map((n) => ({ kind: 'net' as const, id: n.name, name: n.name, href: `/network/${n.name}`, node: '' })),
		...stores.map((s) => ({ kind: 'store' as const, id: s.name, name: s.name, href: storeHref(s.name, s.node), node: '' }))
	];
	const words = q.toLowerCase().split(/\s+/).filter(Boolean);
	const text = (r: SearchRow) => [r.name, KIND[r.kind], r.node, r.vm?.observed_state ?? '', ...(r.vm?.tags ?? [])].join(' ').toLowerCase();
	return rows.filter((r) => words.every((w) => text(r).includes(w)));
}
