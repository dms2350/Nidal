<script lang="ts">
	import { api, errorText, type TrialStatus } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { urlAt } from '#lib/hostnet.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';

	/**
	 * El cambio a prueba de un nodo: cuánto queda, confirmar y deshacer. `started` sube al poner uno; con `hosts`, hay que
	 * confirmarlo desde una de esas direcciones, con `token`.
	 */
	let { node, started, token, hosts, onend }: { node: string; started: number; token: string | null; hosts: string[] | null; onend: () => void } = $props();

	let base = $derived(`/api/nodes/${encodeURIComponent(node)}/trial`);
	let status = $state.raw<TrialStatus | null>(null);
	let left = $state(0);
	let lost = $state(false);
	let busy = $state(false);
	let error = $state<string | null>(null);
	let confirmed = $state(false);

	$effect(() => {
		const path = base;
		void started;
		let stale = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		let had = false;
		confirmed = false;
		error = null;
		const load = async () => {
			try {
				// Sin límite, una petición por una dirección que ya no existe esperaría más que el propio cambio.
				const s = await Promise.race([api<TrialStatus | null>('GET', path), new Promise<never>((_, no) => setTimeout(() => no(new Error()), 4000))]);
				if (stale) return;
				lost = false;
				status = s;
				if (s && !s.undone) {
					left = s.left;
					had = true;
				} else if (had) {
					had = false;
					onend();
				}
			} catch {
				if (stale) return;
				lost = had;
			}
			timer = setTimeout(load, had || started ? 2000 : 15000);
		};
		load();
		return () => {
			stale = true;
			clearTimeout(timer);
		};
	});
	$effect(() => {
		const timer = setInterval(() => (left = Math.max(0, left - 1)), 1000);
		return () => clearInterval(timer);
	});

	async function act(op: 'confirm' | 'undo') {
		busy = true;
		error = null;
		try {
			await api('POST', `${base}/${op}`);
			if (op === 'confirm') {
				status = null;
				confirmed = true;
				onend();
			} else left = 0;
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
</script>

<ErrorBanner message={error} />
{#if status && !status.undone}
	<section class="card mb-4 border-amber-400" aria-labelledby="trial-h" role="status">
		<h2 id="trial-h">{t(status.left || left ? 'trial.title' : 'trial.undoing')}</h2>
		<p class="mt-1 text-sm">{t('trial.text')} <strong>{t('trial.left', { n: left })}</strong></p>
		{#if hosts}
			<p class="mt-2 text-sm">{t(hosts.length ? 'trial.goTo' : 'trial.unknown')}</p>
			{#if token}<ul class="mt-1 grid gap-1">{#each hosts as h (h)}<li><a class="btn btn-primary inline-block" href={urlAt(h, location.port, `/confirm#${token}`)} target="_blank" rel="noopener">{t('trial.confirmAt', { ip: h })}</a></li>{/each}</ul>{/if}
		{:else if lost}
			<p class="mt-2 text-sm text-amber-800">{t('trial.lost')}</p>
		{/if}
		{#if can('Sys.Modify')}
			<div class="mt-3 flex flex-wrap gap-2">
				{#if !hosts}<button type="button" class="btn btn-primary" disabled={busy || lost} onclick={() => act('confirm')}>{t('trial.confirm')}</button>{/if}
				<button type="button" class="btn" disabled={busy || lost} onclick={() => act('undo')}>{t('trial.undo')}</button>
			</div>
		{/if}
	</section>
{:else if status?.undone}
	<p class="card mb-4 text-sm text-amber-800" role="status">{t(status.kind === 'network' ? 'trial.undoneNet' : 'trial.undoneFw')} {status.why ? t('trial.why', { why: tr(status.why) }) : t('trial.nobody')}</p>
{:else if confirmed}
	<p class="card mb-4 text-sm text-green-800" role="status">{t('trial.confirmed')}</p>
{/if}
