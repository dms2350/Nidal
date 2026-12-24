<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type CloudInit } from '#lib/api/client.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { id, onerror }: { id: string; onerror: (message: string | null) => void } = $props();

	let loaded = $state(false);
	/** Sin claves la VM no usa cloud-init: no hay nada que cambiar. */
	let used = $state(false);
	let user = $state('');
	let keys = $state('');
	let busy = $state(false);
	let saved = $state(false);

	onMount(async () => {
		try {
			const c = await api<CloudInit>('GET', `/api/instances/${id}/cloud-init`);
			used = c.ssh_keys.length > 0;
			user = c.user;
			keys = c.ssh_keys.join('\n');
			loaded = true;
		} catch (e) {
			onerror(errorText(e));
		}
	});

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		saved = false;
		onerror(null);
		try {
			const ssh_keys = keys.split('\n').map((k) => k.trim()).filter(Boolean);
			await api('PUT', `/api/instances/${id}/cloud-init`, { user, ssh_keys });
			saved = true;
		} catch (e) {
			onerror(errorText(e));
		}
		busy = false;
	}
</script>

{#if loaded}
	<section class="card mt-4" aria-labelledby="ci-h">
		<h2 id="ci-h">{t('ci.title')}</h2>
		{#if used}
			<form class="mt-2 grid gap-3" onsubmit={submit} oninput={() => (saved = false)}>
				<div>
					<label for="ci-user" class="mb-1 block text-sm">{t('ci.user')}</label>
					<input id="ci-user" class="input max-w-xs" bind:value={user} required autocapitalize="off" spellcheck="false" />
				</div>
				<div>
					<label for="ci-keys" class="mb-1 block text-sm">{t('new.keys')}</label>
					<textarea id="ci-keys" rows="4" class="input font-mono text-xs" bind:value={keys} required spellcheck="false"></textarea>
				</div>
				<p class="text-xs text-slate-600">{t('ci.help')}</p>
				<div class="flex items-center gap-3">
					<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
					{#if saved}<span class="text-sm text-emerald-800" role="status">{t('ci.saved')}</span>{/if}
				</div>
			</form>
		{:else}
			<p class="mt-1 text-sm text-slate-600">{t('ci.none')}</p>
		{/if}
	</section>
{/if}
