<script lang="ts">
	import { api, errorText, type HostSettings } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { i18n, t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let { node }: { node: string } = $props();

	let path = $derived(`/api/nodes/${encodeURIComponent(node)}/settings`);
	let now = $state.raw<HostSettings | null>(null);
	let error = $state<string | null>(null);
	let busy = $state(false);
	let saved = $state(false);
	/** Segundos desde que se leyó el reloj del equipo. */
	let elapsed = $state(0);

	let timezone = $state('');
	let servers = $state(['', '', '']);
	let search = $state('');

	let zones = $derived(now && !now.timezones.includes(now.timezone) ? [now.timezone, ...now.timezones] : (now?.timezones ?? []));
	let chosen = $derived(servers.map((s) => s.trim()).filter(Boolean));
	let clock = $derived(now ? showTime(now.now + elapsed, now.timezone) : '');

	/** En la zona del equipo, no en la del navegador, que puede no conocerla. */
	function showTime(ts: number, zone: string) {
		const d = new Date(ts * 1000);
		try {
			return d.toLocaleString(i18n.lang, { timeZone: zone });
		} catch {
			return d.toLocaleString(i18n.lang, { timeZone: 'UTC', timeZoneName: 'short' });
		}
	}

	function show(s: HostSettings) {
		now = s;
		elapsed = 0;
		timezone = s.timezone;
		servers = [0, 1, 2].map((i) => s.dns?.servers[i] ?? '');
		search = s.dns?.search ?? '';
	}

	$effect(() => {
		api<HostSettings>('GET', path).then(show, (e) => (error = errorText(e)));
	});
	$effect(() => {
		if (!now) return;
		const read = performance.now();
		const timer = setInterval(() => (elapsed = Math.floor((performance.now() - read) / 1000)), 1000);
		return () => clearInterval(timer);
	});

	async function save(body: object) {
		busy = true;
		saved = false;
		error = null;
		try {
			show(await api<HostSettings>('PUT', path, body));
			saved = true;
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
</script>

<section class="card mt-4" aria-labelledby="settings-h">
	<h2 id="settings-h">{t('ns.title')}</h2>
	<ErrorBanner message={error} />
	<p role="status" class="text-sm text-green-800">{saved ? t('common.ok') : ''}</p>
	{#if now}
		{@const edit = can('Sys.Modify')}
		<div class="mt-2 grid gap-6 md:grid-cols-2">
			<form
				class="grid content-start gap-3"
				onsubmit={(e) => {
					e.preventDefault();
					save({ timezone });
				}}
			>
				<p class="text-sm">{t('ns.clock')}: <strong>{clock}</strong>{#if !now.synced}<span class="block text-amber-800">{t('ns.notSynced')}</span>{/if}</p>
				<div>
					<label for="ns-zone" class="block text-sm">{t('ns.zone')}</label>
					<select id="ns-zone" class="input" bind:value={timezone} disabled={!edit}>
						{#each zones as z (z)}<option>{z}</option>{/each}
					</select>
					<p class="mt-1 text-xs text-slate-600">{t('ns.zoneHelp')}</p>
				</div>
				{#if edit}<div><button class="btn" disabled={busy || timezone === now.timezone}>{t('ns.saveZone')}</button></div>{/if}
			</form>
			{#if now.dns}
				<form
					class="grid content-start gap-3"
					onsubmit={(e) => {
						e.preventDefault();
						save({ dns: { servers: chosen, search: search.trim().toLowerCase() || null } });
					}}
				>
					<p class="text-sm">{t('ns.fromNetwork')}: {now.dns.automatic?.join(', ') || t('ns.none')}</p>
					<div class="grid gap-3 sm:grid-cols-3">
						{#each servers as _, i (i)}
							<div>
								<label for="ns-dns{i}" class="block text-sm">{t('ns.server', { n: i + 1 })}</label>
								<input id="ns-dns{i}" class="input" bind:value={servers[i]} disabled={!edit} autocomplete="off" />
							</div>
						{/each}
					</div>
					<div>
						<label for="ns-search" class="block text-sm">{t('ns.search')}</label>
						<input id="ns-search" class="input" bind:value={search} disabled={!edit} autocomplete="off" />
						<p class="mt-1 text-xs text-slate-600">{t('ns.dnsHelp')}</p>
					</div>
					{#if edit}<div><button class="btn" disabled={busy}>{t('ns.saveDns')}</button></div>{/if}
				</form>
			{:else}
				<p class="text-sm text-slate-600">{t('ns.noResolved')}</p>
			{/if}
		</div>
	{:else if !error}
		<p class="mt-2 text-sm text-slate-600">{t('layout.loading')}</p>
	{/if}
</section>
