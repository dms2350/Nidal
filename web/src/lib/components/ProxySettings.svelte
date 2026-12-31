<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type ProxyView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let saved = $state.raw<ProxyView | null>(null);
	let address = $state('');
	let username = $state('');
	let password = $state('');
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	let busy = $state(false);
	let done = $state(false);

	let editable = $derived(can('Sys.Modify'));
	// La guardada solo sirve para el mismo servidor y el mismo usuario.
	let kept = $derived(!!saved?.has_password && address === saved.address && username === saved.username);

	function show(p: ProxyView) {
		saved = p;
		address = p.address;
		username = p.username;
		password = '';
	}

	onMount(async () => {
		try {
			show(await api<ProxyView>('GET', '/api/proxy'));
		} catch (e) {
			error = errorText(e);
		}
	});

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = null;
		done = false;
		fieldErr = {};
		try {
			show(await api<ProxyView>('PUT', '/api/proxy', { address, username, password: password || null }));
			done = true;
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-400">{fieldErr[field]}</p>{/if}
{/snippet}

<ErrorBanner message={error} />
{#if saved}
	<form class="card mt-4 grid max-w-2xl gap-4 sm:grid-cols-2" onsubmit={save} aria-labelledby="proxy-h">
		<div class="sm:col-span-2">
			<h2 id="proxy-h">{t('proxy.title')}</h2>
			<p class="mt-1 text-sm text-slate-600">{t('proxy.help')}</p>
		</div>
		<div class="sm:col-span-2">
			<label for="p-address" class="mb-1 block text-sm font-medium">{t('proxy.address')}</label>
			<input id="p-address" class="input font-mono" placeholder="http://proxy.lan:3128" readonly={!editable} bind:value={address} aria-describedby="p-address-help" aria-invalid={!!fieldErr.address} />
			<p id="p-address-help" class="mt-1 text-xs text-slate-600">{t('proxy.addressHelp')}</p>
			{@render problem('address')}
		</div>
		<div>
			<label for="p-user" class="mb-1 block text-sm font-medium">{t('proxy.user')}</label>
			<input id="p-user" class="input" autocomplete="off" readonly={!editable} bind:value={username} aria-invalid={!!fieldErr.username} />
			{@render problem('username')}
		</div>
		{#if editable}
			<div>
				<label for="p-pass" class="mb-1 block text-sm font-medium">{t('proxy.password')}</label>
				<input id="p-pass" type="password" class="input" autocomplete="new-password" placeholder={kept ? t('proxy.kept') : ''} bind:value={password} aria-invalid={!!fieldErr.password} />
				{@render problem('password')}
			</div>
			<div class="flex items-center gap-3 sm:col-span-2">
				<button class="btn btn-primary" disabled={busy}>{t('proxy.save')}</button>
				{#if done}<p role="status" class="text-sm text-green-800">{t(saved.address ? 'proxy.saved' : 'proxy.off')}</p>{/if}
			</div>
		{/if}
	</form>
{/if}
