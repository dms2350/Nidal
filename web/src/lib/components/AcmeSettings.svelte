<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type AcmeRequest, type AcmeView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';

	/** `manual`: hay un certificado puesto a mano, que el nuevo sustituye. `onissued`: se ha puesto uno nuevo. */
	let { manual, onissued }: { manual: boolean; onissued: () => unknown } = $props();

	let loaded = $state(false);
	let saved = $state.raw<AcmeView | null>(null);
	let email = $state('');
	let authority = $state<AcmeRequest['authority']>('letsencrypt');
	let domain = $state('');
	let provider = $state<AcmeRequest['provider']>('duckdns');
	let token = $state('');
	let wait = $state(30);
	/** Condiciones a la vista, de qué autoridad, y si se aceptan. */
	let terms = $state.raw<{ of: string; url: string } | null>(null);
	let accepted = $state(false);
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	let busy = $state(false);
	let done = $state('');

	let editable = $derived(can('Sys.Modify'));
	// La guardada solo sirve para el mismo proveedor, y lo aceptado, para la misma cuenta.
	let kept = $derived(!!saved?.has_token && provider === saved.provider);
	let agreed = $derived(!!saved && email.trim() === saved.email && authority === saved.authority);
	// Se pide con lo guardado, no con lo que está a medio escribir.
	let dirty = $derived(!agreed || !!token || domain !== saved?.domain || provider !== saved.provider || wait !== saved.wait_secs);
	let shown = $derived(terms?.of === authority ? terms.url : null);

	function show(v: AcmeView | null) {
		saved = v;
		token = '';
		terms = null;
		accepted = false;
		if (v) ({ email, authority, domain, provider, wait_secs: wait } = v);
	}

	onMount(() => {
		let timer: ReturnType<typeof setTimeout>;
		let gone = false;
		// Solo cambia el estado: lo que se esté escribiendo no se toca.
		async function watch() {
			if (saved?.running) {
				try {
					const v = await api<AcmeView | null>('GET', '/api/acme');
					saved = v;
					if (v && !v.running) {
						done = v.error ? '' : t('acme.issued');
						onissued();
					}
				} catch {
					// Se vuelve a intentar.
				}
			}
			if (!gone) timer = setTimeout(watch, 2000);
		}
		(async () => {
			try {
				show(await api<AcmeView | null>('GET', '/api/acme'));
				loaded = true;
			} catch (e) {
				error = errorText(e);
			}
			watch();
		})();
		return () => {
			gone = true;
			clearTimeout(timer);
		};
	});

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		done = '';
		fieldErr = {};
		try {
			await f();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	function save(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			const body: AcmeRequest = { email, authority, domain, provider, token: token || null, wait_secs: wait, accepted_terms: accepted ? shown : null };
			show(await api<AcmeView>('PUT', '/api/acme', body));
			done = t('acme.saved');
		});
	}

	const seeTerms = () =>
		act(async () => {
			const of = authority;
			accepted = false;
			terms = { of, ...(await api<{ url: string }>('GET', `/api/acme/terms?authority=${of}`)) };
		});

	function order() {
		if (manual && !saved?.enabled && !confirm(t('acme.confirmReplace'))) return;
		act(async () => {
			await api('POST', '/api/acme/order');
			saved = await api<AcmeView | null>('GET', '/api/acme');
		});
	}

	function forget() {
		if (!confirm(t('acme.confirmForget'))) return;
		act(async () => {
			await api('DELETE', '/api/acme');
			show(null);
			done = t('acme.forgotten');
		});
	}
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-800">{fieldErr[field]}</p>{/if}
{/snippet}

