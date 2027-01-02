import { describe, expect, it } from 'vitest';
import type { BackupStore, Instance, NetworkView, NodeEntry } from '#lib/api/client.ts';
import type { Point } from '#lib/api/client.ts';
import { cell, searchRows, sortRows } from './search.ts';

const vm = (name: string, node: string, tags: string[] = []) =>
	({ id: name, name, node, tags, observed_state: 'running' }) as Instance;
const nodes = [{ id: 'local', name: 'local', instances: 1 }, { id: 'n1', name: 'rack2', instances: 1 }] as NodeEntry[];
const vms = [vm('web', 'local', ['prod']), vm('db', 'n1', ['prod', 'sql'])];

describe('searchRows', () => {
	it('sin texto devuelve nodos y VMs con el nombre del nodo', () => {
		const r = searchRows(nodes, vms, '');
		expect(r.map((x) => `${x.kind}:${x.name}`)).toEqual(['node:local', 'node:rack2', 'vm:web', 'vm:db']);
		expect(r[3].node).toBe('rack2');
	});

	it('también redes y almacenes', () => {
		const nets = [{ name: 'lan' }] as NetworkView[];
		const stores = [{ name: 'nas' }] as BackupStore[];
		expect(searchRows([], [], 'na', nets, stores).map((x) => x.href)).toEqual(['/stores/nas']);
		expect(searchRows([], [], 'red', nets, stores).map((x) => x.name)).toEqual(['lan']);
	});

	it('ordena por una columna y deja al final lo que no la tiene', () => {
		const a = { ...vm('a', 'local'), memory_mb: 1024, ip: '10.0.0.10' } as Instance;
		const b = { ...vm('b', 'local'), memory_mb: 512, ip: '10.0.0.9' } as Instance;
		const now = (id: string) => ({ a: { cpu_pct: 5, mem_bytes: 2 ** 29 }, b: { cpu_pct: 40, mem_bytes: 2 ** 27 } })[id] as Point | undefined;
		const rows = searchRows([], [a, b], '', [{ name: 'lan' }] as NetworkView[]);
		const names = (c: Parameters<typeof sortRows>[1], desc = false) => sortRows(rows, c, desc, now).map((r) => r.name);
		expect(names('cpu')).toEqual(['a', 'b', 'lan']);
		expect(names('cpu', true)).toEqual(['b', 'a', 'lan']);
		expect(names('ip')).toEqual(['b', 'a', 'lan']);
		expect(names('name', true)).toEqual(['lan', 'b', 'a']);
		expect(cell(rows[0], 'mem', now('a'))).toBe(50);
		// Una VM ocupa en el equipo algo más que su RAM (lo de QEMU): se queda en el total. Un contenedor, lo que mida.
		const full = { mem_bytes: 1.1 * 2 ** 30 } as Point;
		expect(cell(rows[0], 'mem', full)).toBe(100);
		expect(cell({ ...rows[0], vm: { ...a, container: {} } as Instance }, 'mem', full)).toBeCloseTo(110);
		// Apagada, el último punto es de antes.
		expect(cell({ ...rows[0], vm: { ...a, observed_state: 'stopped' } }, 'cpu', now('a'))).toBeUndefined();
	});

	it('filtra por etiqueta, nodo y tipo; todas las palabras', () => {
		expect(searchRows(nodes, vms, 'SQL').map((x) => x.name)).toEqual(['db']);
		expect(searchRows(nodes, vms, 'rack2 vm').map((x) => x.name)).toEqual(['db']);
		expect(searchRows(nodes, vms, 'nodo').map((x) => x.name)).toEqual(['local', 'rack2']);
	});
});
