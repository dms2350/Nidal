import type { BackupJob, BackupStore, Instance } from '#lib/api/client.ts';

/** VMs de las que ninguna tarea activa hace copia. Un almacén en un disco solo sirve a las de su nodo. */
export function uncovered(vms: Instance[], jobs: BackupJob[], stores: BackupStore[]): Instance[] {
	return vms.filter(
		(vm) =>
			!vm.template &&
			!jobs.some((j) => {
				const only = stores.find((s) => s.name === j.store)?.node;
				return j.enabled && (!j.instances.length || j.instances.includes(vm.id)) && (!only || only === vm.node);
			})
	);
}
