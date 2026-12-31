import { expect, test } from 'vitest';
import type { NodeEntry } from '#lib/api/client.ts';
import { health, sumUsage } from '#lib/cluster.ts';

const usage = (cpus: number, cpu_pct: number) => ({
	ts: 0, load1: 0, uptime_secs: 60, io_pct: 0, cpus, cpu_pct,
	mem_used_bytes: 1, mem_total_bytes: 4, disk_used_bytes: 2, disk_total_bytes: 10
});
const node = (over: Partial<NodeEntry>) => ({ online: true, low_disk: false, low_memory: false, no_kvm: false, usage: null, ...over }) as NodeEntry;

test('sin virtualización hay un aviso', () => {
	expect(health([node({ no_kvm: true })], 0)).toBe('warning');
});

test('la CPU pesa según las CPUs de cada nodo y un nodo sin datos no cuenta', () => {
	const s = sumUsage([node({ usage: usage(12, 10) }), node({ usage: usage(4, 90) }), node({ online: false })]);
	expect(s).toEqual({ measured: 2, cpus: 16, cpu: 30, memUsed: 2, memTotal: 8, diskUsed: 4, diskTotal: 20 });
	expect(sumUsage([]).cpu).toBe(0);
});

test('salud', () => {
	expect(health([node({})], 0)).toBe('ok');
	expect(health([node({})], 1)).toBe('warning');
	expect(health([node({}), node({ low_disk: true })], 0)).toBe('warning');
	expect(health([node({ low_disk: true }), node({ online: false })], 0)).toBe('error');
});
