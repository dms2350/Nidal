<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type Instance } from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import VmActions from '#lib/components/VmActions.svelte';

	let vms = $state<Instance[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	async function load() {
		try {
			vms = await api<Instance[]>('GET', '/api/instances');
			vms.forEach((v) => metrics.loadVm(v.id));
			error = null;
		} catch (e) {
			error = errorText(e);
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
	<h1>Máquinas virtuales</h1>
	<a href="/vms/new" class="btn btn-primary">Crear VM</a>
</div>
<ErrorBanner message={error} />
{#if loaded && vms.length === 0}
	<p class="mt-3 text-slate-600">No hay máquinas virtuales todavía.</p>
{:else}
	<div class="card table-wrap mt-3">
		<table>
			<thead>
				<tr>
					<th>Nombre</th><th>Estado</th><th>IP</th><th>vCPU</th><th>RAM</th><th>Imagen</th><th>CPU</th><th>Acciones</th>
				</tr>
			</thead>
			<tbody>
				{#each vms as vm (vm.id)}
					<tr>
						<td><a class="text-sky-800 underline" href="/vms/{vm.id}">{vm.name}</a></td>
						<td><StateBadge state={vm.observed_state} /></td>
						<td>{vm.ip}</td>
						<td>{vm.vcpus}</td>
						<td>{vm.memory_mb} MiB</td>
						<td>{vm.image}</td>
						<td class="w-28">
							<Chart title="CPU de {vm.name}" unit="pct" compact series={[{ label: 'CPU', values: (metrics.vms[vm.id] ?? []).map((p) => p.cpu_pct) }]} />
						</td>
						<td><VmActions {vm} onchange={load} onerror={(m) => (error = m)} /></td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
{/if}
