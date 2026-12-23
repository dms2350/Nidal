<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type NodeEntry, type NodeView } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { pick } from '#lib/chart.ts';
	import { formatBytes, formatPct, formatQemu } from '#lib/format.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { can } from '#lib/session.svelte.ts';
	import { i18n, t } from '#lib/i18n/index.svelte.ts';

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
		['stopped', 'dash.stopped', 'bg-slate-400'],
		['error', 'dash.error', 'bg-red-500']
	] as const;
	let c = $derived(node?.counters);
	let memUsed = $derived(c ? c.mem_total - c.mem_available : 0);
	let diskUsed = $derived(c ? c.disk_total - c.disk_available : 0);
	let memPct = $derived(c && c.mem_total ? (memUsed / c.mem_total) * 100 : 0);
	let diskPct = $derived(c && c.disk_total ? (diskUsed / c.disk_total) * 100 : 0);
	let cpuNow = $derived(metrics.host.at(-1)?.cpu_pct);
	let total = $derived(node ? Object.values(node.instances).reduce((a, b) => a + b, 0) : 0);
</script>

<svelte:head><title>{t('nav.dashboard')} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-baseline gap-x-4">
	<h1>{t('nav.dashboard')}</h1>
	{#if node}<p class="text-sm text-slate-600">{node.info.hostname} · {formatQemu(node.info.qemu_version)} · kernel {node.info.kernel}</p>{/if}
</div>
<ErrorBanner message={error} />
{#each nodes as n (n.id)}
	{#if n.low_disk}<p class="mt-2 rounded bg-amber-100 px-3 py-2 text-sm text-amber-900">{t('dash.lowDisk', { name: n.name })}</p>{/if}
	{#if n.low_memory}<p class="mt-2 rounded bg-amber-100 px-3 py-2 text-sm text-amber-900">{t('dash.lowMemory', { name: n.name })}</p>{/if}
{/each}
{#if !can('Sys.Audit')}
	<p class="card">{t('dash.noPerm')} <a class="link" href="/vms">{t('dash.goVms')}</a>.</p>
{/if}
{#if node && c}
	<section aria-label={t('dash.node')} class="mt-3 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">CPU</h2>
			<p class="stat-value">{cpuNow === undefined ? '–' : formatPct(cpuNow)}</p>
			<UsageBar pct={cpuNow ?? 0} label={t('dash.cpuUse')} />
			<p class="text-xs text-slate-600">{node.info.cpus} CPU · {t('dash.load')} {c.load1.toLocaleString(i18n.lang, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}</p>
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
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">{t('vms.title')}</h2>
			<p class="stat-value">{total}</p>
			<ul class="text-xs text-slate-600">
				{#each STATES as [key, label, dot] (key)}
					<li class="flex items-center gap-1.5"><span class="h-1.5 w-1.5 rounded-full {dot}" aria-hidden="true"></span>{t(label)}: <strong>{node.instances[key] ?? 0}</strong></li>
				{/each}
			</ul>
		</div>
	</section>
{/if}

{#if can('Sys.Audit')}
<section aria-label={t('dash.charts')} class="mt-4 grid gap-4 lg:grid-cols-2">
	<div class="card">
		<Chart title={t('dash.nodeCpu')} unit="pct" series={[{ label: 'CPU', samples: pick(metrics.host, (p) => p.cpu_pct) }]} />
	</div>
	<div class="card">
		<Chart
			title={t('dash.nodeMem')}
			unit="bytes"
			max={c?.mem_total}
			series={[{ label: t('dash.used'), color: 'violet', samples: pick(metrics.host, (p) => p.mem_used_bytes) }]}
		/>
	</div>
</section>
<p class="mt-2 text-xs text-slate-600" role="status">
	{metrics.live ? t('dash.live') : t('dash.notLive')}
</p>
{/if}
