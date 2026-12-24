<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type HostDisk } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct, formatUptime } from '#lib/format.ts';
	import { i18n, t } from '#lib/i18n/index.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let disks = $state<HostDisk[]>([]);
	/** Disco con sus datos a la vista. */
	let open = $state<string | null>(null);
	let shown = $derived(disks.find((d) => d.path === open));
	let loading = $state(true);
	let error = $state<string | null>(null);

	async function load(id: string) {
		loading = true;
		error = null;
		try {
			const list = await api<HostDisk[]>('GET', `/api/nodes/${encodeURIComponent(id)}/disks`);
			if (id === node) disks = list;
		} catch (e) {
			if (id === node) error = errorText(e);
		}
		if (id === node) loading = false;
	}

	$effect(() => {
		disks = [];
		open = null;
		load(node);
	});

	const kind = (d: HostDisk) =>
		(d.bus === 'nvme' ? 'NVMe' : d.rotational ? t('hd.hdd') : 'SSD') + (d.bus && d.bus !== 'nvme' ? ` · ${d.bus.toUpperCase()}` : '');
	const use = (d: HostDisk) => d.uses.join(', ') || t(d.empty ? 'hd.empty' : 'hd.unused');
</script>

<svelte:head><title>{t('nav.hostDisks')} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-center gap-4">
	<h1>{t('nav.hostDisks')}</h1>
	<button class="btn" disabled={loading} onclick={() => load(node)}>{t('hd.reload')}</button>
</div>
<ErrorBanner message={error} />

{#snippet badge(ok: boolean | null | undefined)}
	{#if ok == null}<span class="text-slate-600">{t('hd.unknown')}</span>
	{:else}<span class="rounded-full px-2 py-0.5 text-xs font-medium {ok ? 'bg-green-100 text-green-900' : 'bg-red-100 text-red-900'}">{t(ok ? 'hd.good' : 'hd.failing')}</span>{/if}
{/snippet}

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('col.disk')}</th><th>{t('col.size')}</th><th>{t('node.use')}</th><th>{t('hd.health')}</th><th>{t('hd.wear')}</th><th>{t('hd.temperature')}</th><th>{t('hd.hours')}</th><th></th></tr></thead>
		<tbody>
			{#each disks as d (d.path)}
				{@const h = d.health}
				<tr>
					<td>
						<code>{d.path}</code>
						{#if d.model}<div>{d.model}</div>{/if}
						{#if d.serial}<div class="min-w-44 max-w-56 text-xs break-all whitespace-normal text-slate-600">{t('hd.serial', { n: d.serial })}</div>{/if}
					</td>
					<td>{formatBytes(d.size)}<div class="text-xs text-slate-600">{kind(d)}</div></td>
					<td class="max-w-56 break-words whitespace-normal">{use(d)}{#if d.table}<div class="text-xs text-slate-600">{d.table === 'dos' ? 'MBR' : d.table.toUpperCase()}</div>{/if}</td>
					<td>{@render badge(h?.passed)}</td>
					<td>
						{#if h?.wear_pct != null}
							<div class="flex min-w-24 items-center gap-2"><UsageBar pct={h.wear_pct} label={`${t('hd.wear')}: ${d.path}`} /><span class="text-xs">{formatPct(h.wear_pct)}</span></div>
						{:else}–{/if}
					</td>
					<td>{h?.temperature != null ? `${h.temperature} °C` : '–'}</td>
					<td>{h?.hours != null ? formatUptime(h.hours * 3600) : '–'}</td>
					<td>
						{#if h?.values.length}
							<button class="btn" aria-expanded={open === d.path} aria-label={`${t('hd.details')}: ${d.path}`} onclick={() => (open = open === d.path ? null : d.path)}>{t('hd.details')}</button>
						{/if}
					</td>
				</tr>
			{:else}
				<tr><td colspan="8" class="text-center text-slate-600">{t(loading ? 'layout.loading' : 'disks.none')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
{#if shown?.health}
	<section class="card table-wrap mt-3 scroll-mt-16" aria-labelledby="smart-h" {@attach (el) => el.scrollIntoView({ block: 'start' })}>
		<h2 id="smart-h">{t('hd.details')}: <code>{shown.path}</code></h2>
		<table>
			<thead><tr><th>Id</th><th>{t('hd.attribute')}</th><th>{t('hd.raw')}</th><th>{t('hd.value')}</th><th>{t('hd.worst')}</th><th>{t('hd.threshold')}</th><th></th></tr></thead>
			<tbody>
				{#each shown.health.values as v, i (i)}
					<tr>
						<td>{v.id ?? '–'}</td><td>{v.name.replaceAll('_', ' ')}</td><td>{v.raw && Number.isSafeInteger(Number(v.raw)) ? Number(v.raw).toLocaleString(i18n.lang) : v.raw}</td>
						<td>{v.value ?? '–'}</td><td>{v.worst ?? '–'}</td><td>{v.threshold ?? '–'}</td>
						<td>{#if v.failing}{@render badge(false)}{/if}</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</section>
{/if}
<p class="mt-3 text-sm text-slate-600">{t('hd.note')}</p>
