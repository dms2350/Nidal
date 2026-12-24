import { expect, test } from 'vitest';
import type { Instance } from '#lib/api/client.ts';
import { applies, pool } from '#lib/bulk.ts';

const vm = (over: Partial<Instance>) => ({ observed_state: 'stopped', template: false, node: 'local', store: 'local', ...over }) as Instance;

test('cada acción solo vale para las VMs que toca', () => {
	expect(applies('start', vm({}))).toBe(true);
	expect(applies('start', vm({ observed_state: 'hibernated' }))).toBe(true);
	expect(applies('start', vm({ template: true }))).toBe(false);
	expect(applies('start', vm({ observed_state: 'running' }))).toBe(false);
	expect(applies('stop', vm({ observed_state: 'running' }))).toBe(true);
	expect(applies('stop', vm({}))).toBe(false);
	expect(applies('resume', vm({ observed_state: 'paused' }))).toBe(true);
	for (const a of ['reboot', 'reset', 'hibernate'] as const) {
		expect(applies(a, vm({ observed_state: 'running' }))).toBe(true);
		expect(applies(a, vm({ observed_state: 'paused' }))).toBe(false);
	}
});

test('migrar: a otro nodo, y encendida solo con discos compartidos', () => {
	expect(applies('migrate', vm({}))).toBe(false);
	expect(applies('migrate', vm({}), 'local')).toBe(false);
	expect(applies('migrate', vm({}), 'n2')).toBe(true);
	expect(applies('migrate', vm({ observed_state: 'running' }), 'n2')).toBe(false);
	expect(applies('migrate', vm({ observed_state: 'running', store: 'vg/pool' }), 'n2')).toBe(false);
	expect(applies('migrate', vm({ observed_state: 'running', store: 'nas' }), 'n2')).toBe(true);
});

test('pool hace todos los elementos sin pasar del límite', async () => {
	let now = 0;
	let max = 0;
	const seen: number[] = [];
	await pool([1, 2, 3, 4, 5], 2, async (n) => {
		max = Math.max(max, ++now);
		await new Promise((r) => setTimeout(r, 1));
		seen.push(n);
		now--;
	});
	expect(seen.sort()).toEqual([1, 2, 3, 4, 5]);
	expect(max).toBe(2);
});
