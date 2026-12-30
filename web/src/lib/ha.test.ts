import { expect, test } from 'vitest';
import { canProtect, haStatus } from './ha.ts';

const vm = { node: 'n2', ha: true, store: 'nas', template: false, desired_state: 'running' as const, usb: [], folders: [], replicated: false };
const nodes = [{ id: 'local', online: true }, { id: 'n2', online: true }];

test('qué pasa si cae el nodo de una VM protegida', () => {
	expect(haStatus(vm, nodes)).toBe('ready');
	expect(haStatus(vm, [nodes[0], { id: 'n2', online: false }])).toBe('down');
	expect(haStatus({ ...vm, desired_state: 'stopped' }, nodes)).toBe('off');
	expect(haStatus({ ...vm, node: 'local' }, nodes)).toBe('control');
});

test('qué VMs se pueden proteger', () => {
	const free = { ...vm, ha: false };
	expect(canProtect(free)).toBe(true);
	expect(canProtect({ ...free, store: 'local', replicated: true })).toBe(true);
	expect(canProtect({ ...free, store: 'vg/pool', replicated: true })).toBe(false);
	for (const no of [{ ha: true }, { store: 'local' }, { store: 'vg/pool' }, { template: true }, { usb: ['1-1'] }, { folders: [{ name: 'fotos', read_only: true }] }]) expect(canProtect({ ...free, ...no })).toBe(false);
});
