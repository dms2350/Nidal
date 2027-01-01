<script lang="ts">
	import { api, ApiError, errorText, type NewTotp, type RecoveryCodes } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { loadSession, session } from '#lib/session.svelte.ts';

	let setup = $state.raw<NewTotp | null>(null);
	/** Recién creadas: es la única vez que se ven. */
	let codes = $state.raw<string[] | null>(null);
	let code = $state('');
	let password = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});

	let on = $derived(session.me?.two_factor);

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		fieldErr = {};
		try {
			await f();
			code = password = '';
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	const start = () => act(async () => (setup = await api<NewTotp>('POST', '/api/auth/totp/new')));

	function enable(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			codes = (await api<RecoveryCodes>('PUT', '/api/auth/totp', { secret: setup?.secret, code, password })).recovery_codes;
			setup = null;
			await loadSession();
		});
	}

	function manage(e: SubmitEvent) {
		e.preventDefault();
		const off = (e.submitter as HTMLButtonElement | null)?.value === 'off';
		if (!confirm(t(off ? 'tfa.confirmOff' : 'tfa.confirmRenew'))) return;
		act(async () => {
			codes = null;
			if (off) await api('DELETE', '/api/auth/totp', { password });
			else codes = (await api<RecoveryCodes>('POST', '/api/auth/totp/recovery', { password })).recovery_codes;
			await loadSession();
		});
	}
</script>

{#snippet passwordField()}
	<div>
		<label for="tfa-pw" class="mb-1 block text-sm font-medium">{t('tfa.password')}</label>
		<input id="tfa-pw" class="input w-full" type="password" autocomplete="current-password" required bind:value={password} aria-invalid={!!fieldErr.password} />
		{#if fieldErr.password}<p class="mt-1 text-sm text-red-800">{fieldErr.password}</p>{/if}
	</div>
{/snippet}

<section class="card mt-3 max-w-2xl" aria-labelledby="tfa-h">
	<h2 id="tfa-h">{t('tfa.title')}</h2>
	<p class="text-sm text-slate-600">{t('tfa.intro')}</p>
	<ErrorBanner message={error} />

	{#if codes}
		<div class="mt-3" role="status">
			<h3 class="font-medium">{t('tfa.codes')}</h3>
			<p class="text-sm">{t('tfa.codesHelp')}</p>
			<ul class="mt-2 grid gap-x-6 font-mono text-sm sm:grid-cols-2">{#each codes as c (c)}<li>{c}</li>{/each}</ul>
			<button type="button" class="btn btn-sm mt-2" onclick={() => (codes = null)}>{t('tfa.saved')}</button>
		</div>
	{/if}

	{#if on}
		<p class="mt-3 text-sm">{t('tfa.on', { date: formatTime(on.created_at), n: on.recovery_left })}</p>
		<form class="mt-3 grid max-w-md gap-3" onsubmit={manage}>
			{@render passwordField()}
			<div class="flex flex-wrap gap-2">
				<button class="btn" value="renew" disabled={busy}>{t('tfa.renew')}</button>
				<button class="btn btn-danger" value="off" disabled={busy}>{t('tfa.turnOff')}</button>
			</div>
		</form>
	{:else if setup}
		<form class="mt-3 grid max-w-md gap-3" onsubmit={enable}>
			<p class="text-sm">{t('tfa.scan')}</p>
			<!-- Siempre negro sobre blanco y con margen: si no, algunos teléfonos no lo leen. -->
			<svg viewBox="-4 -4 {setup.qr_size + 8} {setup.qr_size + 8}" class="w-56 rounded" style="background:#fff" role="img" aria-label={t('tfa.qr')} shape-rendering="crispEdges"><path d={setup.qr_path} fill="#000" /></svg>
			<p class="text-sm">{t('tfa.byHand')} <code class="break-all">{setup.secret}</code></p>
			<div>
				<label for="tfa-code" class="mb-1 block text-sm font-medium">{t('tfa.code')}</label>
				<input id="tfa-code" class="input w-full" inputmode="numeric" autocomplete="one-time-code" required bind:value={code} aria-invalid={!!fieldErr.code} />
				{#if fieldErr.code}<p class="mt-1 text-sm text-red-800">{fieldErr.code}</p>{/if}
			</div>
			{@render passwordField()}
			<div class="flex gap-2">
				<button class="btn btn-primary" disabled={busy}>{t('tfa.turnOn')}</button>
				<button type="button" class="btn" onclick={() => (setup = null)}>{t('common.cancel')}</button>
			</div>
		</form>
	{:else}
		<button type="button" class="btn btn-primary mt-3" disabled={busy} onclick={start}>{t('tfa.turnOn')}</button>
	{/if}
</section>
