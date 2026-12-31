<script lang="ts">
	import { i18n, t } from '#lib/i18n/index.svelte.ts';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, errorText, type ImageView, type Instance, type NodeEntry, type NodeView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import NodeCharts from '#lib/components/NodeCharts.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct, formatQemu, formatRam, formatUptime, vmLabel } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';

	let id = $derived(page.params.id ?? '');
	let node = $state<NodeView>();
	/** Su último uso medido: el % de CPU sale de dos muestras. */
	let usage = $state<NodeEntry['usage']>(null);
	let vms = $state<Instance[]>([]);
	let images = $state<ImageView[]>([]);
	let error = $state<string | null>(null);

	async function load() {
		try {
			node = await api<NodeView>('GET', `/api/nodes/${encodeURIComponent(id)}`);
			usage = (await api<NodeEntry[]>('GET', '/api/nodes')).find((n) => n.id === id)?.usage ?? null;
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
	let swapUsed = $derived(c ? (c.swap_total ?? 0) - (c.swap_free ?? 0) : 0);
	const load2 = (n: number | undefined) => (n ?? 0).toLocaleString(i18n.lang, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
	let diskPct = $derived(c && c.disk_total ? (diskUsed / c.disk_total) * 100 : 0);
</script>

<svelte:head><title>{t('tree.node', { name: id })} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-baseline gap-x-4">
	<h1>{t('tree.node', { name: id })}</h1>
	{#if node}<p class="text-sm text-slate-600">{node.info.hostname}</p>{/if}
	{#if node?.info.watchdog}
		<p class="text-sm {node.info.watchdog === 'failed' ? 'text-red-700' : 'text-slate-600'}">Watchdog: {t(`node.watchdog.${node.info.watchdog}`)}</p>
	{/if}
</div>
<ErrorBanner message={error} />

{#if node && c}
	<section aria-label={t('node.summary')} class="mt-3 grid gap-3 sm:grid-cols-3">
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">CPU</h2>
			<p class="stat-value">{usage ? formatPct(usage.cpu_pct) : '–'}</p>
			<UsageBar pct={usage?.cpu_pct ?? 0} label={t('dash.cpuUse')} />
			<p class="text-xs text-slate-600">{t('dash.ofCpus', { n: node.info.cpus })} · {t('dash.load')} {[c.load1, c.load5, c.load15].map(load2).join(' / ')}{#if usage} · {t('node.iowait')}: {formatPct(usage.io_pct)}{/if}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('dash.memory')}</h2>
			<p class="stat-value">{formatBytes(memUsed)}</p>
			<UsageBar pct={memPct} label={t('dash.memUse')} />
			<p class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(c.mem_total), pct: formatPct(memPct) })}{#if c.swap_total}{' · '}{t('node.swapUse', { used: formatBytes(swapUsed), total: formatBytes(c.swap_total) })}{/if}</p>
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
	{#if c.pressure}
		<section class="card mt-3" aria-labelledby="psi-h">
			<h2 id="psi-h">{t('psi.title')}</h2>
			<p class="text-xs text-slate-600">{t('psi.help')}</p>
			<div class="mt-2 grid gap-3 sm:grid-cols-3">
				{#each [['CPU', c.pressure.cpu, null], [t('col.disk'), c.pressure.io, c.pressure.io_full], [t('dash.memory'), c.pressure.memory, c.pressure.memory_full]] as const as [name, some, full] (name)}
					<div>
						<p class="flex justify-between text-sm"><span>{name}</span><span class={some >= 20 ? 'font-medium text-amber-800' : ''}>{formatPct(some)}</span></p>
						<UsageBar pct={some} label={`${t('psi.title')}: ${name}`} />
						{#if full !== null}<p class="text-xs text-slate-600">{t('psi.full', { pct: formatPct(full) })}</p>{/if}
					</div>
				{/each}
			</div>
		</section>
	{/if}
	<section class="card mt-3" aria-labelledby="host-h">
		<h2 id="host-h">{t('node.host')}</h2>
		<dl class="mt-2 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			{#if c.uptime_secs}<dt class="text-slate-600">{t('nodes.uptime')}</dt><dd>{formatUptime(c.uptime_secs)}</dd>{/if}
			{#if node.info.cpu_model}<dt class="text-slate-600">{t('node.cpuModel')}</dt><dd>{node.info.cpu_model}{#if (node.info.sockets ?? 0) > 1}{' '}({t('node.sockets', { n: node.info.sockets })}){/if}</dd>{/if}
			{#if node.info.uefi != null}<dt class="text-slate-600">{t('node.boot')}</dt><dd>{node.info.uefi ? 'UEFI' : 'BIOS'}</dd>{/if}
			<dt class="text-slate-600">Kernel</dt><dd>{node.info.kernel}</dd>
			<dt class="text-slate-600">QEMU</dt><dd>{formatQemu(node.info.qemu_version)}</dd>
			<dt class="text-slate-600">Nidal</dt><dd>{node.info.agent_version}</dd>
		</dl>
	</section>
	<NodeCharts {id} memTotal={c.mem_total} onerror={(m) => (error = m)} />
{/if}

<section class="card table-wrap mt-4" aria-labelledby="vms-h">
	<h2 id="vms-h">{t('vms.title')}</h2>
	{#if vms.length}
		<table>
			<thead><tr><th>{t('col.name')}</th><th>{t('col.state')}</th><th>vCPU</th><th>RAM</th></tr></thead>
			<tbody>
				{#each vms as vm (vm.id)}
					<tr>
						<td><a class="link" href="/vms/{vm.id}">{vmLabel(vm)}</a></td>
						<td><StateBadge state={vm.observed_state} /></td>
						<td>{vm.vcpus}</td>
						<td>{formatRam(vm.memory_mb)}</td>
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
						<tr><td>{img.name}</td><td>{img.format === 'iso' ? 'ISO' : img.format === 'container' ? t('ct.template') : 'qcow2'}</td><td>{formatBytes(img.size_bytes)}</td></tr>
					{/each}
				</tbody>
			</table>
		{:else}
			<p class="text-sm text-slate-600">{t('node.noImages')}</p>
		{/if}
	</section>
{/if}
