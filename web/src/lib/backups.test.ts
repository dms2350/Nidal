import { expect, test } from 'vitest';
import type { BackupJob, BackupStore, Instance } from './api/client.ts';
import { uncovered } from './backups.ts';

test('VMs sin copia programada', () => {
	const vms = [{ id: 'a', node: 'local' }, { id: 'b', node: 'n2' }, { id: 't', node: 'local', template: true }] as Instance[];
	const stores = [{ name: 'local' }, { name: 'disco', node: 'n2' }] as BackupStore[];
	const names = (...jobs: Partial<BackupJob>[]) => uncovered(vms, jobs.map((j) => ({ enabled: true, instances: [], store: 'local', ...j })) as BackupJob[], stores).map((v) => v.id);
	expect(names()).toEqual(['a', 'b']);
	expect(names({})).toEqual([]);
	expect(names({ enabled: false }, { instances: ['b'] })).toEqual(['a']);
	expect(names({ store: 'disco' })).toEqual(['a']);
});
