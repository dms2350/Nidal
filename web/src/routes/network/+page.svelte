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
		{#if n.kind === 'bridge'}
			<h2>{n.name} · red local (puente)</h2>
			<p class="text-sm">
				Bridge <code>{n.bridge}</code> del host. Las VMs salen a tu red física como un equipo más y toman la IP del router.
				{#if !n.available}<strong class="text-red-800">El bridge {n.bridge} no existe ahora en el host: las VMs de esta red no pueden arrancar.</strong>{/if}
			</p>
			<p class="mt-1 text-sm">VMs: {n.leases.map((l) => l.instance).join(', ') || 'ninguna'}</p>
		{:else}
			<h2>{n.name} · interna con NAT</h2>
			<p class="text-sm">
				Bridge <code>{n.bridge}</code> · {n.cidr} · gateway {n.gateway} · DNS {n.dns.join(', ')} · {n.used} IPs usadas, {n.free} libres.
				Nidal da a cada VM su IP por DHCP (siempre la misma) y la VM sale a Internet por el host.
			</p>
			<div class="table-wrap mt-2">
				<table>
					<thead><tr><th>IP</th><th>Instancia</th></tr></thead>
					<tbody>
						{#each n.leases as l (l.instance)}
							<tr><td>{l.ip}</td><td>{l.instance}</td></tr>
						{:else}
							<tr><td colspan="2">Ninguna IP asignada.</td></tr>
						{/each}
					</tbody>
				</table>
			</div>
		{/if}
	</section>
{:else}
	{#if loaded}<p class="text-slate-600">No hay redes.</p>{/if}
{/each}
{#if loaded && !networks.some((n) => n.kind === 'bridge')}
	<p class="mt-4 text-sm text-slate-600">
		¿Quieres que las VMs tomen IP de tu router? Crea un bridge <code>br0</code> con la interfaz de red del host (la ISO de Nidal lo crea al instalar) y reinicia <code>nidal-server</code>: aparecerá la red <code>lan</code>.
	</p>
{/if}
