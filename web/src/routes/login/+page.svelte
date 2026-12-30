<script lang="ts">
	import { goto } from '$app/navigation';
	import { api, ApiError } from '#lib/api/client.ts';
	import { loadSession } from '#lib/session.svelte.ts';
	import logo from '#lib/assets/favicon.svg';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import LangSelect from '#lib/components/LangSelect.svelte';
	import ThemeToggle from '#lib/components/ThemeToggle.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	import { onMount } from 'svelte';
	import type { LoginNotice } from '#lib/api/client.ts';

	let notice = $state('');
	// Si falla, se puede entrar igual.
	onMount(() => {
		api<LoginNotice>('GET', '/api/login-notice').then((n) => (notice = n.text), () => {});
	});

	let username = $state('admin');
	let password = $state('');
	/** El servidor pide el segundo factor cuando la contraseña vale. */
	let needCode = $state(false);
	let code = $state('');
	let codeErr = $state<string | null>(null);
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = codeErr = null;
		try {
			await api('POST', '/api/auth/login', { username, password, code: needCode ? code : null });
			await loadSession();
			await goto('/');
		} catch (err) {
			const wrongCode = err instanceof ApiError && err.field('code');
			if (wrongCode) {
				if (needCode) codeErr = wrongCode;
				needCode = true;
				code = '';
				return;
			}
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
	{#if notice}<p class="text-sm whitespace-pre-wrap">{notice}</p>{/if}
	<ErrorBanner message={error} />
	<div>
		<label for="user" class="mb-1 block text-sm font-medium">{t('login.user')}</label>
		<input id="user" class="input" bind:value={username} oninput={() => (needCode = false)} autocomplete="username" required />
	</div>
	<div>
		<label for="pass" class="mb-1 block text-sm font-medium">{t('login.password')}</label>
		<input id="pass" type="password" class="input" bind:value={password} oninput={() => (needCode = false)} autocomplete="current-password" required />
	</div>
	{#if needCode}
		<div>
			<label for="code" class="mb-1 block text-sm font-medium">{t('login.code')}</label>
			<!-- svelte-ignore a11y_autofocus -- aparece al pulsar «Entrar», y es lo único que falta -->
			<input id="code" class="input" bind:value={code} autocomplete="one-time-code" autofocus required aria-describedby="code-help" aria-invalid={!!codeErr} />
			<p id="code-help" class="mt-1 text-xs text-slate-600">{t('login.codeHelp')}</p>
			{#if codeErr}<p role="alert" class="mt-1 text-sm text-red-400">{codeErr}</p>{/if}
		</div>
	{/if}
	<button class="btn btn-primary" disabled={busy}>{busy ? t('login.busy') : t('login.submit')}</button>
</form>
