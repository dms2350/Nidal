<script lang="ts">
	import { api, errorText } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	// Detrás de la almohadilla: el navegador no se la manda a nadie.
	const token = location.hash.slice(1);
	let busy = $state(false);
	let done = $state(false);
	let error = $state<string | null>(null);

	async function confirm() {
		busy = true;
		error = null;
		try {
			await api('POST', '/api/trial/confirm', { token });
			done = true;
			history.replaceState(null, '', '/confirm');
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('trial.pageTitle')} · Nidal</title></svelte:head>

<div class="mx-auto max-w-md">
	<h1 class="mb-3">{t('trial.pageTitle')}</h1>
	<ErrorBanner message={error} />
	<div class="card grid gap-3">
		{#if done}
			<p role="status">{t('trial.confirmed')}</p>
			<a class="btn btn-primary text-center" href="/">{t('trial.enter')}</a>
		{:else if token}
			<p>{t('trial.pageText')}</p>
			<button type="button" class="btn btn-primary" disabled={busy} onclick={confirm}>{t('trial.confirm')}</button>
		{:else}
			<p>{t('trial.noToken')}</p>
		{/if}
	</div>
</div>
