<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type CertificateView } from '#lib/api/client.ts';
	import AcmeSettings from '#lib/components/AcmeSettings.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let view = $state.raw<CertificateView>();
	let error = $state<string | null>(null);
	let certErr = $state<string | null>(null);
	let done = $state('');
	let busy = $state(false);
	let cert = $state('');
	let key = $state('');
	/** Poner uno a mano o quitarlo apaga la renovación: se vuelve a leer. */
	let changes = $state(0);

	let rows = $derived(view ? [{ label: t('cert.custom'), c: view.custom }, { label: t('cert.own'), c: view.own }] : []);

	async function load() {
		try {
			view = await api<CertificateView>('GET', '/api/certificate');
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	async function act(f: () => Promise<unknown>, message: string) {
		busy = true;
		error = certErr = null;
		done = '';
		try {
			await f();
			cert = key = '';
			await load();
			changes++;
			done = message;
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) certErr = e.fields.map((f) => f.message).join('. ');
			else error = errorText(e);
		}
		busy = false;
	}

	function save(e: SubmitEvent) {
		e.preventDefault();
		act(() => api('PUT', '/api/certificate', { cert, key }), t('cert.saved'));
	}

	function remove() {
		if (confirm(t('cert.confirmRemove'))) act(() => api('DELETE', '/api/certificate'), t('cert.removed'));
	}

	/** Días que faltan para que caduque. */
	const days = (c: { expires_at: number }) => Math.floor((c.expires_at - Date.now() / 1000) / 86_400);

	async function pick(e: Event & { currentTarget: HTMLInputElement }, set: (text: string) => void) {
		const file = e.currentTarget.files?.[0];
		if (file) set(await file.text());
	}
</script>

{#snippet pem(id: string, label: string, get: () => string, set: (v: string) => void)}
	<div>
		<label for={id} class="mb-1 block text-sm font-medium">{label}</label>
		<textarea {id} class="input h-32 w-full font-mono text-xs" required autocomplete="off" spellcheck="false" bind:value={get, set} aria-invalid={!!certErr}></textarea>
		<input type="file" class="mt-1 text-sm" accept=".pem,.crt,.cer,.key" aria-label={t('cert.file', { what: label })} onchange={(e) => pick(e, set)} />
	</div>
{/snippet}

<svelte:head><title>{t('nav.certificate')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.certificate')}</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-600">{t('cert.intro')}</p>
<ErrorBanner message={error} />
<p role="status" class="text-sm text-green-800">{done}</p>

{#if view}
	<div class="card table-wrap mt-3">
		<table>
			<thead><tr><th></th><th>{t('cert.names')}</th><th>{t('cert.issuer')}</th><th>{t('users.expires')}</th></tr></thead>
			<tbody>
				{#each rows as r (r.label)}
					<tr>
						<th scope="row">{r.label}</th>
						{#if r.c}
							<td class="whitespace-normal">{r.c.names.join(', ')}</td>
							<td class="whitespace-normal">{r.c.issuer}</td>
							<td>{formatTime(r.c.expires_at)}{#if days(r.c) < 21}<div class="text-sm text-red-800">{days(r.c) < 0 ? t('users.expired') : t('cert.soon', { n: days(r.c) })}</div>{/if}</td>
						{:else}
							<td colspan="3" class="text-slate-600">{t('cert.none')}</td>
						{/if}
					</tr>
				{/each}
			</tbody>
		</table>
	</div>

	{#key changes}<AcmeSettings manual={!!view.custom} onissued={load} />{/key}

	{#if can('User.Modify')}
		<form class="card mt-4 grid gap-3" onsubmit={save}>
			<h2>{t(view.custom ? 'cert.replace' : 'cert.add')}</h2>
			<p class="text-sm text-slate-600">{t('cert.help')}</p>
			{@render pem('c-cert', t('cert.cert'), () => cert, (v) => (cert = v))}
			{@render pem('c-key', t('cert.key'), () => key, (v) => (key = v))}
			{#if certErr}<p role="alert" class="text-sm text-red-400">{certErr}</p>{/if}
			<div class="flex gap-2">
				<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
				{#if view.custom}<button type="button" class="btn btn-danger" disabled={busy} onclick={remove}>{t('cert.remove')}</button>{/if}
			</div>
		</form>
	{/if}
{:else if !error}
	<p>{t('layout.loading')}</p>
{/if}
