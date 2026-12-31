// Las VMs que ve el usuario, para poner su número donde la API solo da el id. Las lee el menú cada 5 s.
import type { Instance } from '#lib/api/client.ts';
import { vmLabel } from '#lib/format.ts';

export const vmList = $state<{ all: Pick<Instance, 'id' | 'number' | 'name' | 'node'>[] }>({ all: [] });

/** «100 (web)»; el nombre solo, si esa VM ya no existe o aún no se sabe. */
export function named(id: string | null | undefined, name: string): string {
	const vm = vmList.all.find((v) => v.id === id);
	return vm ? vmLabel(vm) : name;
}

/** Como `named`, cuando solo se sabe cómo se llama ahora: no hay dos con el mismo nombre. */
export const byName = (name: string) => named(vmList.all.find((v) => v.name === name)?.id, name);
