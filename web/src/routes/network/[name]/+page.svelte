<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type NetworkView } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { named } from '#lib/stores/vms.svelte.ts';

	let name = $derived(page.params.name ?? '');
	let net = $state.raw<NetworkView>();
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	let busy = $state(false);
	let done = $state(false);

	let comment = $state('');
	let start = $state('');
	let end = $state('');

	let editable = $derived(can('Sys.Modify'));
	let nat = $derived(net?.kind === 'nat');

	async function load() {
		try {
			net = (await api<NetworkView[]>('GET', '/api/networks')).find((n) => n.name === name);
			comment = net?.comment ?? '';
			start = net?.range_start ?? '';
			end = net?.range_end ?? '';
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		done = false;
		error = null;
		fieldErr = {};
		try {
			await api('PUT', `/api/networks/${name}`, { comment, range_start: start || null, range_end: end || null });
			await load();
			done = true;
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	async function remove() {
		if (!confirm(t('net.confirmDelete', { name }))) return;
		error = null;
		try {
			await api('DELETE', `/api/networks/${name}`);
			goto('/network');
		} catch (e) {
			error = errorText(e);
		}
	}
</script>

<svelte:head><title>{t('net.label', { name })} · Nidal</title></svelte:head>

<div class="mb-3 flex flex-wrap items-center justify-between gap-2">
	<h1>{t('net.label', { name })}</h1>
	<Actions of={name} items={[editable && !!net && name !== 'default' && name !== 'lan' && { icon: 'trash', label: t('common.delete'), danger: true, run: remove }]} />
</div>
<ErrorBanner message={error} />

{#if net}
	<section class="card" aria-label={t('tab.summary')}>
		{#if net.kind === 'bridge' && !net.available}<p class="mb-2 text-sm"><strong class="text-red-800">{t('net.bridgeMissing', { bridge: net.bridge })}</strong></p>{/if}
		<dl class="grid grid-cols-[auto_1fr] gap-x-6 gap-y-1 text-sm">
			<dt class="text-slate-600">{t('net.kind')}</dt><dd>{nat ? t('net.natKind') : net.vlan ? `VLAN ${net.vlan}` : t('net.bridgeKind')}</dd>
			<dt class="text-slate-600">{t('net.bridgeHost')}</dt><dd><code>{net.bridge}</code></dd>
			{#if nat}
				<dt class="text-slate-600">{t('net.subnet')}</dt><dd>{net.cidr}</dd>
				<dt class="text-slate-600">{t('net.gateway')}</dt><dd>{net.gateway}</dd>
				<dt class="text-slate-600">DNS</dt><dd>{net.dns.join(', ')}</dd>
				<dt class="text-slate-600">{t('net.range')}</dt><dd>{net.range_start ? `${net.range_start} – ${net.range_end}` : t('net.wholeSubnet')}</dd>
				<dt class="text-slate-600">IPs</dt><dd>{t('net.usage', { used: net.used, free: net.free })}</dd>
			{/if}
		</dl>
		<p class="mt-2 text-sm text-slate-600">{t(nat ? 'net.natText' : net.vlan ? 'net.vlanText' : 'net.bridgeText')}</p>
	</section>

	<section class="card mt-3" aria-labelledby="cards-h">
		<h2 id="cards-h">{t('net.cards')}</h2>
		<div class="table-wrap mt-2">
			<table>
				<thead><tr><th>IP</th><th>{t('col.instance')}</th><th>{t('net.card')}</th><th>MAC</th><th>{t('net.model')}</th></tr></thead>
				<tbody>
					{#each net.leases as l (l.mac)}
						<tr>
							<td>{l.ip ?? t('net.dhcp')}</td>
							<td><a class="link" href="/vms/{l.vm}?tab=hardware">{named(l.vm, l.instance)}</a></td>
							<td>{l.slot === 0 ? t('net.mainCard') : t('net.extraCard', { n: l.slot })}</td>
							<td><code>{l.mac}</code></td>
							<td>{l.model}</td>
						</tr>
					{:else}
						<tr><td colspan="5">{t('net.noCards')}</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
	</section>

	{#if editable}
		<form class="card mt-3 grid gap-3 sm:grid-cols-3" onsubmit={save}>
			<h2 class="sm:col-span-3">{t('common.edit')}</h2>
			<div class="sm:col-span-3">
				<label for="n-comment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
				<input id="n-comment" class="input" maxlength="200" bind:value={comment} />
				{#if fieldErr.comment}<p class="mt-1 text-sm text-red-800">{fieldErr.comment}</p>{/if}
			</div>
			{#if nat}
				<div>
					<label for="n-start" class="mb-1 block text-sm font-medium">{t('net.rangeStart')}</label>
					<input id="n-start" class="input" bind:value={start} aria-describedby="n-range-help" aria-invalid={!!fieldErr.range_start} />
				</div>
				<div>
					<label for="n-end" class="mb-1 block text-sm font-medium">{t('net.rangeEnd')}</label>
					<input id="n-end" class="input" bind:value={end} aria-describedby="n-range-help" aria-invalid={!!fieldErr.range_start} />
				</div>
				<div class="sm:col-span-3">
					<p id="n-range-help" class="text-xs text-slate-600">{t('net.rangeHelp')}</p>
					{#if fieldErr.range_start}<p class="mt-1 text-sm text-red-800">{fieldErr.range_start}</p>{/if}
				</div>
			{/if}
			<div class="flex items-center gap-3 sm:col-span-3">
				<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
				{#if done}<p role="status" class="text-sm text-green-800">{t('common.ok')}</p>{/if}
			</div>
		</form>
	{/if}
{:else if loaded}
	<p>{t('net.notFound', { name })}</p>
{:else if !error}
	<p>{t('layout.loading')}</p>
{/if}
