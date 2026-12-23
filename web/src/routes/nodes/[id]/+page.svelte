<script lang="ts">
	import { i18n, t } from '#lib/i18n/index.svelte.ts';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, errorText, type ImageView, type Instance, type NodeView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct, formatQemu } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';

	let id = $derived(page.params.id ?? '');
	let node = $state<NodeView>();
	let vms = $state<Instance[]>([]);
	let images = $state<ImageView[]>([]);
	let error = $state<string | null>(null);

	async function load() {
		try {
			node = await api<NodeView>('GET', `/api/nodes/${encodeURIComponent(id)}`);
			vms = (await api<Instance[]>('GET', '/api/instances')).filter((v) => v.node === id);
			if (can('Datastore.Audit')) images = (await api<ImageView[]>('GET', '/api/images')).filter((i) => i.nodes.includes(id));
			error = null;
		} catch (e) {
			error = errorText(e);
		}
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 10000);
		return () => clearInterval(timer);
	});

	let c = $derived(node?.counters);
	let memUsed = $derived(c ? c.mem_total - c.mem_available : 0);
	let diskUsed = $derived(c ? c.disk_total - c.disk_available : 0);
	let memPct = $derived(c && c.mem_total ? (memUsed / c.mem_total) * 100 : 0);
	let diskPct = $derived(c && c.disk_total ? (diskUsed / c.disk_total) * 100 : 0);
</script>

<svelte:head><title>{t('tree.node', { name: id })} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-baseline gap-x-4">
	<h1>{t('tree.node', { name: id })}</h1>
	{#if node}<p class="text-sm text-slate-600">{node.info.hostname} · {formatQemu(node.info.qemu_version)} · kernel {node.info.kernel}</p>{/if}
	{#if node?.info.watchdog}
		<p class="text-sm {node.info.watchdog === 'failed' ? 'text-red-700' : 'text-slate-600'}">Watchdog: {t(`node.watchdog.${node.info.watchdog}`)}</p>
	{/if}
</div>
<ErrorBanner message={error} />

{#if node && c}
	<section aria-label={t('node.summary')} class="mt-3 grid gap-3 sm:grid-cols-3">
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">CPU</h2>
			<p class="stat-value">{node.info.cpus}</p>
			<p class="text-xs text-slate-600">{t('dash.load')} {c.load1.toLocaleString(i18n.lang, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('dash.memory')}</h2>
			<p class="stat-value">{formatBytes(memUsed)}</p>
			<UsageBar pct={memPct} label={t('dash.memUse')} />
			<p class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(c.mem_total), pct: formatPct(memPct) })}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('dash.disk')}</h2>
			<p class="stat-value">{formatBytes(diskUsed)}</p>
			<UsageBar pct={diskPct} label={t('dash.diskUse')} />
			<p class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(c.disk_total), pct: formatPct(diskPct) })}</p>
		</div>
		{#each node.info.thin_pools ?? [] as p (p.name)}
			{@const pct = ((p.size - p.free) / p.size) * 100}
			<div class="card flex flex-col gap-1">
				<h2 class="stat-label">LVM-thin {p.name}</h2>
				<p class="stat-value">{formatBytes(p.size - p.free)}</p>
				<UsageBar {pct} label={t('node.poolUse', { name: p.name })} />
				<p class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(p.size), pct: formatPct(pct) })}</p>
			</div>
		{/each}
	</section>
{/if}

<section class="card table-wrap mt-4" aria-labelledby="vms-h">
	<h2 id="vms-h">{t('vms.title')}</h2>
	{#if vms.length}
		<table>
			<thead><tr><th>{t('col.name')}</th><th>{t('col.state')}</th><th>vCPU</th><th>RAM</th></tr></thead>
			<tbody>
				{#each vms as vm (vm.id)}
					<tr>
						<td><a class="link" href="/vms/{vm.id}">{vm.name}</a></td>
						<td><StateBadge state={vm.observed_state} /></td>
						<td>{vm.vcpus}</td>
						<td>{vm.memory_mb} MiB</td>
					</tr>
				{/each}
			</tbody>
		</table>
	{:else}
		<p class="text-sm text-slate-600">{t('node.noVms')}</p>
	{/if}
</section>

{#if can('Datastore.Audit')}
	<section class="card table-wrap mt-4" aria-labelledby="img-h">
		<h2 id="img-h">{t('nav.images')}</h2>
		{#if images.length}
			<table>
				<thead><tr><th>{t('col.name')}</th><th>{t('col.format')}</th><th>{t('col.size')}</th></tr></thead>
				<tbody>
					{#each images as img (img.name)}
						<tr><td>{img.name}</td><td>{img.format === 'iso' ? 'ISO' : 'qcow2'}</td><td>{formatBytes(img.size_bytes)}</td></tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<p class="text-sm text-slate-600">{t('node.noImages')}</p>
		{/if}
	</section>
{/if}
