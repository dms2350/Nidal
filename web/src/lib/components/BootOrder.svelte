<script lang="ts">
	import { untrack } from 'svelte';
	import Actions from './Actions.svelte';
	import type { Instance } from '#lib/api/client.ts';
	import { bootOrder } from '#lib/boot.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { vm, save }: { vm: Instance; save: (order: string[]) => Promise<boolean> } = $props();

	let order = $state(untrack(() => bootOrder(vm)));
	let busy = $state(false);
	let saved = $state(false);
	let off = $derived(vm.observed_state === 'stopped');

	function label(device: string): string {
		const slot = Number(device.replace(/\D+/, ''));
		if (device.startsWith('cd')) return `CD ${slot} · ${vm.cdroms[slot] ?? t('vmd.empty')}`;
		if (device.startsWith('net')) return `${t('hw.nic', { slot })} · ${slot ? vm.extra_nics.find((n) => n.slot === slot)?.network : vm.network}`;
		return `${t('hw.disk', { slot })} · ${slot ? vm.data_disks.find((d) => d.slot === slot)?.size_gb : vm.disk_gb} GB`;
	}

	function up(i: number) {
		[order[i - 1], order[i]] = [order[i], order[i - 1]];
		saved = false;
	}

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		saved = await save(order);
		busy = false;
	}
</script>

<section class="card mt-4" aria-labelledby="boot-h">
	<h2 id="boot-h">{t('boot.title')}</h2>
	<form class="mt-2 grid gap-3 text-sm" onsubmit={submit}>
		<ol class="grid gap-1">
			{#each order as device, i (device)}
				<li class="flex items-center gap-2">
					<span class="w-5 text-right text-slate-600">{i + 1}</span>
					<Actions of={label(device)} items={[{ icon: 'up', label: t('actions.up'), name: t('boot.up', { device: label(device) }), disabled: !off || i === 0, run: () => up(i) }]} />
					{label(device)}
				</li>
			{/each}
		</ol>
		<p class="text-xs text-slate-600">{t(off ? 'boot.help' : 'hw.needsOff')}</p>
		<div class="flex items-center gap-3">
			<button class="btn btn-primary" disabled={!off || busy}>{t('common.save')}</button>
			{#if saved}<span class="text-emerald-800" role="status">{t('common.ok')}</span>{/if}
		</div>
	</form>
</section>
