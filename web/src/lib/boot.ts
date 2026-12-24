import type { Instance } from '#lib/api/client.ts';

/** Los dispositivos de la VM en el orden en que prueba a arrancar: los elegidos y, detrás, los demás. */
export function bootOrder(vm: Pick<Instance, 'boot_order' | 'data_disks' | 'extra_nics' | 'cdroms'>): string[] {
	const all = [
		'disk0',
		...vm.data_disks.map((d) => `disk${d.slot}`),
		...vm.cdroms.map((_, i) => `cd${i}`),
		'net0',
		...vm.extra_nics.map((n) => `net${n.slot}`)
	];
	const chosen = (vm.boot_order.length ? vm.boot_order : ['disk0', 'cd0']).filter((d) => all.includes(d));
	return [...chosen, ...all.filter((d) => !chosen.includes(d))];
}
