import type { Instance, NetworkView, NodeEntry, Point, StoreStatus } from '#lib/api/client.ts';
import { ramBytes, ramUsed, vmLabel } from './format.ts';
import { storeHref } from './storage.ts';

export type SearchRow = {
	kind: 'node' | 'vm' | 'net' | 'store';
	id: string;
	name: string;
	href: string;
	node: string;
	vm?: Instance;
	host?: NodeEntry;
	store?: Store;
};

/** Del almacén basta el nombre y el nodo; con `/api/stores` hay también espacio. */
type Store = Pick<StoreStatus, 'name'> & Partial<StoreStatus>;

const KIND = { node: 'nodo node', vm: 'vm', net: 'red network', store: 'almacén almacen store' };

/** Resultados del buscador: nodos, VMs, redes y almacenes, filtrados por texto en nombre, tipo, nodo,
 * estado, etiquetas o IP (sin distinguir mayúsculas; varias palabras deben aparecer todas). */
export function searchRows(nodes: NodeEntry[], vms: Instance[], q: string, networks: NetworkView[] = [], stores: Store[] = []): SearchRow[] {
	const nodeName = (id?: string | null) => (id ? (nodes.find((n) => n.id === id)?.name ?? id) : '');
	const rows: SearchRow[] = [
		...nodes.map((n) => ({ kind: 'node' as const, id: n.id, name: n.name, href: `/nodes/${encodeURIComponent(n.id)}`, node: n.name, host: n })),
		...vms.map((v) => ({ kind: 'vm' as const, id: v.id, name: vmLabel(v), href: `/vms/${v.id}`, node: nodeName(v.node), vm: v })),
		...networks.map((n) => ({ kind: 'net' as const, id: n.name, name: n.name, href: `/network/${n.name}`, node: '' })),
		// Cada nodo tiene su almacén «local»: el nombre solo no los distingue.
		...stores.map((s) => ({ kind: 'store' as const, id: `${s.name}@${s.node ?? ''}`, name: s.name, href: storeHref(s.name, s.node), node: nodeName(s.node), store: s }))
	];
	const words = q.toLowerCase().split(/\s+/).filter(Boolean);
	const text = (r: SearchRow) => [r.name, KIND[r.kind], r.node, r.vm?.observed_state ?? '', r.vm?.ip ?? '', ...(r.vm?.tags ?? [])].join(' ').toLowerCase();
	return rows.filter((r) => words.every((w) => text(r).includes(w)));
}

/** Columnas de la página de búsqueda, en orden; el nombre, con su punto de estado, siempre se ve. Por estado solo se ordena. */
export const COLUMNS = ['kind', 'node', 'cpu', 'mem', 'disk', 'uptime', 'tags', 'ip', 'vcpus', 'ram', 'size', 'ha', 'autostart', 'vms'] as const;
export type Column = (typeof COLUMNS)[number] | 'name' | 'state';
export const DEFAULT_COLUMNS: Column[] = ['kind', 'node', 'cpu', 'mem', 'disk', 'uptime', 'tags'];

const pct = (used?: number | null, total?: number | null) => (total && used != null ? (used / total) * 100 : undefined);
const diskGb = (v: Instance) => v.disk_gb + v.data_disks.reduce((s, d) => s + d.size_gb, 0);
const ipNumber = (ip?: string | null) => ip?.split('.').reduce((n, o) => n * 256 + Number(o), 0);

/** Valor de una columna, para ordenar y para enseñarlo; `undefined` si esa fila no lo tiene. `now` es el último punto de
 * métricas de la VM: con ella parada no hay uso. */
export function cell(r: SearchRow, c: Column, now?: Point): string | number | undefined {
	const { vm, host, store } = r;
	const u = host?.usage;
	const live = vm && vm.observed_state !== 'stopped' ? now : undefined;
	switch (c) {
		case 'name': return r.name;
		case 'kind': return r.kind;
		case 'node': return r.node || undefined;
		case 'state': return vm?.observed_state ?? (host && (host.online ? 'online' : 'offline'));
		case 'cpu': return live?.cpu_pct ?? u?.cpu_pct;
		case 'mem': return live && vm ? pct(ramUsed(vm, live.mem_bytes), ramBytes(vm)) : pct(u?.mem_used_bytes, u?.mem_total_bytes);
		case 'disk': return store ? pct(store.total != null && store.free != null ? store.total - store.free : null, store.total) : pct(u?.disk_used_bytes, u?.disk_total_bytes);
		case 'uptime': return u?.uptime_secs ?? undefined;
		case 'tags': return vm?.tags.join(', ') || undefined;
		case 'ip': return ipNumber(vm?.ip);
		case 'vcpus': return vm?.vcpus ?? u?.cpus ?? undefined;
		case 'ram': return vm ? vm.memory_mb * 1048576 : (u?.mem_total_bytes ?? undefined);
		case 'size': return vm ? diskGb(vm) * 2 ** 30 : (store?.total ?? u?.disk_total_bytes ?? undefined);
		case 'ha': return vm && Number(vm.ha);
		case 'autostart': return vm && Number(vm.autostart);
		case 'vms': return host?.instances ?? store?.vms;
	}
}

/** Ordena por una columna; las filas que no la tienen van al final en los dos sentidos. */
export function sortRows(rows: SearchRow[], c: Column, desc: boolean, now: (id: string) => Point | undefined): SearchRow[] {
	const val = new Map(rows.map((r) => [r, cell(r, c, now(r.id))]));
	return rows.toSorted((a, b) => {
		const [x, y] = [val.get(a), val.get(b)];
		if (x === undefined || y === undefined) return Number(x === undefined) - Number(y === undefined);
		const d = typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y), undefined, { numeric: true });
		return desc ? -d : d;
	});
}
