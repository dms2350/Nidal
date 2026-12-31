import { describe, expect, it } from 'vitest';
import type { Instance, NodeEntry } from '#lib/api/client.ts';
import { buildTree, byTag, sortVms } from './tree.ts';

const vm = (name: string, node: string) => ({ id: name, name, node, node_name: node }) as Instance;
const node = (id: string, name: string) => ({ id, name, instances: 0 }) as NodeEntry;

describe('buildTree', () => {
	it('agrupa por nodo, local primero y todo por nombre', () => {
		const t = buildTree([node('b', 'zeta'), node('a', 'alfa'), node('local', 'local')], [vm('web', 'a'), vm('db', 'a'), vm('x', 'local')]);
		expect(t.map((n) => n.name)).toEqual(['local', 'alfa', 'zeta']);
		expect(t[1].vms.map((v) => v.name)).toEqual(['db', 'web']);
		expect(t[2].vms).toEqual([]);
	});

	it('sin lista de nodos usa los de las VMs', () => {
		const t = buildTree([], [vm('a', 'n1'), vm('b', 'local')]);
		expect(t.map((n) => n.id)).toEqual(['local', 'n1']);
	});
});

describe('vistas del árbol', () => {
	const v = (name: string, observed_state: string, tags: string[] = []) => ({ name, observed_state, tags }) as Instance;
	const vms = [v('c', 'stopped', ['prod']), v('b', 'running', ['db', 'prod']), v('a', 'stopped')];

	it('ordena por número', () => {
		const n = [100, 1000, 101].map((number) => ({ number }) as Instance);
		expect(sortVms(n, 'number').map((x) => x.number)).toEqual([100, 101, 1000]);
	});

	it('ordena por nombre o por estado', () => {
		expect(sortVms(vms, 'name').map((x) => x.name)).toEqual(['a', 'b', 'c']);
		expect(sortVms(vms, 'state').map((x) => x.name)).toEqual(['b', 'a', 'c']);
	});

	it('agrupa por etiqueta; con varias sale en cada una', () => {
		const g = byTag(vms);
		expect(g.tags.map((x) => [x.tag, x.vms.map((y) => y.name)])).toEqual([['db', ['b']], ['prod', ['c', 'b']]]);
		expect(g.untagged.map((x) => x.name)).toEqual(['a']);
	});
});
