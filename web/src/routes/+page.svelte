<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type NodeView } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { pick } from '#lib/chart.ts';
	import { formatBytes, formatPct, formatQemu } from '#lib/format.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { can } from '#lib/session.svelte.ts';

	let node = $state<NodeView>();
	let error = $state<string | null>(null);

	async function load() {
		if (!can('Sys.Audit')) return;
		try {
			node = await api<NodeView>('GET', '/api/node');
			error = null;
		} catch (e) {
			error = errorText(e);
		}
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

	const STATES = [
		['running', 'En marcha', 'bg-green-500'],
		['paused', 'Pausadas', 'bg-amber-500'],
		['stopped', 'Paradas', 'bg-slate-400'],
		['error', 'Con error', 'bg-red-500']
	] as const;
	let c = $derived(node?.counters);
	let memUsed = $derived(c ? c.mem_total - c.mem_available : 0);
	let diskUsed = $derived(c ? c.disk_total - c.disk_available : 0);
	let memPct = $derived(c && c.mem_total ? (memUsed / c.mem_total) * 100 : 0);
	let diskPct = $derived(c && c.disk_total ? (diskUsed / c.disk_total) * 100 : 0);
	let cpuNow = $derived(metrics.host.at(-1)?.cpu_pct);
	let total = $derived(node ? Object.values(node.instances).reduce((a, b) => a + b, 0) : 0);
</script>

<svelte:head><title>Panel · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-baseline gap-x-4">
	<h1>Panel</h1>
	{#if node}<p class="text-sm text-slate-600">{node.info.hostname} · {formatQemu(node.info.qemu_version)} · kernel {node.info.kernel}</p>{/if}
</div>
<ErrorBanner message={error} />
{#if !can('Sys.Audit')}
	<p class="card">Tu usuario no tiene permiso para ver el estado del nodo. <a class="link" href="/vms">Ve a tus máquinas virtuales</a>.</p>
{/if}
{#if node && c}
	<section aria-label="Nodo" class="mt-3 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">CPU</h2>
			<p class="stat-value">{cpuNow === undefined ? '–' : formatPct(cpuNow)}</p>
			<UsageBar pct={cpuNow ?? 0} label="Uso de CPU" />
			<p class="text-xs text-slate-600">{node.info.cpus} CPU · carga {c.load1.toFixed(2).replace('.', ',')}</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">Memoria</h2>
			<p class="stat-value">{formatBytes(memUsed)}</p>
			<UsageBar pct={memPct} label="Uso de memoria" />
			<p class="text-xs text-slate-600">de {formatBytes(c.mem_total)} ({formatPct(memPct)})</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">Disco de datos</h2>
			<p class="stat-value">{formatBytes(diskUsed)}</p>
			<UsageBar pct={diskPct} label="Uso del disco de datos" />
			<p class="text-xs text-slate-600">de {formatBytes(c.disk_total)} ({formatPct(diskPct)})</p>
		</div>
		<div class="card flex flex-col gap-1">
			<h2 class="stat-label">Máquinas virtuales</h2>
			<p class="stat-value">{total}</p>
			<ul class="text-xs text-slate-600">
				{#each STATES as [key, label, dot] (key)}
					<li class="flex items-center gap-1.5"><span class="h-1.5 w-1.5 rounded-full {dot}" aria-hidden="true"></span>{label}: <strong>{node.instances[key] ?? 0}</strong></li>
				{/each}
			</ul>
		</div>
	</section>
{/if}

<section aria-label="Gráficas del nodo" class="mt-4 grid gap-4 lg:grid-cols-2">
	<div class="card">
		<Chart title="CPU del nodo" unit="pct" series={[{ label: 'CPU', samples: pick(metrics.host, (p) => p.cpu_pct) }]} />
	</div>
	<div class="card">
		<Chart
			title="Memoria del nodo"
			unit="bytes"
			max={c?.mem_total}
			series={[{ label: 'Usada', color: 'violet', samples: pick(metrics.host, (p) => p.mem_used_bytes) }]}
		/>
	</div>
</section>
<p class="mt-2 text-xs text-slate-600" role="status">
	{metrics.live ? 'Datos en vivo (una muestra cada 5 s, última hora).' : 'Sin conexión de datos en vivo; reintentando…'}
</p>
