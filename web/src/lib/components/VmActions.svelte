<script lang="ts">
	import type { MaybeAction } from '#lib/actions.ts';
	import { POWER_ICONS } from '#lib/bulk.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, ApiError, errorText, type Instance } from '#lib/api/client.ts';
	import { can } from '#lib/session.svelte.ts';
	import { vmLabel } from '#lib/format.ts';
	import Actions from './Actions.svelte';

	let {
		vm,
		onchange,
		ondeleted,
		onerror,
		powerOnly = false,
		more = []
	}: {
		vm: Instance;
		/** Tras una acción que cambia el estado: la página recarga. */
		onchange: () => void;
		ondeleted?: () => void;
		onerror: (message: string) => void;
		/** Sin borrar: solo las acciones de energía. */
		powerOnly?: boolean;
		/** En la ficha: lo que va detrás de las de energía. */
		more?: MaybeAction[];
	} = $props();

	let busy = $state(false);
	/** Se espera a que el sistema de la VM se apague: se puede cortar la espera. */
	let waiting = $state(false);
	let forceDialog = $state<HTMLDialogElement>();
	let deleteDialog = $state<HTMLDialogElement>();
	/** La acción que se quedó esperando al invitado. */
	let pending = $state<'stop' | 'reboot'>('stop');
	let typed = $state('');

	let st = $derived(vm.observed_state);
	let alive = $derived(st === 'running' || st === 'paused');
	let power = $derived(can('VM.PowerMgmt', vm.id));
	let allocate = $derived(!powerOnly && can('VM.Allocate', vm.id));
	const path = (action: string) => `/api/instances/${vm.id}/${action}`;

	/** Las que tienen sentido con la máquina como está, de más a menos usada. */
	let items = $derived.by((): MaybeAction[] => {
		const act = (action: keyof typeof POWER_ICONS, hint?: string) => ({ icon: POWER_ICONS[action], label: t(`vm.${action}`), hint, disabled: busy, run: () => run(action) });
		const running = power && st === 'running';
		const name = vmLabel(vm);
		return [
			power && (st === 'stopped' || st === 'hibernated') && !vm.template && act('start'),
			power && st === 'paused' && act('resume'),
			running && act('stop'),
			running && act('reboot', t('vm.rebootHelp')),
			running && !vm.container && act('pause'),
			running && !vm.container && act('hibernate', t('vm.hibernateHelp')),
			power && st === 'hibernated' && { icon: 'close', label: t('vm.discard'), disabled: busy, run: () => confirm(t('vm.confirmDiscard', { name })) && force('stop') },
			power && alive && { icon: 'cut', label: t('vm.forceStop'), disabled: busy && !waiting, run: () => confirm(t('vm.confirmForce', { name })) && force('stop') },
			running && !vm.container && { ...act('reset'), run: () => confirm(t('vm.confirmReset', { name })) && run('reset') },
			...more,
			allocate && !vm.protection && {
				icon: 'trash',
				label: t('common.delete'),
				danger: true,
				disabled: busy,
				run: () => {
					typed = '';
					deleteDialog?.showModal();
				}
			}
		];
	});

	async function run(action: string, body?: unknown) {
		busy = true;
		waiting = (action === 'stop' || action === 'reboot') && !body;
		try {
			await api('POST', path(action), body);
			onchange();
		} catch (e) {
			// El invitado no se apagó a tiempo: se ofrece cortar la corriente.
			if ((action === 'stop' || action === 'reboot') && !body && e instanceof ApiError && e.status === 409) {
				pending = action;
				forceDialog?.showModal();
			} else onerror(errorText(e));
		} finally {
			busy = waiting = false;
		}
	}

	async function force(action: 'stop' | 'reboot') {
		forceDialog?.close();
		await run(action, { force: true });
	}

	async function remove() {
		busy = true;
		try {
			await api('DELETE', `/api/instances/${vm.id}`);
			deleteDialog?.close();
			ondeleted?.();
			onchange();
		} catch (e) {
			// Abierto taparía el error.
			deleteDialog?.close();
			onerror(errorText(e));
		} finally {
			busy = false;
		}
	}
</script>

<Actions of={vmLabel(vm)} {items} />

<dialog bind:this={forceDialog} class="m-auto max-w-sm rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="force-{vm.id}">
	<h2 id="force-{vm.id}">{t('vm.noShutdown')}</h2>
	<p class="my-3 text-sm">{t('vm.noShutdownText', { name: vmLabel(vm), secs: vm.shutdown_timeout })}</p>
	<div class="flex justify-end gap-2">
		<button type="button" class="btn" onclick={() => forceDialog?.close()}>{t('common.cancel')}</button>
		<button type="button" class="btn btn-danger" onclick={() => force(pending)}>{t('vm.force')}</button>
	</div>
</dialog>

<dialog bind:this={deleteDialog} class="m-auto max-w-sm rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="del-{vm.id}">
	<form
		onsubmit={(e) => {
			e.preventDefault();
			remove();
		}}
	>
		<h2 id="del-{vm.id}">{t('vm.deleteTitle', { name: vmLabel(vm) })}</h2>
		<p class="my-3 text-sm">{t('vm.deleteText')}</p>
		<label for="confirm-{vm.id}" class="sr-only">{t('vm.nameLabel')}</label>
		<input id="confirm-{vm.id}" class="input" bind:value={typed} autocomplete="off" />
		<div class="mt-3 flex justify-end gap-2">
			<button type="button" class="btn" onclick={() => deleteDialog?.close()}>{t('common.cancel')}</button>
			<button class="btn btn-danger" disabled={typed !== vm.name || busy}>{t('common.delete')}</button>
		</div>
	</form>
</dialog>
