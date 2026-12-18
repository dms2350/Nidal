<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type NodeView } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { formatBytes, formatPct } from '#lib/format.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let node = $state<NodeView>();
	let error = $state<string | null>(null);

	async function load() {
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
		['running', 'En marcha'],
		['paused', 'Pausadas'],
		['stopped', 'Paradas'],
		['error', 'Con error']
	] as const;
	let c = $derived(node?.counters);
	let memUsed = $derived(c ? c.mem_total - c.mem_available : 0);
	let diskUsed = $derived(c ? c.disk_total - c.disk_available : 0);
</script>

<svelte:head><title>Panel · Nidal</title></svelte:head>

<h1 class="mb-4">Panel</h1>
<ErrorBanner message={error} />
{#if node && c}
	<section aria-label="Nodo" class="mt-3 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
		<div class="card">
			<h2 class="text-sm text-slate-600">{node.info.hostname}</h2>
			<p class="text-sm">Kernel {node.info.kernel}</p>
			<p class="text-sm">{node.info.qemu_version}</p>
			<p class="text-sm">{node.info.cpus} CPU · carga {c.load1.toFixed(2)}</p>
		</div>
		<div class="card">
			<h2 class="text-sm text-slate-600">Memoria</h2>
			<p class="text-xl">{formatBytes(memUsed)}</p>
			<p class="text-sm text-slate-600">de {formatBytes(c.mem_total)}</p>
		</div>
		<div class="card">
			<h2 class="text-sm text-slate-600">Disco de datos</h2>
			<p class="text-xl">{formatBytes(diskUsed)}</p>
			<p class="text-sm text-slate-600">de {formatBytes(c.disk_total)} ({formatPct((diskUsed / c.disk_total) * 100)})</p>
		</div>
		<div class="card">
			<h2 class="text-sm text-slate-600">Máquinas virtuales</h2>
			<ul class="text-sm">
				{#each STATES as [key, label] (key)}
					<li>{label}: <strong>{node.instances[key] ?? 0}</strong></li>
				{/each}
			</ul>
		</div>
	</section>
{/if}

<section aria-label="Gráficas del nodo" class="mt-4 grid gap-4 lg:grid-cols-2">
	<div class="card">
		<Chart
			title="CPU del nodo"
			unit="pct"
			series={[{ label: 'CPU', values: metrics.host.map((p) => p.cpu_pct) }]}
		/>
	</div>
	<div class="card">
		<Chart
			title="Memoria del nodo"
			unit="bytes"
			max={c?.mem_total}
			series={[{ label: 'Usada', color: 'violet', values: metrics.host.map((p) => p.mem_used_bytes) }]}
		/>
	</div>
</section>
<p class="mt-2 text-xs text-slate-600" role="status">
	{metrics.live ? 'Datos en vivo (una muestra cada 5 s, última hora).' : 'Sin conexión de datos en vivo; reintentando…'}
</p>