<ErrorBanner message={error} />
{#if loaded}
	<section class="card mt-4" aria-labelledby="acme-h">
		<h2 id="acme-h">{t('acme.title')}</h2>
		<p class="mt-1 max-w-3xl text-sm text-slate-600">{t('acme.intro')}</p>
		<details class="mt-2 max-w-3xl text-sm">
			<summary class="cursor-pointer font-medium">{t('acme.need')}</summary>
			<ul class="mt-1 list-disc space-y-1 pl-5 text-slate-600">
				<li>{t('acme.need1')}</li>
				<li>{t('acme.need2')}</li>
				<li>{t('acme.need3')}</li>
			</ul>
		</details>

		{#if saved}
			<div class="mt-3 text-sm" role="status">
				{#if saved.running}
					<p>{t('acme.running', { domain: saved.domain })} <a class="link" href="/tasks">{t('nav.tasks')}</a></p>
				{:else}
					{#if saved.error}
						<p class="text-red-800">{t('acme.failed', { date: formatTime(saved.last_at ?? 0) })} {tr(saved.error)}</p>
					{/if}
					{#if saved.enabled && saved.next_at}
						<p>{t(saved.error ? 'acme.retry' : 'acme.renews', { date: formatTime(saved.next_at) })}</p>
					{:else}
						<p>{t('acme.idle')}</p>
					{/if}
				{/if}
			</div>
		{/if}

		<form class="mt-4 grid max-w-2xl gap-4 sm:grid-cols-2" onsubmit={save}>
			<div>
				<label for="a-domain" class="mb-1 block text-sm font-medium">{t('acme.domain')}</label>
				<input id="a-domain" class="input" required placeholder={provider === 'duckdns' ? 'micasa.duckdns.org' : 'nidal.midominio.es'} autocapitalize="none" spellcheck="false" readonly={!editable} bind:value={domain} aria-invalid={!!fieldErr.domain} />
				{@render problem('domain')}
			</div>
			<div>
				<label for="a-provider" class="mb-1 block text-sm font-medium">{t('acme.provider')}</label>
				<select id="a-provider" class="input" disabled={!editable} bind:value={provider}>
					<option value="duckdns">DuckDNS</option>
					<option value="cloudflare">Cloudflare</option>
				</select>
			</div>
			{#if editable}
				<div class="sm:col-span-2">
					<label for="a-token" class="mb-1 block text-sm font-medium">{t(provider === 'duckdns' ? 'acme.duckToken' : 'acme.cfToken')}</label>
					<input id="a-token" type="password" class="input" autocomplete="new-password" required={!kept} placeholder={kept ? t('proxy.kept') : ''} bind:value={token} aria-describedby="a-token-help" aria-invalid={!!fieldErr.token} />
					<p id="a-token-help" class="mt-1 text-xs text-slate-600">{t(provider === 'duckdns' ? 'acme.duckHelp' : 'acme.cfHelp')}</p>
					{@render problem('token')}
				</div>
			{/if}
			<div>
				<label for="a-email" class="mb-1 block text-sm font-medium">{t('acme.email')}</label>
				<input id="a-email" type="email" class="input" required readonly={!editable} bind:value={email} aria-invalid={!!fieldErr.email} />
				{@render problem('email')}
			</div>
			<div>
				<label for="a-authority" class="mb-1 block text-sm font-medium">{t('acme.authority')}</label>
				<select id="a-authority" class="input" disabled={!editable} bind:value={authority} aria-describedby="a-authority-help">
					<option value="letsencrypt">Let's Encrypt</option>
					<option value="staging">{t('acme.staging')}</option>
				</select>
				{#if authority === 'staging'}<p id="a-authority-help" class="mt-1 text-xs text-slate-600">{t('acme.stagingHelp')}</p>{/if}
			</div>
			<div class="sm:col-span-2">
				<label for="a-wait" class="mb-1 block text-sm font-medium">{t('acme.wait')}</label>
				<input id="a-wait" type="number" min="0" max="600" required class="input w-28" readonly={!editable} bind:value={wait} aria-describedby="a-wait-help" aria-invalid={!!fieldErr.wait_secs} />
				<p id="a-wait-help" class="mt-1 text-xs text-slate-600">{t('acme.waitHelp')}</p>
				{@render problem('wait_secs')}
			</div>
			<div class="text-sm sm:col-span-2">
				{#if agreed && saved}
					<p>{t('acme.agreed', { date: formatTime(saved.terms_at) })} <a class="link" href={saved.terms} target="_blank" rel="noreferrer">{t('acme.terms')}</a></p>
				{:else if shown}
					<label class="flex items-start gap-2">
						<input type="checkbox" class="mt-1" bind:checked={accepted} />
						<span>{t('acme.accept')} <a class="link" href={shown} target="_blank" rel="noreferrer">{t('acme.terms')}</a></span>
					</label>
				{:else if editable}
					<p class="mb-1">{t('acme.termsFirst')}</p>
					<button type="button" class="btn btn-sm" disabled={busy} onclick={seeTerms}>{t('acme.seeTerms')}</button>
				{/if}
				{@render problem('accepted_terms')}
			</div>
			{#if editable}
				<div class="flex flex-wrap items-center gap-2 sm:col-span-2">
					<button class="btn btn-primary" disabled={busy || saved?.running || (!agreed && !accepted)}>{t('common.save')}</button>
					{#if saved}
						<button type="button" class="btn" disabled={busy || saved.running || dirty} onclick={order}>{t('acme.order')}</button>
						<button type="button" class="btn btn-danger" disabled={busy || saved.running} onclick={forget}>{t('acme.forget')}</button>
					{/if}
				</div>
				<p role="status" class="text-sm text-green-800 sm:col-span-2">{done}</p>
			{/if}
		</form>
	</section>
{/if}
