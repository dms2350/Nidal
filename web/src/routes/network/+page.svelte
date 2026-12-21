<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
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

<svelte:head><title>{t('nav.networks')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.networks')}</h1>
<ErrorBanner message={error} />
{#each networks as n (n.name)}
	<section class="card mt-3" aria-label={t('net.label', { name: n.name })}>
		{#if n.kind === 'bridge'}
			<h2>{n.name} · {t('net.bridgeKind')}</h2>
			<p class="text-sm">
				{t('net.bridgeHost')} <code>{n.bridge}</code>. {t('net.bridgeText')}
				{#if !n.available}<strong class="text-red-800">{t('net.bridgeMissing', { bridge: n.bridge })}</strong>{/if}
			</p>
			<p class="mt-1 text-sm">VMs: {n.leases.map((l) => l.instance).join(', ') || t('net.noneVms')}</p>
		{:else}
			<h2>{n.name} · {t('net.natKind')}</h2>
			<p class="text-sm">
				Bridge <code>{n.bridge}</code> · {n.cidr} · gateway {n.gateway} · DNS {n.dns.join(', ')} · {t('net.usage', { used: n.used, free: n.free })}
				{t('net.natText')}
			</p>
			<div class="table-wrap mt-2">
				<table>
					<thead><tr><th>IP</th><th>{t('col.instance')}</th></tr></thead>
					<tbody>
						{#each n.leases as l (l.instance)}
							<tr><td>{l.ip}</td><td>{l.instance}</td></tr>
						{:else}
							<tr><td colspan="2">{t('net.noIps')}</td></tr>
						{/each}
					</tbody>
				</table>
			</div>
		{/if}
	</section>
{:else}
	{#if loaded}<p class="text-slate-600">{t('net.none')}</p>{/if}
{/each}
{#if loaded && !networks.some((n) => n.kind === 'bridge')}
	<p class="mt-4 text-sm text-slate-600">
		{t('net.lanHint1')} <code>br0</code> {t('net.lanHint2')} <code>nidal-server</code>{t('net.lanHint3')} <code>lan</code>.
	</p>
{/if}
