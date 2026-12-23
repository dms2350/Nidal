<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, ApiError, errorText, type Instance } from '#lib/api/client.ts';
	import { can } from '#lib/session.svelte.ts';

	let {
		vm,
		onchange,
		ondeleted,
		onerror,
		compact = false
	}: {
		vm: Instance;
		/** Tras una acción que cambia el estado: la página recarga. */
		onchange: () => void;
		ondeleted?: () => void;
		onerror: (message: string) => void;
		/** En tablas: una acción principal y el resto en un menú. */
		compact?: boolean;
	} = $props();

	let busy = $state(false);
	let forceDialog = $state<HTMLDialogElement>();
	let deleteDialog = $state<HTMLDialogElement>();
	let menu = $state<HTMLDetailsElement>();
	let menuPos = $state('');
	let typed = $state('');

	let st = $derived(vm.observed_state);
	let alive = $derived(st === 'running' || st === 'paused');
	let power = $derived(can('VM.PowerMgmt', vm.id));
	let allocate = $derived(can('VM.Allocate', vm.id));
	const path = (action: string) => `/api/instances/${vm.id}/${action}`;

	async function run(action: string, body?: unknown) {
		busy = true;
		try {
			await api('POST', path(action), body);
			onchange();
		} catch (e) {
			// El invitado no se apagó a tiempo: se ofrece cortar la corriente.
			if (action === 'stop' && e instanceof ApiError && e.status === 409) forceDialog?.showModal();
			else onerror(errorText(e));
		} finally {
			busy = false;
		}
	}

	async function forceStop() {
		forceDialog?.close();
		await run('stop', { force: true });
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
	{#if power && st === 'stopped' && !vm.template}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('start')}>{t('vm.start')}</button>
	{:else if power && st === 'running'}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('stop')}>{t('vm.stop')}</button>
	{:else if power && st === 'paused'}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('resume')}>{t('vm.resume')}</button>
	{/if}
{/snippet}

{#snippet secondary()}
	{#if power && st === 'running'}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => run('pause')}>{t('vm.pause')}</button>
	{/if}
	{#if power && alive}
		<button type="button" class="btn btn-sm" disabled={busy} onclick={() => confirm(t('vm.confirmForce', { name: vm.name })) && forceStop()}>{t('vm.forceStop')}</button>
	{/if}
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
		if (menu?.open && !menu.contains(e.target as Node)) menu.open = false;
	}}
	onkeydown={(e) => {
		if (e.key === 'Escape' && menu?.open) menu.open = false;
	}}
	onscroll={() => menu?.open && (menu.open = false)}
	onresize={() => menu?.open && (menu.open = false)}
/>

{#if compact}
	<div class="flex items-center gap-1">
		{@render primary()}
		{#if power || allocate}
		<details
			bind:this={menu}
			ontoggle={(e) => {
				// Fijo a la ventana: dentro de la tabla (overflow) un menú absoluto queda recortado.
				const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
				menuPos = `top:${r.bottom + 4}px;right:${window.innerWidth - r.right}px`;
			}}
		>
			<summary class="btn btn-sm list-none" aria-label={t('vm.moreActions', { name: vm.name })}>⋯</summary>
			<div style={menuPos} class="fixed z-10 flex w-40 flex-col gap-1 rounded-md border border-slate-200 bg-white p-1 shadow-lg">
				{@render secondary()}
			</div>
		</details>
		{/if}
	</div>
{:else}
	<div class="flex flex-wrap gap-1">
		{@render primary()}
		{@render secondary()}
	</div>
{/if}

<dialog bind:this={forceDialog} class="m-auto max-w-sm rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="force-{vm.id}">
	<h2 id="force-{vm.id}">{t('vm.noShutdown')}</h2>
	<p class="my-3 text-sm">{t('vm.noShutdownText', { name: vm.name })}</p>
	<div class="flex justify-end gap-2">
		<button type="button" class="btn" onclick={() => forceDialog?.close()}>{t('common.cancel')}</button>
		<button type="button" class="btn btn-danger" onclick={forceStop}>{t('vm.force')}</button>
	</div>
</dialog>

<dialog bind:this={deleteDialog} class="m-auto max-w-sm rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="del-{vm.id}">
	<form
		onsubmit={(e) => {
			e.preventDefault();
			remove();
		}}
	>
		<h2 id="del-{vm.id}">{t('vm.deleteTitle', { name: vm.name })}</h2>
		<p class="my-3 text-sm">{t('vm.deleteText')}</p>
		<label for="confirm-{vm.id}" class="sr-only">{t('vm.nameLabel')}</label>
		<input id="confirm-{vm.id}" class="input" bind:value={typed} autocomplete="off" />
		<div class="mt-3 flex justify-end gap-2">
			<button type="button" class="btn" onclick={() => deleteDialog?.close()}>{t('common.cancel')}</button>
			<button class="btn btn-danger" disabled={typed !== vm.name || busy}>{t('common.delete')}</button>
		</div>
	</form>
</dialog>
