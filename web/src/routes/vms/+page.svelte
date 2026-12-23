<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { api, errorText, type Instance } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatIp, formatPct } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import VmActions from '#lib/components/VmActions.svelte';
	import { can } from '#lib/session.svelte.ts';

	let all = $state<Instance[]>([]);
	// Desde el menú de un nodo (`?node=`) solo sus VMs.
	let node = $derived(page.url.searchParams.get('node'));
	let vms = $derived(node ? all.filter((v) => v.node === node) : all);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	/** Fallo de la recarga periódica, aparte: si no, cada recarga borraría el error de la última acción. */
	let loadError = $state<string | null>(null);
	// La columna de nodo solo tiene sentido con VMs fuera del nodo local.
	let multi = $derived(vms.some((v) => v.node !== 'local'));

	async function load() {
		try {
			all = await api<Instance[]>('GET', '/api/instances');
			all.forEach((v) => metrics.loadVm(v.id));
			loadError = null;
		} catch (e) {
			loadError = errorText(e);
		}
		loaded = true;
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 5000);
		metrics.start();
		return () => {
			clearInterval(timer);
			metrics.stop();
		};
	});
</script>

<svelte:head><title>VMs · Nidal</title></svelte:head>

<div class="mb-4 flex items-center justify-between gap-2">
	<h1>{t('vms.title')}</h1>
	{#if can('VM.Allocate')}<a href="/vms/new" class="btn btn-primary">{t('nav.createVm')}</a>{/if}
</div>
<ErrorBanner message={error ?? loadError} />
{#if loaded && vms.length === 0}
	<div class="card empty mt-3">
		<p>{t('vms.empty')}</p>
		{#if can('VM.Allocate')}<a href="/vms/new" class="btn btn-primary">{t('nav.createVm')}</a>{/if}
	</div>
{:else}
	<div class="card table-wrap mt-3">
		<table>
			<thead>
				<tr>
					<th>{t('col.name')}</th><th>{t('col.state')}</th><th>IP</th><th>vCPU</th><th>RAM</th><th>{t('col.image')}</th>{#if multi}<th>{t('col.node')}</th>{/if}<th>CPU</th><th>{t('col.actions')}</th>
				</tr>
			</thead>
			<tbody>
				{#each vms as vm (vm.id)}
					<tr>
						<td><a class="link" href="/vms/{vm.id}">{vm.name}</a>{#each vm.tags as tag (tag)}<span class="ml-1 rounded bg-slate-100 px-1.5 py-0.5 text-xs text-slate-700">{tag}</span>{/each}</td>
						<td><StateBadge state={vm.observed_state} /></td>
						<td>{formatIp(vm)}</td>
						<td>{vm.vcpus}</td>
						<td>{vm.memory_mb} MiB</td>
						<td>{vm.image}</td>
						{#if multi}<td>{vm.node}</td>{/if}
						<td class="w-32">
							{#if metrics.vms[vm.id]?.length && vm.observed_state === 'running'}
								{@const cpu = metrics.vms[vm.id].at(-1)!.cpu_pct}
								<span class="block text-xs tabular-nums">{formatPct(cpu)}</span>
								<UsageBar pct={cpu} label={t('vms.cpuOf', { name: vm.name })} />
							{:else}<span class="text-slate-500">–</span>{/if}
						</td>
						<td><VmActions compact {vm} onchange={() => { error = null; load(); }} onerror={(m) => (error = m)} /></td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
{/if}
