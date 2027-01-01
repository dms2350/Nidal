<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type NodeThinPool } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { storeHref } from '#lib/storage.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let pools = $state.raw<NodeThinPool[] | null>(null);
	let error = $state<string | null>(null);

	function load(id: string) {
		api<NodeThinPool[]>('GET', '/api/thin-pools').then(
			(all) => id === node && (pools = all.filter((p) => p.node === id)),
			(e) => id === node && (error = errorText(e))
		);
	}
	$effect(() => {
		pools = null;
		error = null;
		load(node);
	});

	/** Lo que se va a quitar. */
	let target = $state('');
	let typed = $state('');
	let busy = $state(false);
	let failed = $state<string | null>(null);
	let dialog = $state<HTMLDialogElement>();
	let canRemove = $derived(can('Sys.Modify') && can('Datastore.Allocate'));

	function ask(name: string) {
		target = name;
		typed = '';
		failed = null;
		dialog?.showModal();
	}
	async function remove(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		failed = null;
		try {
			await api('DELETE', `/api/nodes/${encodeURIComponent(node)}/thin-pools/${encodeURIComponent(target.split('/')[0])}`);
			dialog?.close();
			load(node);
		} catch (err) {
			failed = errorText(err);
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('nav.thin')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.thin')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('thin.intro')} <a class="link" href="/disks?node={encodeURIComponent(node)}">{t('nav.hostDisks')}</a>.</p>
<ErrorBanner message={error} />

{#snippet use(used: number, size: number, label: string)}
	{#if size}
		<div class="min-w-32"><div class="flex items-center gap-2"><UsageBar pct={(used / size) * 100} {label} /><span class="text-xs">{formatPct((used / size) * 100)}</span></div><div class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(size), pct: formatBytes(used) })}</div></div>
	{:else}–{/if}
{/snippet}

<section class="card table-wrap mt-3" aria-label={t('nav.thin')}>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('thin.data')}</th><th>{t('thin.meta')}</th><th>{t('thin.volumes')}</th>{#if canRemove}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each pools ?? [] as p (p.name)}
				<tr>
					<td><a class="link" href={storeHref(p.name, node)}>{p.name}</a></td>
					<td>{@render use(p.used ?? 0, p.size, `${t('thin.data')}: ${p.name}`)}</td>
					<td>{@render use(p.meta_used ?? 0, p.meta_size ?? 0, `${t('thin.meta')}: ${p.name}`)}</td>
					<td>{p.volumes}</td>
					{#if canRemove}<td><Actions of={p.name} items={[p.name.endsWith('/vms') && { icon: 'trash', label: t('rs.remove'), name: `${t('rs.remove')}: ${p.name}`, hint: !!p.volumes ? t('rs.notEmpty') : undefined, danger: true, disabled: !!p.volumes, run: () => ask(p.name) }]} /></td>{/if}
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{error ? '–' : t(pools ? 'thin.none' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>
<p class="mt-3 text-sm text-slate-600">{t('thin.note')}</p>

<dialog bind:this={dialog} class="m-auto w-full max-w-md rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="rm-h">
	<form class="grid gap-3" onsubmit={remove}>
		<h2 id="rm-h">{t('rs.title', { name: target })}</h2>
		<p class="text-sm">{t('rs.help')}</p>
		<ErrorBanner message={failed} />
		<div>
			<label for="rm-name" class="block text-sm">{t('pw.type', { name: target })}</label>
			<input id="rm-name" class="input" bind:value={typed} autocomplete="off" />
		</div>
		<div class="flex justify-end gap-2">
			<button type="button" class="btn" onclick={() => dialog?.close()}>{t('common.cancel')}</button>
			<button class="btn btn-danger" disabled={typed !== target || busy}>{t('rs.remove')}</button>
		</div>
	</form>
</dialog>
