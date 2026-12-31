<script lang="ts">
	import { page } from '$app/state';
	import { api, ApiError, errorText, type HostFirewall, type LogEntry, type Trial } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import TrialPanel from '#lib/components/TrialPanel.svelte';
	import { formatTime } from '#lib/format.ts';
	import { words } from '#lib/hostnet.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}/host-firewall`);
	let now = $state.raw<HostFirewall | null>(null);
	let enabled = $state(false);
	let logging = $state(true);
	let lists = $state({ web: '', ssh: '', nodes: '' });
	let entries = $state.raw<LogEntry[]>([]);
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	let busy = $state(false);
	let started = $state(0);
	const LISTS = ['web', 'ssh', 'nodes'] as const;

	async function load() {
		const from = base;
		try {
			const fw = await api<HostFirewall>('GET', from);
			if (from !== base) return;
			now = fw;
			enabled = fw.enabled;
			logging = fw.enabled ? !!fw.log : true;
			lists = { web: (fw.web ?? []).join('\n'), ssh: (fw.ssh ?? []).join('\n'), nodes: (fw.nodes ?? []).join('\n') };
			error = null;
		} catch (e) {
			if (from === base) error = errorText(e);
		}
	}
	$effect(() => {
		void base;
		now = null;
		fieldErr = {};
		load();
	});
	$effect(() => {
		if (!can('Sys.Modify')) return;
		const path = `${base}/log`;
		const read = () => api<LogEntry[]>('GET', path).then((l) => (entries = l.toReversed()), () => {});
		read();
		const timer = setInterval(read, 10_000);
		return () => clearInterval(timer);
	});

	async function apply(e: SubmitEvent) {
		e.preventDefault();
		if (!confirm(t('hf.confirm'))) return;
		busy = true;
		error = null;
		fieldErr = {};
		try {
			await api<Trial>('PUT', base, { enabled, log: logging, web: words(lists.web), ssh: words(lists.ssh), nodes: words(lists.nodes) });
			started++;
		} catch (err) {
			if (err instanceof ApiError && err.fields.length) fieldErr = Object.fromEntries(err.fields.map((x) => [x.field, x.message]));
			else error = errorText(err);
		}
		busy = false;
	}

	/** Del texto de nft, lo que dice algo: de dónde venía, a qué puerto y a cuál de las tres. */
	function blocked(m: string) {
		const get = (k: string) => m.match(new RegExp(`${k}=(\\S+)`))?.[1] ?? '–';
		const what = { web: 'hf.web', ssh: 'hf.ssh', nodos: 'hf.nodes' }[m.match(/nidal-acceso (\w+)/)?.[1] ?? ''] as 'hf.web' | undefined;
		return { from: get('SRC'), port: get('DPT'), what: what ? t(what) : '–' };
	}
</script>

<svelte:head><title>{t('nav.hostFw')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.hostFw')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('hf.intro')}</p>
{#key node}<TrialPanel {node} {started} token={null} hosts={null} onend={load} />{/key}
<ErrorBanner message={error} />
{#if now}
	{@const edit = can('Sys.Modify')}
	<form class="card grid gap-4" onsubmit={apply}>
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={enabled} disabled={!edit} /> {t('hf.enabled')}</label>
		<div class="grid gap-4 md:grid-cols-3">
			{#each LISTS as l (l)}
				<div>
					<label for="hf-{l}" class="mb-1 block text-sm font-medium">{t(`hf.${l}`)}</label>
					<textarea id="hf-{l}" class="input font-mono text-xs" rows="4" spellcheck="false" bind:value={lists[l]} disabled={!edit} placeholder="192.168.1.0/24" aria-describedby="hf-{l}-help" aria-invalid={!!fieldErr[l]}></textarea>
					<p id="hf-{l}-help" class="mt-1 text-xs text-slate-600">{t(`hf.${l}Help`)}</p>
					{#if fieldErr[l]}<p class="text-sm text-red-800">{fieldErr[l]}</p>{/if}
				</div>
			{/each}
		</div>
		<p class="text-sm">{t('hf.empty')}{#if now.you && node === 'local'}{' '}{t('hf.you', { ip: now.you })}{/if}</p>
		<label class="flex items-center gap-2 text-sm"><input type="checkbox" bind:checked={logging} disabled={!edit} /> {t('hf.log')}</label>
		{#if edit}<div><button class="btn btn-primary" disabled={busy}>{t('hn.apply')}</button></div>{/if}
	</form>
	{#if edit}
		<section class="card table-wrap mt-4" aria-labelledby="hf-log-h">
			<h2 id="hf-log-h">{t('hf.rejected')}</h2>
			<table>
				<thead><tr><th>{t('panel.time')}</th><th>{t('hf.from')}</th><th>{t('hf.to')}</th><th>{t('hf.port')}</th></tr></thead>
				<tbody>
					{#each entries as e, i (i)}
						{@const b = blocked(e.message)}
						<tr><td>{formatTime(e.at)}</td><td><code>{b.from}</code></td><td>{b.what}</td><td>{b.port}</td></tr>
					{:else}
						<tr><td colspan="4" class="text-slate-600">{t('hf.noneRejected')}</td></tr>
					{/each}
				</tbody>
			</table>
		</section>
	{/if}
{:else if !error}
	<p class="text-sm text-slate-600">{t('layout.loading')}</p>
{/if}
<p class="mt-3 text-sm text-slate-600">{t('hn.recover')} <code>nidal-server --recover-network</code></p>
