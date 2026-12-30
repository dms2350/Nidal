<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, errorText } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import TwoFactor from '#lib/components/TwoFactor.svelte';
	import { session } from '#lib/session.svelte.ts';

	let password = $state('');
	let repeat = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	let done = $state(false);
	let mismatch = $derived(repeat !== '' && repeat !== password);

	async function change(e: SubmitEvent) {
		e.preventDefault();
		if (!session.me || mismatch) return;
		busy = true;
		error = null;
		done = false;
		try {
			await api('PUT', `/api/users/${session.me.id}/password`, { password });
			password = repeat = '';
			done = true;
		} catch (err) {
			error = errorText(err);
		}
		busy = false;
	}

	let vmCount = $derived(Object.keys(session.me?.vm_privileges ?? {}).length);
</script>

<svelte:head><title>{t('nav.account')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.account')}</h1>
{#if session.me}
	<section class="card" aria-labelledby="perm-h">
		<h2 id="perm-h">{session.me.username}</h2>
		<p class="text-sm">
			{#if session.me.privileges.length}
				{t('account.privs', { list: session.me.privileges.join(', ') })}
			{:else}
				{t('account.noPrivs')}
			{/if}
			{#if vmCount}{t(vmCount === 1 ? 'account.vmPriv' : 'account.vmPrivs', { n: vmCount })}{/if}
		</p>
	</section>

	<form class="card mt-3 grid max-w-md gap-3" onsubmit={change} aria-labelledby="pw-h">
		<h2 id="pw-h">{t('account.changePw')}</h2>
		<ErrorBanner message={error} />
		<div>
			<label for="pw" class="mb-1 block text-sm font-medium">{t('account.newPw')}</label>
			<input id="pw" class="input w-full" type="password" autocomplete="new-password" minlength="8" required bind:value={password} />
		</div>
		<div>
			<label for="pw2" class="mb-1 block text-sm font-medium">{t('account.repeat')}</label>
			<input id="pw2" class="input w-full" type="password" autocomplete="new-password" required bind:value={repeat} aria-invalid={mismatch} aria-describedby="pw2-help" />
			<p id="pw2-help" class="mt-1 text-sm {mismatch ? 'text-red-800' : 'text-slate-600'}">{mismatch ? t('account.mismatch') : t('account.min8')}</p>
		</div>
		<div><button class="btn btn-primary" disabled={busy || mismatch || !password}>{t('account.change')}</button></div>
		{#if done}<p role="status" class="text-sm text-green-800">{t('account.changed')}</p>{/if}
	</form>

	<TwoFactor />
{/if}
