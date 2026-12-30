import type { Instance, NodeEntry } from '#lib/api/client.ts';
import { isSharedStore } from '#lib/format.ts';

type Vm = Pick<Instance, 'node' | 'ha' | 'store' | 'template' | 'desired_state' | 'usb' | 'folders' | 'replicated'>;

/**
 * Qué pasaría si cae el nodo de una VM protegida: `control`, nada, porque es el que recupera a las demás;
 * `off`, nada, porque está apagada; `down`, ya ha caído; `ready`, se enciende en otro.
 */
export function haStatus(vm: Vm, nodes: Pick<NodeEntry, 'id' | 'online'>[]): 'control' | 'off' | 'down' | 'ready' {
	if (vm.node === 'local') return 'control';
	if (vm.desired_state !== 'running') return 'off';
	return nodes.some((n) => n.id === vm.node && !n.online) ? 'down' : 'ready';
}

/** ¿Podría encenderse en otro nodo? Con los discos en un almacén compartido, o en local y replicados. */
export const canMove = (vm: Pick<Instance, 'store' | 'replicated'>) => isSharedStore(vm.store) || (vm.store === 'local' && vm.replicated);

/** Lo que pide la API para protegerla, sin contar que esté apagada. */
export const canProtect = (vm: Vm) => !vm.ha && !vm.template && !vm.usb.length && !vm.folders.length && canMove(vm);
