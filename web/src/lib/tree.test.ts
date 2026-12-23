import { describe, expect, it } from 'vitest';
import type { Instance, NodeEntry } from '#lib/api/client.ts';
import { buildTree } from './tree.ts';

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
