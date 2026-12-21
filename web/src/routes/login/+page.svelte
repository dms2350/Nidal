<script lang="ts">
	import { goto } from '$app/navigation';
	import { api, ApiError } from '#lib/api/client.ts';
	import { loadSession } from '#lib/session.svelte.ts';
	import logo from '#lib/assets/favicon.svg';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import LangSelect from '#lib/components/LangSelect.svelte';
	import ThemeToggle from '#lib/components/ThemeToggle.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let username = $state('admin');
	let password = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = null;
		try {
			await api('POST', '/api/auth/login', { username, password });
			await loadSession();
			await goto('/');
		} catch (err) {
			error =
				err instanceof ApiError && err.status === 401
					? t('login.wrong')
					: err instanceof Error
						? err.message
						: String(err);
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('login.title')} · Nidal</title></svelte:head>

<form onsubmit={submit} class="card mx-auto mt-12 flex max-w-sm flex-col gap-4">
	<div class="flex items-center justify-between"><h1 class="flex items-center gap-2"><img src={logo} alt="" width="36" height="36" />Nidal</h1><div class="flex items-center gap-2"><LangSelect /><ThemeToggle /></div></div>
	<ErrorBanner message={error} />
	<div>
		<label for="user" class="mb-1 block text-sm font-medium">{t('login.user')}</label>
		<input id="user" class="input" bind:value={username} autocomplete="username" required />
	</div>
	<div>
		<label for="pass" class="mb-1 block text-sm font-medium">{t('login.password')}</label>
		<input id="pass" type="password" class="input" bind:value={password} autocomplete="current-password" required />
	</div>
	<button class="btn btn-primary" disabled={busy}>{busy ? t('login.busy') : t('login.submit')}</button>
</form>
