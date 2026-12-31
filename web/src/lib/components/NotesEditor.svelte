<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, errorText, type Notes } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { can } from '#lib/session.svelte.ts';

	let notes = $state('');
	let saved = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);
	// Si no se pudieron leer, no se editan: guardar borraría las que hay.
	let loaded = $state(false);

	/** Sin nodo, las del centro de datos. */
	let { node }: { node: string | null } = $props();
	let path = $derived(node ? `/api/nodes/${encodeURIComponent(node)}/notes` : '/api/notes');

	$effect(() => {
		const from = path;
		loaded = false;
		saved = notes = '';
		error = null;
		api<Notes>('GET', from).then(
			(n) => {
				if (from !== path) return;
				saved = notes = n.notes;
				loaded = true;
			},
			(e) => from === path && (error = errorText(e))
		);
	});

	async function save() {
		busy = true;
		try {
			saved = (await api<Notes>('PUT', path, { notes })).notes;
			error = null;
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('nav.notes')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t(node ? 'notes.nodeTitle' : 'notes.title')}</h1>
<ErrorBanner message={error} />
<div class="card">
	<label for="dc-notes" class="mb-2 block text-sm text-slate-600">{t(node ? 'notes.nodeHint' : 'notes.hint')}</label>
	<textarea id="dc-notes" class="input h-72 w-full" maxlength="20000" readonly={!loaded || !can('Sys.Modify')} bind:value={notes}></textarea>
	{#if can('Sys.Modify')}
		<button type="button" class="btn btn-primary mt-3" disabled={busy || !loaded || notes === saved} onclick={save}>{t('common.save')}</button>
	{/if}
</div>
