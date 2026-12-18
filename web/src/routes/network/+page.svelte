<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type NetworkView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let networks = $state<NetworkView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	onMount(async () => {
		try {
			networks = await api<NetworkView[]>('GET', '/api/networks');
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	});
</script>

<svelte:head><title>Redes · Nidal</title></svelte:head>

<h1 class="mb-4">Redes</h1>
<ErrorBanner message={error} />
{#each networks as n (n.name)}
	<section class="card mt-3" aria-label="Red {n.name}">
		<h2>{n.name}</h2>
		<p class="text-sm">
			Bridge <code>{n.bridge}</code> · {n.cidr} · gateway {n.gateway} · DNS {n.dns.join(', ')} · {n.used} IPs usadas, {n.free} libres
		</p>
		<div class="table-wrap mt-2">
			<table>
				<thead><tr><th>IP</th><th>Instancia</th></tr></thead>
				<tbody>
					{#each n.leases as l (l.ip)}
						<tr><td>{l.ip}</td><td>{l.instance}</td></tr>
					{:else}
						<tr><td colspan="2">Ninguna IP asignada.</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
	</section>
{:else}
	{#if loaded}<p class="text-slate-600">No hay redes.</p>{/if}
{/each}
