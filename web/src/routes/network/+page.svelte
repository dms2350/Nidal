<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type NetworkView } from '#lib/api/client.ts';
	import { can } from '#lib/session.svelte.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let networks = $state<NetworkView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	let name = $state('');
	let vlan = $state<number | null>(null);
	let fieldErr = $state<Record<string, string>>({});

	async function load() {
		try {
			networks = await api<NetworkView[]>('GET', '/api/networks');
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	}
	onMount(load);

	async function add(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		fieldErr = {};
		try {
			await api('POST', '/api/networks', { name, vlan });
			name = '';
			vlan = null;
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
	}

	async function remove(n: NetworkView) {
		if (!confirm(t('net.confirmDelete', { name: n.name }))) return;
		error = null;
		try {
			await api('DELETE', `/api/networks/${n.name}`);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}
</script>

<svelte:head><title>{t('nav.networks')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.networks')}</h1>
<ErrorBanner message={error} />
{#each networks as n (n.name)}
	<section class="card mt-3" aria-label={t('net.label', { name: n.name })}>
		{#if n.kind === 'bridge'}
			<h2>{n.name} · {n.vlan ? `VLAN ${n.vlan}` : t('net.bridgeKind')}</h2>
			<p class="text-sm">
				{t('net.bridgeHost')} <code>{n.bridge}</code>. {n.vlan ? t('net.vlanText') : t('net.bridgeText')}
				{#if !n.available}<strong class="text-red-800">{t('net.bridgeMissing', { bridge: n.bridge })}</strong>{/if}
			</p>
			<p class="mt-1 text-sm">VMs: {n.leases.map((l) => l.instance).join(', ') || t('net.noneVms')}</p>
			{#if n.vlan && can('Sys.Modify')}
				<button type="button" class="btn btn-danger mt-2" aria-label={t('net.deleteLabel', { name: n.name })} onclick={() => remove(n)}>{t('common.delete')}</button>
			{/if}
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
{#if networks.some((n) => n.name === 'lan') && can('Sys.Modify')}
	<form class="card mt-3 grid gap-3 sm:grid-cols-3 sm:items-end" onsubmit={add}>
		<div class="sm:col-span-3">
			<h2>{t('net.addVlan')}</h2>
			<p class="text-sm text-slate-600">{t('net.vlanHelp')}</p>
		</div>
		<div>
			<label for="nname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
			<input id="nname" class="input" bind:value={name} required aria-invalid={!!fieldErr.name} aria-describedby="nname-err" />
			<p id="nname-err" class="text-sm text-red-800">{fieldErr.name}</p>
		</div>
		<div>
			<label for="nvlan" class="mb-1 block text-sm font-medium">{t('net.vlanTag')}</label>
			<input id="nvlan" type="number" min="1" max="4094" class="input" bind:value={vlan} required aria-invalid={!!fieldErr.vlan} aria-describedby="nvlan-err" />
			<p id="nvlan-err" class="text-sm text-red-800">{fieldErr.vlan}</p>
		</div>
		<div><button class="btn btn-primary">{t('common.create')}</button></div>
	</form>
{/if}
