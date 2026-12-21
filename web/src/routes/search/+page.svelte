<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type Instance, type NodeEntry } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import { can } from '#lib/session.svelte.ts';
	import { searchRows } from '#lib/search.ts';

	let nodes = $state<NodeEntry[]>([]);
	let vms = $state<Instance[]>([]);
	let q = $state('');
	let error = $state<string | null>(null);
	let rows = $derived(searchRows(nodes, vms, q));

	onMount(async () => {
		try {
			[nodes, vms] = await Promise.all([
				can('Sys.Audit') ? api<NodeEntry[]>('GET', '/api/nodes') : Promise.resolve([]),
				api<Instance[]>('GET', '/api/instances')
			]);
		} catch (e) {
			error = errorText(e);
		}
	});
	const disk = (v: Instance) => v.disk_gb + v.data_disks.reduce((s, d) => s + d.size_gb, 0);
</script>

<svelte:head><title>Buscar · Nidal</title></svelte:head>

<h1 class="mb-4">Buscar</h1>
<ErrorBanner message={error} />
<label class="mb-3 block max-w-md">
	<span class="sr-only">Filtrar</span>
	<input type="search" class="w-full" placeholder="Nombre, nodo, estado o etiqueta" bind:value={q} />
</label>
<div class="card table-wrap">
	<table>
		<thead>
			<tr><th>Tipo</th><th>Nombre</th><th>Nodo</th><th>Estado</th><th>vCPU</th><th>RAM</th><th>Disco</th><th>Etiquetas</th></tr>
		</thead>
		<tbody>
			{#each rows as r (r.kind + r.id)}
				<tr>
					<td>{r.kind === 'node' ? 'Nodo' : 'VM'}</td>
					<td><a class="link" href={r.href}>{r.name}</a></td>
					<td>{r.node}</td>
					{#if r.vm}
						<td><StateBadge state={r.vm.observed_state} /></td>
						<td>{r.vm.vcpus}</td>
						<td>{r.vm.memory_mb} MiB</td>
						<td>{disk(r.vm)} GB</td>
						<td>{r.vm.tags.join(', ')}</td>
					{:else}
						<td colspan="5" class="text-slate-500">{r.vms} VM{r.vms === 1 ? '' : 's'}</td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="8" class="text-slate-500">Nada coincide.</td></tr>
			{/each}
		</tbody>
	</table>
</div>
