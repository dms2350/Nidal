<script lang="ts">
	import { page } from '$app/state';
	import { api, ApiError, errorText, type NodeEntry, type NodeOptions } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}`);
	let now = $state.raw<NodeOptions | null>(null);
	let nodes = $state.raw<NodeEntry[]>([]);
	let delay = $state(0);
	let mac = $state('');
	let busy = $state(false);
	let done = $state('');
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	let entry = $derived(nodes.find((n) => n.id === node));

	$effect(() => {
		const from = base;
		now = null;
		error = null;
		done = '';
		api<NodeOptions>('GET', `${from}/options`).then(
			(o) => {
				if (from !== base) return;
				now = o;
				delay = o.start_delay;
				mac = o.wol_mac;
			},
			(e) => from === base && (error = errorText(e))
		);
	});
	$effect(() => {
		const load = () => api<NodeEntry[]>('GET', '/api/nodes').then((n) => (nodes = n), () => {});
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});

	async function act(f: () => Promise<unknown>, message: string) {
		busy = true;
		error = null;
		done = '';
		fieldErr = {};
		try {
			await f();
			done = message;
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((x) => [x.field, x.message]));
			else error = errorText(e);
		}
		busy = false;
	}
	const save = (e: SubmitEvent) => {
		e.preventDefault();
		act(() => api('PUT', `${base}/options`, { start_delay: delay, wol_mac: mac.trim() }), t('common.ok'));
	};
</script>

<svelte:head><title>{t('nav.options')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.options')}</h1>
<ErrorBanner message={error} />
{#if now}
	{@const edit = can('Sys.Modify')}
	<form class="card grid max-w-xl gap-4" onsubmit={save}>
		<div>
			<label for="no-delay" class="mb-1 block text-sm font-medium">{t('no.delay')}</label>
			<input id="no-delay" type="number" class="input w-32" min="0" max="300" required bind:value={delay} disabled={!edit} aria-describedby="no-delay-help" aria-invalid={!!fieldErr.start_delay} />
			<p id="no-delay-help" class="mt-1 text-xs text-slate-600">{t('no.delayHelp')}</p>
			{#if fieldErr.start_delay}<p class="text-sm text-red-800">{fieldErr.start_delay}</p>{/if}
		</div>
		<div>
			<label for="no-mac" class="mb-1 block text-sm font-medium">{t('no.mac')}</label>
			<input id="no-mac" class="input max-w-xs font-mono" bind:value={mac} disabled={!edit} placeholder="aa:bb:cc:dd:ee:ff" autocomplete="off" spellcheck="false" aria-describedby="no-mac-help" aria-invalid={!!fieldErr.wol_mac} />
			{#if edit && now.nics.length}
				<div class="mt-2 flex flex-wrap gap-2">
					{#each now.nics as n (n.name)}<button type="button" class="btn btn-sm" onclick={() => (mac = n.mac)}>{n.name} · {n.mac}</button>{/each}
				</div>
			{/if}
			<p id="no-mac-help" class="mt-1 text-xs text-slate-600">{t('no.macHelp')}</p>
			{#if fieldErr.wol_mac}<p class="text-sm text-red-800">{fieldErr.wol_mac}</p>{/if}
		</div>
		{#if edit}
			<div class="flex flex-wrap items-center gap-2">
				<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
				{#if entry && !entry.online}<button type="button" class="btn" disabled={busy || !now.wol_mac} title={now.wol_mac ? undefined : t('no.needMac')} onclick={() => act(() => api('POST', `${base}/wake`), t('no.sent'))}>{t('no.wake')}</button>{/if}
				<span role="status" class="text-sm text-green-800">{done}</span>
			</div>
		{/if}
	</form>
{:else if !error}
	<p class="text-sm text-slate-600">{t('layout.loading')}</p>
{/if}
