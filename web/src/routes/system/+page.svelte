<script lang="ts">
	import { page } from '$app/state';
	import { untrack } from 'svelte';
	import { api, errorText, type LogEntry, type Service } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import NodePower from '#lib/components/NodePower.svelte';
	import NodeSettings from '#lib/components/NodeSettings.svelte';
	import NodeSsh from '#lib/components/NodeSsh.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}`);

	let services = $state<Service[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	/** Servicio que se está reiniciando. */
	let restarting = $state<string | null>(null);

	let log = $state.raw<LogEntry[]>([]);
	let logLoaded = $state(false);
	let logError = $state<string | null>(null);
	/** De dónde: `nidal-*`, un servicio o, vacío, todo el equipo. */
	let unit = $state('nidal-*');
	let warnings = $state(false);
	let since = $state('');
	let until = $state('');
	let live = $state(true);
	let box = $state<HTMLElement>();

	const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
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
		const path = `${base}/services`;
		let stale = false;
		services = [];
		loaded = false;
		const load = async () => {
			// Reiniciándose, Nidal no contesta: no es un error. Sin `untrack`, reiniciar vaciaría la tabla.
			if (untrack(() => restarting)) return;
			try {
				const list = await api<Service[]>('GET', path);
				if (stale) return;
				services = list;
				error = null;
			} catch (e) {
				if (!stale && !restarting) error = errorText(e);
			}
			if (!stale) loaded = true;
		};
		load();
		const timer = setInterval(load, 10_000);
		return () => {
			stale = true;
			clearInterval(timer);
		};
	});

	$effect(() => {
		if (!can('Sys.Modify')) return;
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
				if (!stale && !restarting) logError = errorText(e);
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

	async function restart(s: Service) {
		const self = s.name === 'nidal-server.service';
		if (!confirm(t(self ? 'sys.confirmNidal' : 'sys.confirm', { name: s.name }))) return;
		restarting = s.name;
		error = null;
		try {
			await api('POST', `${base}/services/${encodeURIComponent(s.name)}/restart`);
			// Nidal se reinicia un segundo después de contestar, y tarda unos pocos en volver.
			for (let i = 0; self && i < 30; i++) {
				await wait(2000);
				const back = await api<Service[]>('GET', `${base}/services`).catch(() => null);
				if (back?.some((b) => b.name === s.name && b.state === 'active' && b.since !== s.since)) break;
			}
			services = await api<Service[]>('GET', `${base}/services`);
		} catch (e) {
			error = errorText(e);
		}
		restarting = null;
	}

	const STATE: Record<string, string> = { active: 'bg-green-100 text-green-900', failed: 'bg-red-100 text-red-900' };
	const stateText = (s: string) => (s === 'active' ? t('sys.active') : s === 'failed' ? t('sys.failed') : s === 'inactive' ? t('sys.inactive') : s);
</script>

<svelte:head><title>{t('nav.system')} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-center gap-4">
	<h1>{t('nav.system')}</h1>
	{#if can('Sys.Modify')}{#key node}<NodePower {node} onerror={(m) => (error = m)} />{/key}{/if}
</div>
<ErrorBanner message={error} />

<section class="card table-wrap mt-3" aria-labelledby="services-h">
	<h2 id="services-h">{t('sys.services')}</h2>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('sys.description')}</th><th>{t('col.state')}</th><th>{t('sys.since')}</th><th></th></tr></thead>
		<tbody>
			{#each services as s (s.name)}
				<tr>
					<td><code>{s.name}</code></td>
					<td class="whitespace-normal">{s.description}</td>
					<td><span class="rounded-full px-2 py-0.5 text-xs font-medium {STATE[s.state] ?? 'bg-slate-100 text-slate-700'}">{restarting === s.name ? t('sys.restarting') : stateText(s.state)}</span></td>
					<td>{formatTime(s.since)}</td>
					<td>
						{#if can('Sys.Modify')}
							<div class="flex flex-wrap gap-2">
								<button class="btn" aria-label={`${t('sys.viewLog')}: ${s.name}`} onclick={() => (unit = s.name)}>{t('sys.viewLog')}</button>
								{#if s.restartable}<button class="btn" disabled={restarting !== null} aria-label={`${t('sys.restart')}: ${s.name}`} onclick={() => restart(s)}>{t('sys.restart')}</button>{/if}
							</div>
						{/if}
					</td>
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{t(loaded ? 'sys.noServices' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

{#key node}<NodeSettings {node} />{/key}
{#if can('User.Modify')}{#key node}<NodeSsh {node} />{/key}{/if}

{#if can('Sys.Modify')}
	<section class="card mt-4" aria-labelledby="log-h">
		<h2 id="log-h">{t('sys.log')}</h2>
		<ErrorBanner message={logError} />
		<form class="mt-2 flex flex-wrap items-end gap-3" onsubmit={(e) => e.preventDefault()}>
			<div>
				<label for="l-unit" class="block text-sm">{t('sys.of')}</label>
				<select id="l-unit" class="input" bind:value={unit}>
					<option value="nidal-*">{t('sys.allNidal')}</option>
					{#each services as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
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
{/if}
