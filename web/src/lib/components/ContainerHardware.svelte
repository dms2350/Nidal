<script lang="ts">
	import { untrack } from 'svelte';
	import { api, ApiError, errorText, type Instance, type NetworkView } from '#lib/api/client.ts';
	import { buildConfig, configForm } from '#lib/container.ts';
	import { toGb, toMb } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import ContainerFields from '#lib/components/ContainerFields.svelte';

	/** Recursos, red y opciones de un contenedor. */
	let { vm, networks, onchange, onerror }: { vm: Instance; networks: NetworkView[]; onchange: () => Promise<void>; onerror: (message: string | null) => void } = $props();

	let off = $derived(vm.observed_state === 'stopped');
	// Copia para editar: no la pisa la recarga de cada 5 s.
	const fresh = () => ({
		vcpus: vm.vcpus,
		memoryGb: toGb(vm.memory_mb),
		diskGb: vm.disk_gb,
		cpuLimit: vm.cpu_limit ?? null,
		config: configForm(vm.container!),
		network: vm.network,
		ip: vm.ip_source === 'static' ? `${vm.ip}/${vm.ip_prefix}` : '',
		gateway: vm.ip_source === 'static' ? (vm.gateway ?? '') : '',
		connected: !vm.nic_link_down,
		rate: vm.nic_rate_mbit ?? null
	});
	let f = $state(untrack(fresh));
	let fields = $state<Record<string, string>>({});
	let busy = $state(false);
	let saved = $state<'res' | 'net' | null>(null);
	let bridged = $derived(networks.find((n) => n.name === f.network)?.kind === 'bridge');

	async function save(e: SubmitEvent, what: 'res' | 'net') {
		e.preventDefault();
		busy = true;
		saved = null;
		fields = {};
		onerror(null);
		const base = `/api/instances/${vm.id}`;
		try {
			if (what === 'res')
				await api('PATCH', base, {
					vcpus: f.vcpus,
					memory_mb: toMb(f.memoryGb),
					disk_gb: f.diskGb,
					// Sin cambios no se manda: en marcha volvería a aplicarlo.
					cpu_limit: f.cpuLimit === (vm.cpu_limit ?? null) ? undefined : (f.cpuLimit ?? 0),
					container: { ...vm.container, swap_mb: toMb(f.config.swapGb) }
				});
			else {
				await api('PATCH', `${base}/nics/0`, {
					network: f.network,
					ip: (bridged && f.ip.trim()) || null,
					gateway: (bridged && f.gateway.trim()) || null,
					link_down: !f.connected,
					rate_mbit: f.rate ?? 0
				});
				await api('PATCH', base, { container: { ...buildConfig(f.config), swap_mb: vm.container!.swap_mb } });
			}
			saved = what;
			await onchange();
		} catch (err) {
			if (err instanceof ApiError) fields = Object.fromEntries(err.fields.map((x) => [x.field, x.message]));
			onerror(errorText(err));
		} finally {
			busy = false;
		}
	}
</script>

<section class="card mt-4" aria-labelledby="res-h">
	<h2 id="res-h">{t('bk.resources')}</h2>
	<form class="mt-2 grid gap-3" onsubmit={(e) => save(e, 'res')}>
		<div class="grid max-w-xl grid-cols-2 gap-3 text-sm sm:grid-cols-3">
			<label>CPU<input type="number" class="input mt-1" min="1" max="64" required bind:value={f.vcpus} /></label>
			<label>RAM (GB)<input type="number" class="input mt-1" min="0.0625" max="256" step="any" required bind:value={f.memoryGb} /></label>
			<label>{t('ct.swap')}<input type="number" class="input mt-1" min="0" max="256" step="any" required bind:value={f.config.swapGb} /></label>
			<label>{t('new.diskGib')}<input type="number" class="input mt-1" min={vm.disk_gb} max="2048" required disabled={!off} title={off ? undefined : t('ct.diskOff')} bind:value={f.diskGb} /></label>
			<label>{t('hw.cpuLimit')} (%)<input type="number" class="input mt-1" min="10" max="6400" placeholder={t('hw.noLimit')} bind:value={f.cpuLimit} /></label>
		</div>
		<p class="text-sm text-slate-600">{t('ct.liveHelp')}</p>
		<div class="flex items-center gap-3">
			<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
			{#if saved === 'res'}<span class="text-sm text-emerald-800" role="status">{t('vmd.saved')}</span>{/if}
		</div>
	</form>
</section>

<section class="card mt-4" aria-labelledby="net-h">
	<h2 id="net-h">{t('new.network')}</h2>
	<form class="mt-2 grid max-w-xl gap-3" onsubmit={(e) => save(e, 'net')}>
		<div class="grid gap-3 text-sm sm:grid-cols-2">
			<label>{t('new.network')}<select class="input mt-1" bind:value={f.network}>{#each networks as n (n.name)}<option value={n.name}>{n.name}</option>{/each}</select></label>
			<label>{t('hw.rate')}<input type="number" class="input mt-1" min="1" max="100000" placeholder={t('hw.noLimit')} bind:value={f.rate} /></label>
			{#if bridged}
				<label>{t('ct.ip')}<input class="input mt-1 font-mono" placeholder={t('ct.dhcp')} bind:value={f.ip} aria-invalid={!!fields.ip} /></label>
				<label>{t('new.gateway')}<input class="input mt-1 font-mono" placeholder="192.168.1.1" bind:value={f.gateway} aria-invalid={!!fields.gateway} /></label>
			{/if}
		</div>
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={f.connected} /> {t('hw.connected')}</label>
		<ContainerFields bind:config={f.config} problem={(x) => fields[x]} />
		<p class="text-sm text-slate-600">{t('ct.restartHelp')}</p>
		<div class="flex items-center gap-3">
			<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
			{#if saved === 'net'}<span class="text-sm text-emerald-800" role="status">{t('vmd.saved')}</span>{/if}
		</div>
	</form>
</section>
