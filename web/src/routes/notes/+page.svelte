<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type Notes } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { can } from '#lib/session.svelte.ts';

	let notes = $state('');
	let saved = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);

	onMount(async () => {
		try {
			saved = notes = (await api<Notes>('GET', '/api/notes')).notes;
		} catch (e) {
			error = errorText(e);
		}
	});

	async function save() {
		busy = true;
		try {
			saved = (await api<Notes>('PUT', '/api/notes', { notes })).notes;
			error = null;
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
</script>

<svelte:head><title>Notas · Nidal</title></svelte:head>

<h1 class="mb-4">Notas del centro de datos</h1>
<ErrorBanner message={error} />
<div class="card">
	<label for="dc-notes" class="mb-2 block text-sm text-slate-600">Texto libre para todo el equipo: contactos, ubicación de los servidores, avisos…</label>
	<textarea id="dc-notes" class="input h-72 w-full" maxlength="20000" readonly={!can('Sys.Modify')} bind:value={notes}></textarea>
	{#if can('Sys.Modify')}
		<button type="button" class="btn btn-primary mt-3" disabled={busy || notes === saved} onclick={save}>Guardar</button>
	{/if}
</div>
