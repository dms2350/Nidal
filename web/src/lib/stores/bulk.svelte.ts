// Como las subidas, las acciones en bloque viven aquí y no en la página: al navegar siguen, y su
// avance se ve en el aviso del layout. Recargar o cerrar la pestaña deja sin hacer las que falten.
import { api, ApiError, errorText, type Instance, type TaskView } from '#lib/api/client.ts';
import { tr } from '#lib/i18n/messages.ts';
import { pool, type BulkAction } from '#lib/bulk.ts';
import { vmLabel } from '#lib/format.ts';

/** Peticiones a la vez: un apagado dura hasta 30 s y el navegador solo abre 6 conexiones con el servidor. */
const PARALLEL = 3;

export type BulkOptions = {
	/** Al apagar o reiniciar: cortar la corriente a la que no se apague a tiempo. */
	force?: boolean;
	/** Al migrar: nodo de destino. */
	node?: string;
};

/** Espera a que acabe la tarea; falla con su error si no terminó bien. */
async function finished(id: string) {
	for (;;) {
		const task = await api<TaskView>('GET', `/api/tasks/${id}`);
		if (task.status === 'succeeded') return;
		if (task.status === 'failed') throw new Error(tr(task.error ?? ''));
		await new Promise((r) => setTimeout(r, 2000));
	}
}

async function act(action: BulkAction, vm: Instance, { force, node }: BulkOptions) {
	const path = `/api/instances/${vm.id}/${action}`;
	if (action === 'migrate') {
		const { task_id } = await api<{ task_id: string }>('POST', path, { node, online: vm.observed_state === 'running' });
		return finished(task_id);
	}
	if (action === 'hibernate') return finished((await api<{ task_id: string }>('POST', path)).task_id);
	try {
		await api('POST', path);
	} catch (e) {
		if ((action !== 'stop' && action !== 'reboot') || !force || !(e instanceof ApiError) || e.status !== 409) throw e;
		await api('POST', path, { force: true });
	}
}

class BulkStore {
	total = $state(0);
	done = $state(0);
	errors = $state<string[]>([]);

	get active() {
		return this.done < this.total;
	}

	async run(action: BulkAction, vms: Instance[], opts: BulkOptions = {}) {
		if (!this.active) {
			this.total = this.done = 0;
			this.errors = [];
		}
		this.total += vms.length;
		// De una en una lo que compite por la misma red o el mismo disco.
		await pool(vms, action === 'migrate' || action === 'hibernate' ? 1 : PARALLEL, async (vm) => {
			try {
				await act(action, vm, opts);
			} catch (e) {
				this.errors.push(`${vmLabel(vm)}: ${errorText(e)}`);
			}
			this.done++;
		});
	}
}

export const bulk = new BulkStore();

if (typeof window !== 'undefined') {
	window.addEventListener('beforeunload', (e) => {
		if (bulk.active) e.preventDefault();
	});
}
