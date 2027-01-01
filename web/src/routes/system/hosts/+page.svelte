<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type HostsFile } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let path = $derived(`/api/nodes/${encodeURIComponent(node)}/hosts`);
	let before = $state('');
	let text = $state('');
	// Sin haberlo leído no se edita: guardar borraría lo que hay.
	let loaded = $state(false);
	let busy = $state(false);
	let saved = $state(false);
	let error = $state<string | null>(null);

	function load(from: string) {
		loaded = false;
		error = null;
		api<HostsFile>('GET', from).then(
			(f) => {
				if (from !== path) return;
				before = text = f.text;
				loaded = true;
			},
			(e) => from === path && (error = errorText(e))
		);
	}
	$effect(() => {
		before = text = '';
		saved = false;
		load(path);
	});

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		saved = false;
		error = null;
		try {
			before = text = (await api<HostsFile>('PUT', path, { before, text })).text;
			saved = true;
		} catch (err) {
			error = errorText(err);
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('nav.hosts')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.hosts')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('hosts.intro')}</p>
<ErrorBanner message={error} />
<form class="card mt-3" onsubmit={save}>
	<label for="hosts" class="mb-2 block text-sm">/etc/hosts</label>
	<textarea id="hosts" class="input h-80 w-full font-mono text-xs" spellcheck="false" wrap="off" readonly={!loaded || !can('Sys.Modify')} bind:value={text} oninput={() => (saved = false)}></textarea>
	{#if can('Sys.Modify')}
		<div class="mt-3 flex flex-wrap items-center gap-2">
			<button class="btn btn-primary" disabled={busy || !loaded || text === before}>{t('common.save')}</button>
			<button type="button" class="btn" disabled={busy} onclick={() => load(path)}>{t('hosts.reload')}</button>
			<span role="status" class="text-sm text-green-800">{saved ? t('common.ok') : ''}</span>
		</div>
	{/if}
</form>
