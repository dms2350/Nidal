import { describe, expect, it } from 'vitest';
import type { BackupStore, Instance, NetworkView, NodeEntry } from '#lib/api/client.ts';
import { searchRows } from './search.ts';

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

	it('filtra por etiqueta, nodo y tipo; todas las palabras', () => {
		expect(searchRows(nodes, vms, 'SQL').map((x) => x.name)).toEqual(['db']);
		expect(searchRows(nodes, vms, 'rack2 vm').map((x) => x.name)).toEqual(['db']);
		expect(searchRows(nodes, vms, 'nodo').map((x) => x.name)).toEqual(['local', 'rack2']);
	});
});
