<script lang="ts">
	import Actions from './Actions.svelte';
	import type { Instance, NodeEntry } from '#lib/api/client.ts';
	import { applies, POWER_ICONS, type BulkAction } from '#lib/bulk.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { bulk } from '#lib/stores/bulk.svelte.ts';
	import { vmLabel } from '#lib/format.ts';

	/** `chosen`: las marcadas que están a la vista; lo oculto por un filtro no se toca nunca. */
	let { chosen, nodes, onrun }: { chosen: Instance[]; nodes: NodeEntry[]; onrun: () => void } = $props();

	const POWER = ['start', 'stop', 'reboot', 'pause', 'resume', 'hibernate', 'reset'] as const;
	let dialog = $state<HTMLDialogElement>();
	let action = $state<BulkAction>('stop');
	let force = $state(false);
	let target = $state('');

	const list = (a: BulkAction) => chosen.filter((v) => applies(a, v, target) && can(a === 'migrate' ? 'VM.Allocate' : 'VM.PowerMgmt', v.id));
	let going = $derived(list(action));

	function run(a: BulkAction) {
		const vms = list(a);
		dialog?.close();
		bulk.run(a, vms, { force, node: target });
		onrun();
	}
	function ask(a: BulkAction) {
		// Lo demás se confirma con la lista delante; encender y reanudar no cortan nada.
		if (a === 'start' || a === 'resume') return run(a);
		action = a;
		force = false;
		target = '';
		dialog?.showModal();
	}
</script>

<div class="mt-3 flex flex-wrap items-center gap-2 text-sm" role="group" aria-label={t('bulk.label')}>
	<span class="text-slate-600">{t('bulk.selected', { n: chosen.length })}</span>
	<Actions
		of={t('bulk.label')}
		items={[
			...POWER.map((a) => {
				const n = list(a).length;
				return { icon: POWER_ICONS[a], label: `${t(`vm.${a}`)} (${n})`, disabled: !n, run: () => ask(a) };
			}),
			nodes.length > 1 && can('VM.Allocate') && { icon: 'move', label: `${t('tab.migrate')}…`, disabled: !chosen.length, run: () => ask('migrate') }
		]}
	/>
</div>

<dialog bind:this={dialog} class="m-auto w-full max-w-md rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="bulk-h">
	<form
		onsubmit={(e) => {
			e.preventDefault();
			run(action);
		}}
	>
		<h2 id="bulk-h">{action === 'migrate' ? t('tab.migrate') : t(`vm.${action}`)}</h2>
		{#if action === 'migrate'}
			<label class="mt-3 block text-sm">
				{t('bulk.target')}
				<select class="input mt-1" bind:value={target} required>
					<option value="" disabled>–</option>
					{#each nodes.filter((n) => n.online) as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
				</select>
			</label>
			<p class="mt-2 text-xs text-slate-600">{t('bulk.migrateHelp')}</p>
		{/if}
		{#if going.length}
			<ul class="thin-scroll my-3 max-h-48 list-disc overflow-y-auto pl-5 text-sm">
				{#each going as v (v.id)}<li>{vmLabel(v)}</li>{/each}
			</ul>
		{:else if action !== 'migrate' || target}
			<p class="my-3 text-sm">{t('bulk.none')}</p>
		{/if}
		{#if action === 'hibernate'}<p class="mb-3 text-sm">{t('vm.hibernateHelp')}</p>{/if}
		{#if action === 'reset'}<p class="mb-3 text-sm">{t('bulk.resetHelp')}</p>{/if}
		{#if action === 'stop' || action === 'reboot'}
			<label class="flex items-start gap-2 text-sm"><input type="checkbox" class="mt-1" bind:checked={force} />{t('bulk.force')}</label>
		{/if}
		<div class="mt-3 flex justify-end gap-2">
			<button type="button" class="btn" onclick={() => dialog?.close()}>{t('common.cancel')}</button>
			<button class="btn {force || action === 'reset' ? 'btn-danger' : 'btn-primary'}" disabled={!going.length}>{action === 'migrate' ? t('tab.migrate') : t(`vm.${action}`)} ({going.length})</button>
		</div>
	</form>
</dialog>
