<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type StoreStatus } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { storeHref } from '#lib/storage.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let stores = $state.raw<StoreStatus[] | null>(null);
	let error = $state<string | null>(null);

	function load(id: string) {
		api<StoreStatus[]>('GET', '/api/stores').then(
			(all) => id === node && (stores = all.filter((s) => s.node === id && (s.kind === 'local' || s.kind === 'disk'))),
			(e) => id === node && (error = errorText(e))
		);
	}
	$effect(() => {
		stores = null;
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
			await api('DELETE', `/api/nodes/${encodeURIComponent(node)}/disk-stores/${encodeURIComponent(target)}`);
			dialog?.close();
			load(node);
		} catch (err) {
			failed = errorText(err);
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('nav.diskFolders')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.diskFolders')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('df.intro')} <a class="link" href="/disks?node={encodeURIComponent(node)}">{t('nav.hostDisks')}</a>.</p>
<ErrorBanner message={error} />

<section class="card table-wrap mt-3" aria-label={t('nav.diskFolders')}>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('df.path')}</th><th>{t('node.use')}</th><th>{t('nav.backups')}</th>{#if canRemove}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each stores ?? [] as s (s.name)}
				{@const used = s.total != null && s.free != null ? s.total - s.free : null}
				<tr>
					<td><a class="link" href={storeHref(s.name, node)}>{s.name}</a></td>
					<td><code>{s.kind === 'local' ? '/var/lib/nidal' : `/var/lib/nidal/backup-stores/${s.name}`}</code></td>
					<td>
						{#if used != null && s.total}
							<div class="min-w-32"><div class="flex items-center gap-2"><UsageBar pct={(used / s.total) * 100} label={`${t('node.use')}: ${s.name}`} /><span class="text-xs">{formatPct((used / s.total) * 100)}</span></div><div class="text-xs text-slate-600">{t('dash.of', { total: formatBytes(s.total), pct: formatBytes(used) })}</div></div>
						{:else}–{/if}
					</td>
					<td>{s.backups}</td>
					{#if canRemove}<td><Actions of={s.name} items={[s.kind === 'disk' && { icon: 'trash', label: t('rs.remove'), name: `${t('rs.remove')}: ${s.name}`, hint: s.backups > 0 ? t('rs.notEmpty') : undefined, danger: true, disabled: s.backups > 0, run: () => ask(s.name) }]} /></td>{/if}
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{error ? '–' : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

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
