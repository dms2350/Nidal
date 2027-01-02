<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { afterNavigate } from '$app/navigation';
	import { api, errorText, type Instance, type NetworkView, type NodeEntry, type StoreStatus } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import Tag from '#lib/components/Tag.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct, formatUptime } from '#lib/format.ts';
	import { t, type Key } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { cell, COLUMNS, DEFAULT_COLUMNS, searchRows, sortRows, type Column, type SearchRow } from '#lib/search.ts';
	import { columnPrefs, saveColumns } from '#lib/stores/columns.svelte.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';

	let nodes = $state.raw<NodeEntry[]>([]);
	let vms = $state.raw<Instance[]>([]);
	let networks = $state.raw<NetworkView[]>([]);
	let stores = $state.raw<StoreStatus[]>([]);
	let q = $state('');
	// La barra superior busca con `?q=`, también estando ya aquí.
	afterNavigate(() => (q = page.url.searchParams.get('q') ?? ''));
	let error = $state<string | null>(null);

	const now = (id: string) => metrics.vms[id]?.at(-1);
	// Desde el menú de un nodo: él, sus VMs y sus almacenes. Las redes no son de ninguno.
	let onNode = $derived(page.url.searchParams.get('node'));
	let found = $derived(
		searchRows(nodes, vms, q, networks, stores).filter((r) => !onNode || (r.host?.id ?? r.vm?.node ?? r.store?.node) === onNode)
	);
	let rows = $derived(columnPrefs.sort ? sortRows(found, columnPrefs.sort, columnPrefs.desc, now) : found);
	let shown = $derived<Column[]>(['name', ...COLUMNS.filter((c) => columnPrefs.columns.includes(c))]);

	onMount(() => {
		metrics.start();
		(async () => {
			try {
				[nodes, vms, networks, stores] = await Promise.all([
					can('Sys.Audit') ? api<NodeEntry[]>('GET', '/api/nodes') : Promise.resolve([]),
					api<Instance[]>('GET', '/api/instances'),
					api<NetworkView[]>('GET', '/api/networks'),
					can('Datastore.Audit') ? api<StoreStatus[]>('GET', '/api/stores') : Promise.resolve([])
				]);
			} catch (e) {
				error = errorText(e);
			}
		})();
		return () => metrics.stop();
	});

	/** De menor a mayor, de mayor a menor y otra vez sin orden. */
	function sortBy(c: Column) {
		if (columnPrefs.sort !== c) saveColumns({ sort: c, desc: false });
		else if (!columnPrefs.desc) saveColumns({ desc: true });
		else saveColumns({ sort: null, desc: false });
	}

	/** El estado es el punto de la primera columna: su orden también sale en ella. */
	const order = (c: Column) => (columnPrefs.sort === c || (c === 'name' && columnPrefs.sort === 'state') ? (columnPrefs.desc ? 'descending' : 'ascending') : undefined);

	function show(c: Column, on: boolean) {
		saveColumns({ columns: COLUMNS.filter((x) => (x === c ? on : columnPrefs.columns.includes(x))) });
	}

	function text(r: SearchRow, c: Column): string {
		const v = cell(r, c, now(r.id));
		if (v === undefined) return '';
		if (c === 'kind') return r.vm?.container ? t('ct.container') : t(`search.kind.${r.kind}`);
		if (c === 'ip') return r.vm?.ip ?? '';
		if (c === 'uptime') return formatUptime(Number(v));
		if (c === 'ram' || c === 'size') return formatBytes(Number(v));
		if (c === 'ha' || c === 'autostart') return t(v ? 'common.yes' : 'common.no');
		return String(v);
	}
</script>

{#snippet sorter(c: Column)}
	<button type="button" class="cursor-pointer uppercase hover:underline" onclick={() => sortBy(c)}>{t(`search.col.${c}` as Key)}{#if columnPrefs.sort === c}<span aria-hidden="true">{columnPrefs.desc ? ' ▼' : ' ▲'}</span>{/if}</button>
{/snippet}

<svelte:head><title>{t('nav.search')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.search')}</h1>
<ErrorBanner message={error} />
<div class="mb-3 flex flex-wrap items-start gap-3">
	<label class="block w-full max-w-md">
		<span class="sr-only">{t('search.filter')}</span>
		<input type="search" class="input w-full" placeholder={t('search.placeholder')} bind:value={q} />
	</label>
	<details>
		<summary class="btn cursor-pointer">{t('search.columns')}</summary>
		<fieldset class="card mt-2 grid gap-x-6 gap-y-1 text-sm sm:grid-cols-3">
			<legend class="sr-only">{t('search.columns')}</legend>
			{#each COLUMNS as c (c)}
				<label class="flex items-center gap-2"><input type="checkbox" bind:checked={() => columnPrefs.columns.includes(c), (on) => show(c, on)} /> {t(`search.col.${c}` as Key)}</label>
			{/each}
			<button type="button" class="btn btn-sm justify-self-start" onclick={() => saveColumns({ columns: DEFAULT_COLUMNS, sort: null, desc: false })}>{t('search.reset')}</button>
		</fieldset>
	</details>
</div>
<div class="card table-wrap">
	<table>
		<thead>
			<tr>
				{#each shown as c (c)}<th aria-sort={order(c)}>{@render sorter(c)}{#if c === 'name'}<span class="font-normal"> · </span>{@render sorter('state')}{/if}</th>{/each}
			</tr>
		</thead>
		<tbody>
			{#each rows as r (r.kind + r.id)}
				<tr>
					{#each shown as c (c)}
						{@const v = cell(r, c, now(r.id))}
						<td>
							{#if c === 'name'}{#if r.vm}<StateDot state={r.vm.observed_state} />{' '}{:else if r.host}<StateDot state={r.host.online ? 'running' : 'error'} text={t(r.host.online ? 'nodes.online' : 'nodes.offline')} />{' '}{/if}<a class="link" href={r.href}>{r.name}</a>
							{:else if c === 'tags'}{#each r.vm?.tags ?? [] as tag (tag)}<span class="mr-1"><Tag {tag} /></span>{/each}
							{:else if c === 'mem' && r.vm && !r.vm.container && typeof v === 'number'}
								<div class="flex min-w-28 items-center gap-2" title={t('vmd.memOnNode')}><UsageBar calm pct={v} label={`${t('vmd.memOnNode')}: ${r.name}`} /><span class="w-12 shrink-0 text-right text-xs">{formatPct(v)}</span></div>
							{:else if (c === 'cpu' || c === 'mem' || c === 'disk') && typeof v === 'number'}
								<div class="flex min-w-28 items-center gap-2"><UsageBar pct={v} label={`${t(`search.col.${c}`)}: ${r.name}`} /><span class="w-12 shrink-0 text-right text-xs">{formatPct(v)}</span></div>
							{:else}{text(r, c)}{/if}
						</td>
					{/each}
				</tr>
			{:else}
				<tr><td colspan={shown.length} class="text-slate-500">{t('search.none')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
