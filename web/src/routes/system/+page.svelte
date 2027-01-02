<script lang="ts">
	import { page } from '$app/state';
	import { untrack } from 'svelte';
	import { api, errorText, type Service } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import NodePower from '#lib/components/NodePower.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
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

	/** `activating` y los demás de paso, como en pausa. */
	const dotOf = (s: string) => (s === 'active' ? 'running' : s === 'failed' ? 'error' : s === 'inactive' ? 'stopped' : 'paused');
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
		<thead><tr><th>{t('col.name')}</th><th>{t('sys.description')}</th><th>{t('sys.since')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
		<tbody>
			{#each list as s (s.name)}
				<tr>
					<td><StateDot state={dotOf(s.state)} text={stateText(s.state)} /> <code>{s.name}</code>{#if restarting === s.name || dotOf(s.state) === 'error' || dotOf(s.state) === 'paused'}<div class={['text-xs', s.state === 'failed' ? 'text-red-800' : 'text-slate-600']}>{restarting === s.name ? t('sys.restarting') : stateText(s.state)}</div>{/if}</td>
					<td class="whitespace-normal">{tr(s.description)}</td>
					<td>{formatTime(s.since)}</td>
					<td>
						{#if can('Sys.Modify')}
							<Actions
								of={s.name}
								items={[
									{ icon: 'notes', label: t('sys.viewLog'), name: `${t('sys.viewLog')}: ${s.name}`, href: `/system/log?node=${encodeURIComponent(node)}&unit=${encodeURIComponent(s.name)}` },
									s.stoppable && s.state !== 'active'
										? { icon: 'play', label: t('sys.start'), name: `${t('sys.start')}: ${s.name}`, disabled: restarting !== null, run: () => set(s, 'start') }
										: s.restartable && { icon: 'reboot', label: t('sys.restart'), name: `${t('sys.restart')}: ${s.name}`, disabled: restarting !== null, run: () => restart(s) },
									s.stoppable && s.state === 'active' && { icon: 'power', label: t('sys.stop'), name: `${t('sys.stop')}: ${s.name}`, disabled: restarting !== null, run: () => set(s, 'stop') }
								]}
							/>
						{/if}
					</td>
				</tr>
			{:else}
				<tr><td colspan="4" class="text-center text-slate-600">{t(loaded ? 'sys.noServices' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>
{/snippet}
{@render table(t('sys.services'), 'services-h', services.filter((s) => !s.system))}
{@render table(t('sys.system'), 'system-h', services.filter((s) => s.system))}
<p class="mt-3 text-sm text-slate-600">{t('sys.systemNote')}</p>
