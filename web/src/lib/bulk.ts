import type { Instance } from '#lib/api/client.ts';
import { isSharedStore } from '#lib/format.ts';
import type { Icon } from '#lib/menu.ts';

export type BulkAction = 'start' | 'stop' | 'pause' | 'resume' | 'reboot' | 'reset' | 'hibernate' | 'migrate';

/** El mismo icono en la ficha, las listas, el menú del árbol y las acciones en masa. */
export const POWER_ICONS = {
	start: 'play',
	resume: 'play',
	stop: 'power',
	reboot: 'reboot',
	pause: 'pause',
	hibernate: 'moon',
	reset: 'reset'
} as const satisfies Record<Exclude<BulkAction, 'migrate'>, Icon>;

/** ¿Tiene sentido la acción con la VM como está? Migrar necesita el nodo de destino. */
export function applies(action: BulkAction, vm: Instance, target?: string): boolean {
	const st = vm.observed_state;
	if (vm.container && !['start', 'stop', 'reboot', 'migrate'].includes(action)) return false;
	switch (action) {
		case 'start':
			return (st === 'stopped' || st === 'hibernated') && !vm.template;
		case 'stop':
		case 'pause':
		case 'reboot':
		case 'reset':
		case 'hibernate':
			return st === 'running';
		case 'resume':
			return st === 'paused';
		case 'migrate':
			// Un contenedor encendido se apaga y se enciende allí. Una VM encendida solo se mueve si los dos nodos ven sus discos.
			return !!target && vm.node !== target && (st === 'stopped' || (st === 'running' && (!!vm.container || isSharedStore(vm.store))));
	}
}

/** Llama a `fn` con cada elemento, como mucho `limit` a la vez. `fn` no debe fallar. */
export async function pool<T>(items: T[], limit: number, fn: (item: T) => Promise<void>): Promise<void> {
	const queue = [...items];
	const worker = async () => {
		for (let item = queue.shift(); item !== undefined; item = queue.shift()) await fn(item);
	};
	await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
}
