<script lang="ts">
	import { page } from '$app/state';
	import { untrack } from 'svelte';
	import { api, errorText, type Service } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import NodePower from '#lib/components/NodePower.svelte';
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

	const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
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

	/** Encender o parar uno de los del sistema. */
	async function set(s: Service, action: 'start' | 'stop') {
		if (action === 'stop' && !confirm(t('sys.confirmStop', { name: s.name }))) return;
		restarting = s.name;
		error = null;
		try {
			await api('POST', `${base}/services/${encodeURIComponent(s.name)}/${action}`);
			services = await api<Service[]>('GET', `${base}/services`);
		} catch (e) {
			error = errorText(e);
		}
		restarting = null;
	}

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

{#snippet table(title: string, id: string, list: Service[])}
<section class="card table-wrap mt-3" aria-labelledby={id}>
	<h2 {id}>{title}</h2>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('sys.description')}</th><th>{t('col.state')}</th><th>{t('sys.since')}</th><th></th></tr></thead>
		<tbody>
			{#each list as s (s.name)}
				<tr>
					<td><code>{s.name}</code></td>
					<td class="whitespace-normal">{s.description}</td>
					<td><span class="rounded-full px-2 py-0.5 text-xs font-medium {STATE[s.state] ?? 'bg-slate-100 text-slate-700'}">{restarting === s.name ? t('sys.restarting') : stateText(s.state)}</span></td>
					<td>{formatTime(s.since)}</td>
					<td>
						{#if can('Sys.Modify')}
							<div class="flex flex-wrap gap-2">
								<a class="btn btn-sm" aria-label={`${t('sys.viewLog')}: ${s.name}`} href="/system/log?node={encodeURIComponent(node)}&unit={encodeURIComponent(s.name)}">{t('sys.viewLog')}</a>
								{#if s.stoppable && s.state !== 'active'}<button class="btn btn-sm" disabled={restarting !== null} aria-label={`${t('sys.start')}: ${s.name}`} onclick={() => set(s, 'start')}>{t('sys.start')}</button>{:else if s.restartable}<button class="btn btn-sm" disabled={restarting !== null} aria-label={`${t('sys.restart')}: ${s.name}`} onclick={() => restart(s)}>{t('sys.restart')}</button>{/if}
								{#if s.stoppable && s.state === 'active'}<button class="btn btn-sm" disabled={restarting !== null} aria-label={`${t('sys.stop')}: ${s.name}`} onclick={() => set(s, 'stop')}>{t('sys.stop')}</button>{/if}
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
{/snippet}
{@render table(t('sys.services'), 'services-h', services.filter((s) => !s.system))}
{@render table(t('sys.system'), 'system-h', services.filter((s) => s.system))}
<p class="mt-3 text-sm text-slate-600">{t('sys.systemNote')}</p>
