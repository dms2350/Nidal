<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type NodeEntry, type NodeView } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { pick } from '#lib/chart.ts';
	import { formatBytes, formatPct, formatQemu } from '#lib/format.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import NodesTable from '#lib/components/NodesTable.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { health, sumUsage } from '#lib/cluster.ts';
	import { can } from '#lib/session.svelte.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let node = $state<NodeView>();
	let nodes = $state<NodeEntry[]>([]);
	let error = $state<string | null>(null);

	async function load() {
		if (!can('Sys.Audit')) return;
		try {
			node = await api<NodeView>('GET', '/api/node');
			nodes = await api<NodeEntry[]>('GET', '/api/nodes');
			error = null;
		} catch (e) {
			error = errorText(e);
		}
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 5000);
		if (can('Sys.Audit')) metrics.start();
		return () => {
			clearInterval(timer);
			if (can('Sys.Audit')) metrics.stop();
		};
	});

	const STATES = [
		['running', 'dash.running', 'bg-green-500'],
		['paused', 'dash.paused', 'bg-amber-500'],
		['hibernated', 'dash.hibernated', 'bg-indigo-500'],
		['stopped', 'dash.stopped', 'bg-slate-400'],
		['error', 'dash.error', 'bg-red-500']
	] as const;
	const HEALTH = {
		ok: ['dash.healthOk', 'bg-green-100 text-green-900', '✓'],
		warning: ['dash.healthWarning', 'bg-amber-100 text-amber-900', '!'],
		error: ['dash.healthError', 'bg-red-100 text-red-900', '✕']
	} as const;
	let sum = $derived(sumUsage(nodes));
	let memPct = $derived(sum.memTotal ? (sum.memUsed / sum.memTotal) * 100 : 0);
	let diskPct = $derived(sum.diskTotal ? (sum.diskUsed / sum.diskTotal) * 100 : 0);
	let status = $derived(HEALTH[health(nodes, node?.instances.error ?? 0)]);
	let online = $derived(nodes.filter((n) => n.online).length);
	let local = $derived(nodes.find((n) => n.id === 'local')?.name ?? '');
	let total = $derived(node ? Object.values(node.instances).reduce((a, b) => a + b, 0) : 0);
</script>

<svelte:head><title>{t('nav.dashboard')} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-baseline gap-x-4">
	<h1>{t('nav.dashboard')}</h1>
	{#if node && nodes.length === 1}<p class="text-sm text-slate-600">{node.info.hostname} · {formatQemu(node.info.qemu_version)} · kernel {node.info.kernel}</p>{/if}
</div>
<ErrorBanner message={error} />
{#each nodes as n (n.id)}
	{#if n.no_kvm}<p class="mt-2 rounded bg-red-100 px-3 py-2 text-sm text-red-900">{t('dash.noKvm', { name: n.name })}</p>{/if}
	{#if n.low_disk}<p class="mt-2 rounded bg-amber-100 px-3 py-2 text-sm text-amber-900">{t('dash.lowDisk', { name: n.name })}</p>{/if}
	{#if n.low_memory}<p class="mt-2 rounded bg-amber-100 px-3 py-2 text-sm text-amber-900">{t('dash.lowMemory', { name: n.name })}</p>{/if}
{/each}
{#if !can('Sys.Audit')}
	<p class="card">{t('dash.noPerm')} <a class="link" href="/vms">{t('dash.goVms')}</a>.</p>
{/if}
{#if node && nodes.length}
	<section aria-label={t('tree.datacenter')} class="mt-3 grid gap-3 sm:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-5">
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('dash.health')}</h2>
			<p class="flex items-center gap-2 text-lg font-semibold">
				<span class="grid h-8 w-8 shrink-0 place-items-center rounded-full {status[1]}" aria-hidden="true">{status[2]}</span>{t(status[0])}
			</p>
			<p class="text-xs text-slate-600">{t('dash.nodesOnline')}: <strong>{online}</strong> · {t('dash.nodesDown')}: <strong>{nodes.length - online}</strong></p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">CPU</h2>
			<p class="stat-value">{sum.cpus ? formatPct(sum.cpu) : '–'}</p>
			<UsageBar pct={sum.cpu} label={t('dash.cpuUse')} />
			<p class="text-xs text-slate-600">{t('dash.ofCpus', { n: sum.cpus })}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('dash.memory')}</h2>
			<p class="stat-value">{sum.measured ? formatBytes(sum.memUsed) : '–'}</p>
			<UsageBar pct={memPct} label={t('dash.memUse')} />
			<p class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(sum.memTotal), pct: formatPct(memPct) })}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('dash.disk')}</h2>
			<p class="stat-value">{sum.measured ? formatBytes(sum.diskUsed) : '–'}</p>
			<UsageBar pct={diskPct} label={t('dash.diskUse')} />
			<p class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(sum.diskTotal), pct: formatPct(diskPct) })}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('vms.title')}</h2>
			<p class="stat-value">{total}</p>
			<ul class="flex flex-wrap gap-x-3 text-xs text-slate-600">
				{#each STATES as [key, label, dot] (key)}
					<li class="flex items-center gap-1.5"><span class="h-1.5 w-1.5 rounded-full {dot}" aria-hidden="true"></span>{t(label)}: <strong>{node.instances[key] ?? 0}</strong></li>
				{/each}
			</ul>
		</div>
	</section>
	<section class="card table-wrap mt-4" aria-labelledby="nodes-h">
		<h2 id="nodes-h">{t('nav.nodes')}</h2>
		<NodesTable {nodes} />
	</section>
{/if}

{#if can('Sys.Audit')}
<section aria-label={t('dash.charts')} class="mt-4 grid gap-4 lg:grid-cols-2">
	<div class="card">
		<Chart title={t('dash.nodeCpu', { name: local })} unit="pct" series={[{ label: 'CPU', samples: pick(metrics.host, (p) => p.cpu_pct) }]} />
	</div>
	<div class="card">
		<Chart
			title={t('dash.nodeMem', { name: local })}
			unit="bytes"
			max={node?.counters.mem_total}
			series={[{ label: t('dash.used'), color: 'violet', samples: pick(metrics.host, (p) => p.mem_used_bytes) }]}
		/>
	</div>
</section>
<p class="mt-2 text-xs text-slate-600" role="status">
	{metrics.live ? t('dash.live') : t('dash.notLive')}
</p>
{/if}
