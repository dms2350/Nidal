<script lang="ts">
	import type { Snippet } from 'svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, ApiError, errorText, type Instance } from '#lib/api/client.ts';
	import { can } from '#lib/session.svelte.ts';
	import { vmLabel } from '#lib/format.ts';

	let {
		vm,
		onchange,
		ondeleted,
		onerror,
		compact = false,
		powerOnly = false,
		more
	}: {
		vm: Instance;
		/** Tras una acción que cambia el estado: la página recarga. */
		onchange: () => void;
		ondeleted?: () => void;
		onerror: (message: string) => void;
		/** En tablas: una acción principal y el resto en un menú. */
		compact?: boolean;
		/** Sin borrar: solo las acciones de energía. */
		powerOnly?: boolean;
		/** En la ficha: lo que va en el menú «Más», delante de borrar. */
		more?: Snippet;
	} = $props();

	let busy = $state(false);
	/** Se espera a que el sistema de la VM se apague: se puede cortar la espera. */
	let waiting = $state(false);
	let forceDialog = $state<HTMLDialogElement>();
	let deleteDialog = $state<HTMLDialogElement>();
	let menu = $state<HTMLDetailsElement>();
	let menuPos = $state('');
	/** La acción que se quedó esperando al invitado. */
	let pending = $state<'stop' | 'reboot'>('stop');
	let typed = $state('');

	let st = $derived(vm.observed_state);
	let alive = $derived(st === 'running' || st === 'paused');
	let power = $derived(can('VM.PowerMgmt', vm.id));
	let allocate = $derived(!powerOnly && can('VM.Allocate', vm.id));
	const path = (action: string) => `/api/instances/${vm.id}/${action}`;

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

{#snippet primary()}
	{#if power && (st === 'stopped' || st === 'hibernated') && !vm.template}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('start')}>{t('vm.start')}</button>
	{:else if power && st === 'running'}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('stop')}>{t('vm.stop')}</button>
	{:else if power && st === 'paused'}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('resume')}>{t('vm.resume')}</button>
	{/if}
{/snippet}

{#snippet secondary()}
	{#if power && st === 'running'}
		<button type="button" class="btn btn-sm" disabled={busy} title={t('vm.rebootHelp')} onclick={() => run('reboot')}>{t('vm.reboot')}</button>
	{/if}
	{#if power && st === 'running' && !vm.container}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('pause')}>{t('vm.pause')}</button>
		<button type="button" class="btn btn-sm" disabled={busy} title={t('vm.hibernateHelp')} onclick={() => run('hibernate')}>{t('vm.hibernate')}</button>
	{/if}
	{#if power && st === 'hibernated'}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => confirm(t('vm.confirmDiscard', { name: vmLabel(vm) })) && force('stop')}>{t('vm.discard')}</button>
	{/if}
	{#if power && alive}
		<button type="button" class="btn btn-sm" disabled={busy && !waiting} onclick={() => confirm(t('vm.confirmForce', { name: vmLabel(vm) })) && force('stop')}>{t('vm.forceStop')}</button>
	{/if}
	{#if power && st === 'running' && !vm.container}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => confirm(t('vm.confirmReset', { name: vmLabel(vm) })) && run('reset')}>{t('vm.reset')}</button>
	{/if}
{/snippet}

{#snippet remove_()}
	{#if allocate && !vm.protection}
		<button
		type="button"
		class="btn btn-sm btn-danger"
		disabled={busy}
		onclick={() => {
			typed = '';
			deleteDialog?.showModal();
		}}>{t('common.delete')}</button
		>
	{/if}
{/snippet}

<svelte:window
	onclick={(e) => {
		// También al elegir algo de él.
		const el = e.target as Element;
		if (menu?.open && (!menu.contains(el) || el.closest('a, button'))) menu.open = false;
	}}
	onkeydown={(e) => {
		if (e.key === 'Escape' && menu?.open) menu.open = false;
	}}
	onscroll={() => menu?.open && (menu.open = false)}
	onresize={() => menu?.open && (menu.open = false)}
/>

{#snippet dropdown(label: string, name: string, items: Snippet)}
		<details
			bind:this={menu}
			ontoggle={(e) => {
				// Fijo a la ventana: dentro de la tabla (overflow) un menú absoluto queda recortado.
				const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
				menuPos = `top:${r.bottom + 4}px;right:${window.innerWidth - r.right}px`;
			}}
		>
			<summary class="btn btn-sm list-none" aria-label={name}>{label}</summary>
			<div style={menuPos} class="fixed z-10 flex w-52 flex-col gap-1 rounded-md border border-slate-200 bg-white p-1 shadow-lg">
				{@render items()}
			</div>
		</details>
{/snippet}

{#snippet compactItems()}{@render secondary()}{@render remove_()}{/snippet}
{#snippet moreItems()}{@render more?.()}{@render remove_()}{/snippet}

{#if compact}
	<div class="flex items-center gap-1">
		{@render primary()}
		{#if power || allocate}{@render dropdown('⋯', t('vm.moreActions', { name: vmLabel(vm) }), compactItems)}{/if}
	</div>
{:else}
	<div class="flex flex-wrap gap-1">
		{@render primary()}
		{@render secondary()}
		{#if more || (allocate && !vm.protection)}{@render dropdown(`${t('vm.more')} ▾`, t('vm.moreActions', { name: vmLabel(vm) }), moreItems)}{/if}
	</div>
{/if}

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
