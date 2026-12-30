<script lang="ts">
	import { api, ApiError, errorText } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { joinUrl } from '#lib/cluster.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	/** Al unirse, esta web deja de responder. */
	let { onjoined }: { onjoined: () => void } = $props();

	let info = $state('');
	let name = $state('');
	let url = $state(location.origin);
	let busy = $state(false);
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	/** Dirección del otro Nidal, una vez unido. */
	let done = $state<string | null>(null);

	async function join(e: SubmitEvent) {
		e.preventDefault();
		if (!confirm(t('join.confirm'))) return;
		busy = true;
		error = null;
		fieldErr = {};
		try {
			await api('POST', '/api/join', { info, name, url });
			done = joinUrl(info);
			onjoined();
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

<section class="card mt-4" aria-labelledby="jo-h">
	<h2 id="jo-h">{t('join.title')}</h2>
	{#if done !== null}
		<p role="status">{t('join.done')} {#if done}<a class="link" href={done}>{done}</a>{/if}</p>
	{:else}
		<p class="text-sm text-slate-600">{t('join.intro')}</p>
		<ErrorBanner message={error} />
		<form class="mt-3 grid gap-3 sm:grid-cols-2" onsubmit={join}>
			<div class="sm:col-span-2">
				<label for="jo-info" class="mb-1 block text-sm font-medium">{t('join.info')}</label>
				<textarea id="jo-info" class="input h-24 w-full font-mono text-xs" required bind:value={info} aria-describedby="jo-info-help"></textarea>
				<p id="jo-info-help" class="mt-1 text-xs text-slate-600">{t('join.infoHelp')}</p>
				{@render problem('info')}
			</div>
			<div>
				<label for="jo-name" class="mb-1 block text-sm font-medium">{t('join.name')}</label>
				<input id="jo-name" class="input" required maxlength="63" bind:value={name} placeholder="nodo2" />
				{@render problem('name')}
			</div>
			<div>
				<label for="jo-url" class="mb-1 block text-sm font-medium">{t('join.url')}</label>
				<input id="jo-url" class="input" required bind:value={url} />
				{@render problem('url')}
			</div>
			<div class="sm:col-span-2"><button class="btn btn-danger" disabled={busy}>{t('join.submit')}</button></div>
		</form>
	{/if}
</section>
