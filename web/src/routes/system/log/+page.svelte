<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type LogEntry, type Service } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}`);
	let services = $state.raw<Service[]>([]);

	let log = $state.raw<LogEntry[]>([]);
	let logLoaded = $state(false);
	let logError = $state<string | null>(null);
	/** De dónde: `nidal-*`, un servicio o, vacío, todo el equipo. */
	let unit = $state(page.url.searchParams.get('unit') ?? 'nidal-*');
	let warnings = $state(false);
	let since = $state('');
	let until = $state('');
	let live = $state(true);
	let box = $state<HTMLElement>();

	const seconds = (local: string) => Math.floor(new Date(local).getTime() / 1000);
	let query = $derived.by(() => {
		const q = new URLSearchParams({ warnings: String(warnings) });
		if (unit) q.set('unit', unit);
		if (since) q.set('since', String(seconds(since)));
		// El campo llega al minuto: ese minuto entra entero.
		if (until) q.set('until', String(seconds(until) + 59));
		return q.toString();
	});

	$effect(() => {
		const from = base;
		services = [];
		api<Service[]>('GET', `${from}/services`).then((s) => from === base && (services = s), () => {});
	});

	$effect(() => {
		const path = `${base}/log?${query}`;
		const follow = live;
		let stale = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const load = async () => {
			try {
				const lines = await api<LogEntry[]>('GET', path);
				if (stale) return;
				// Solo baja solo si ya se estaba mirando el final.
				const atEnd = !box || box.scrollHeight - box.scrollTop - box.clientHeight < 40;
				log = lines;
				logError = null;
				if (atEnd) requestAnimationFrame(() => box?.scrollTo(0, box.scrollHeight));
			} catch (e) {
				if (!stale) logError = errorText(e);
			}
			if (stale) return;
			logLoaded = true;
			if (follow) timer = setTimeout(load, 3000);
		};
		timer = setTimeout(load, 200);
		return () => {
			stale = true;
			clearTimeout(timer);
		};
	});

	// La que pide la dirección tiene que poder elegirse aunque su servicio ya no esté.
	let units = $derived([...new Set([...services.map((s) => s.name), ...(unit && unit !== 'nidal-*' ? [unit] : [])])]);
</script>

<svelte:head><title>{t('sys.log')} · Nidal</title></svelte:head>

<h1 id="log-h" class="mb-4">{t('sys.log')}</h1>
<section class="card" aria-labelledby="log-h">
	<ErrorBanner message={logError} />
	<form class="mt-2 flex flex-wrap items-end gap-3" onsubmit={(e) => e.preventDefault()}>
		<div>
			<label for="l-unit" class="block text-sm">{t('sys.of')}</label>
			<select id="l-unit" class="input" bind:value={unit}>
				<option value="nidal-*">{t('sys.allNidal')}</option>
				{#each units as u (u)}<option value={u}>{u}</option>{/each}
				<option value="">{t('sys.wholeHost')}</option>
			</select>
		</div>
		<div>
			<label for="l-since" class="block text-sm">{t('hist.since')}</label>
			<input id="l-since" class="input" type="datetime-local" bind:value={since} />
		</div>
		<div>
			<label for="l-until" class="block text-sm">{t('hist.until')}</label>
			<input id="l-until" class="input" type="datetime-local" bind:value={until} />
		</div>
		<label class="flex items-center gap-2 text-sm"><input type="checkbox" bind:checked={warnings} />{t('sys.warnings')}</label>
		<label class="flex items-center gap-2 text-sm"><input type="checkbox" bind:checked={live} />{t('sys.live')}</label>
	</form>
	{#if log.length}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex (para desplazarlo con el teclado) -->
		<div bind:this={box} role="region" aria-labelledby="log-h" tabindex="0" class="mt-3 max-h-[32rem] overflow-auto font-mono text-xs">
			{#each log as l, i (i)}
				<div class="flex gap-3 border-t border-slate-100 py-0.5">
					<span class="shrink-0 text-slate-600">{formatTime(l.at)}</span>
					<span class="w-32 shrink-0 truncate text-slate-600" title={l.source}>{l.source}</span>
					<span class="min-w-60 break-words whitespace-pre-wrap {l.priority <= 3 ? 'text-red-800' : l.priority === 4 ? 'text-amber-800' : ''}">{l.message}</span>
				</div>
			{/each}
		</div>
		{#if log.length === 500}<p class="mt-2 text-xs text-slate-600">{t('sys.limit')}</p>{/if}
	{:else}
		<p class="mt-3 text-sm text-slate-600">{t(logLoaded ? 'sys.noLog' : 'layout.loading')}</p>
	{/if}
</section>
