<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type VolumeView } from '#lib/api/client.ts';
	import { formatBytes } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let volumes = $state<VolumeView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	onMount(async () => {
		try {
			volumes = await api<VolumeView[]>('GET', '/api/volumes');
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	});
</script>

<svelte:head><title>Discos · Nidal</title></svelte:head>

<h1 class="mb-4">Discos</h1>
<ErrorBanner message={error} />
<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>Instancia</th><th>Ruta</th><th>Tamaño</th><th>Imagen base</th></tr></thead>
		<tbody>
			{#each volumes as v (v.id)}
				<tr>
					<td>{v.instance ?? '–'}</td>
					<td><code>{v.path}</code></td>
					<td>{formatBytes(v.size_bytes)}</td>
					<td>{v.base_image ?? '(disco vacío)'}</td>
				</tr>
			{:else}
				<tr><td colspan="4" class="text-center text-slate-600">{#if loaded}No hay discos. <a class="link" href="/vms/new">Crea una VM</a>.{:else}Cargando…{/if}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
