<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { api, errorText, type Instance, type NodeEntry, type ObservedState } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatIp, formatPct, formatRam, vmLabel } from '#lib/format.ts';
	import Icon from '#lib/components/Icon.svelte';
	import Tag from '#lib/components/Tag.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateBadge, { dot, label } from '#lib/components/StateBadge.svelte';
	import BulkBar from '#lib/components/BulkBar.svelte';
	import VmActions from '#lib/components/VmActions.svelte';
	import { can } from '#lib/session.svelte.ts';

	let all = $state<Instance[]>([]);
	// Desde el menú de un nodo (`?node=`) solo sus VMs.
	let node = $derived(page.url.searchParams.get('node'));
	let here = $derived(node ? all.filter((v) => v.node === node) : all);
	let text = $state('');
	let status = $state('');
	let tag = $state('');
	let tags = $derived([...new Set(here.flatMap((v) => v.tags))].sort());
	let vms = $derived(
		here.filter((v) => (!text || vmLabel(v).includes(text.trim().toLowerCase())) && (!status || v.observed_state === status) && (!tag || v.tags.includes(tag)))
	);
	let marked = $state<Record<string, boolean>>({});
	// Solo cuentan las que están a la vista: una marcada que un filtro oculta no recibe ninguna acción.
	let chosen = $derived(vms.filter((v) => marked[v.id]));
	let bulkable = $derived(all.some((v) => can('VM.PowerMgmt', v.id)));
	let nodes = $state<NodeEntry[]>([]);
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
		if (can('Sys.Audit')) api<NodeEntry[]>('GET', '/api/nodes').then((n) => (nodes = n), () => {});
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
	{#if can('VM.Allocate')}<div class="flex flex-wrap gap-2"><a href="/vms/new" class="btn btn-primary">{t('nav.createVm')}</a><a href="/containers/new" class="btn">{t('ct.create')}</a></div>{/if}
</div>
<ErrorBanner message={error ?? loadError} />
{#if loaded && here.length === 0}
	<div class="card empty mt-3">
		<p>{t('vms.empty')}</p>
		{#if can('VM.Allocate')}<a href="/vms/new" class="btn btn-primary">{t('nav.createVm')}</a>{/if}
	</div>
{:else if loaded}
	<div class="mt-3 flex flex-wrap items-end gap-2">
		<label class="text-sm">{t('col.name')}<input type="search" class="input mt-1" bind:value={text} /></label>
		<label class="text-sm">
			{t('col.state')}
			<select class="input mt-1" bind:value={status}>
				<option value="">{t('vms.any')}</option>
				{#each Object.keys(dot) as s (s)}<option value={s}>{label(s as ObservedState)}</option>{/each}
			</select>
		</label>
		{#if tags.length}
			<label class="text-sm">
				{t('vms.tag')}
				<select class="input mt-1" bind:value={tag}>
					<option value="">{t('vms.any')}</option>
					{#each tags as x (x)}<option value={x}>{x}</option>{/each}
				</select>
			</label>
		{/if}
	</div>
	{#if bulkable}<BulkBar {chosen} {nodes} onrun={() => (marked = {})} />{/if}
	<div class="card table-wrap mt-3">
		<table>
			<thead>
				<tr>
					{#if bulkable}
						<th class="w-8"
							><input
								type="checkbox"
								aria-label={t('bulk.all')}
								checked={chosen.length > 0 && chosen.length === vms.length}
								indeterminate={chosen.length > 0 && chosen.length < vms.length}
								onchange={(e) => (marked = e.currentTarget.checked ? Object.fromEntries(vms.map((v) => [v.id, true])) : {})}
							/></th
						>
					{/if}
					<th>{t('col.name')}</th><th>{t('col.state')}</th><th>IP</th><th>vCPU</th><th>RAM</th><th>{t('col.image')}</th>{#if multi}<th>{t('col.node')}</th>{/if}<th>CPU</th><th>{t('col.actions')}</th>
				</tr>
			</thead>
			<tbody>
				{#each vms as vm (vm.id)}
					<tr>
						{#if bulkable}<td><input type="checkbox" aria-label={t('bulk.pick', { name: vmLabel(vm) })} bind:checked={marked[vm.id]} /></td>{/if}
						<td><a class="link" href="/vms/{vm.id}">{vmLabel(vm)}</a>{#if vm.container}<span class="ml-1 inline-block align-middle" title={t('ct.container')}><Icon name="box" size={14} /><span class="sr-only">{t('ct.container')}</span></span>{/if}{#each vm.tags as tag (tag)}<span class="ml-1"><Tag {tag} /></span>{/each}</td>
						<td><StateBadge state={vm.observed_state} /></td>
						<td>{formatIp(vm)}</td>
						<td>{vm.vcpus}</td>
						<td>{formatRam(vm.memory_mb)}</td>
						<td>{vm.image.replace(/\.ct$/, '')}</td>
						{#if multi}<td>{vm.node}</td>{/if}
						<td class="w-32">
							{#if metrics.vms[vm.id]?.length && vm.observed_state === 'running'}
								{@const cpu = metrics.vms[vm.id].at(-1)!.cpu_pct}
								<span class="block text-xs tabular-nums">{formatPct(cpu)}</span>
								<UsageBar pct={cpu} label={t('vms.cpuOf', { name: vmLabel(vm) })} />
							{:else}<span class="text-slate-500">–</span>{/if}
						</td>
						<td><VmActions compact {vm} onchange={() => { error = null; load(); }} onerror={(m) => (error = m)} /></td>
					</tr>
				{:else}
					<tr><td colspan="10" class="text-slate-600">{t('vms.noMatch')}</td></tr>
				{/each}
			</tbody>
		</table>
	</div>
{/if}
