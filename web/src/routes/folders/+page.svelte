<script lang="ts">
	import { page } from '$app/state';
	import { api, ApiError, errorText, type SharedFolder } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { byName } from '#lib/stores/vms.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let base = $derived(`/api/nodes/${encodeURIComponent(node)}/folders`);
	let folders = $state.raw<SharedFolder[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);
	let name = $state('');
	let path = $state('');
	let comment = $state('');
	let fieldErr = $state<Record<string, string>>({});

	async function load(id: string, url: string) {
		const list = await api<SharedFolder[]>('GET', url);
		if (id !== node) return;
		folders = list;
		loaded = true;
	}

	$effect(() => {
		folders = [];
		loaded = false;
		error = null;
		load(node, base).catch((e) => (error = errorText(e)));
	});

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		fieldErr = {};
		try {
			await f();
			await load(node, base);
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	function add(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			await api('POST', base, { name, path, comment });
			name = path = comment = '';
		});
	}
</script>

{#snippet field(id: 'name' | 'path' | 'comment', label: string, help?: string)}
	<div>
		<label for="f-{id}" class="mb-1 block text-sm font-medium">{label}</label>
		{#if id === 'name'}<input id="f-name" class="input" bind:value={name} maxlength="32" placeholder="fotos" required autocomplete="off" aria-invalid={!!fieldErr.name} aria-describedby="f-name-help" />
		{:else if id === 'path'}<input id="f-path" class="input" bind:value={path} placeholder="/srv/fotos" required autocomplete="off" aria-invalid={!!fieldErr.path} aria-describedby="f-path-help" />
		{:else}<input id="f-comment" class="input" bind:value={comment} maxlength="200" aria-invalid={!!fieldErr.comment} />{/if}
		{#if fieldErr[id]}<p class="mt-1 text-sm text-red-800">{fieldErr[id]}</p>{/if}
		{#if help}<p id="f-{id}-help" class="mt-1 text-xs text-slate-600">{help}</p>{/if}
	</div>
{/snippet}

<svelte:head><title>{t('nav.folders')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.folders')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('fo.intro')}</p>
<ErrorBanner message={error} />

<section class="card table-wrap mt-3" aria-label={t('nav.folders')}>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('disks.path')}</th><th>{t('nt.comment')}</th><th>{t('nav.vms')}</th>{#if can('Sys.Modify')}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each folders as f (f.name)}
				<tr>
					<td>{f.name}</td>
					<td class="break-all whitespace-normal"><code>{f.path}</code></td>
					<td class="whitespace-normal">{f.comment}</td>
					<td class="whitespace-normal">{f.vms.map(byName).join(', ') || '–'}</td>
					{#if can('Sys.Modify')}
						<td><Actions of={f.name} items={[{ icon: 'trash', label: t('st.remove'), name: t('nt.removeLabel', { name: f.name }), hint: f.vms.length ? t('fo.used') : undefined, danger: true, disabled: busy || !!f.vms.length, run: () => confirm(t('fo.confirm', { name: f.name })) && act(() => api('DELETE', `${base}/${encodeURIComponent(f.name)}`)) }]} /></td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{error && !loaded ? '–' : t(loaded ? 'fo.none' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

{#if can('Sys.Modify')}
	<form class="card mt-4 grid gap-3 sm:grid-cols-3" onsubmit={add}>
		<h2 class="sm:col-span-3">{t('fo.add')}</h2>
		{@render field('name', t('col.name'), t('fo.nameHelp'))}
		{@render field('path', t('disks.path'), t('fo.pathHelp'))}
		{@render field('comment', t('nt.comment'))}
		<div class="sm:col-span-3"><button class="btn btn-primary" disabled={busy}>{t('fo.add')}</button></div>
	</form>
{/if}
