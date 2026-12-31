<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type BackupView, type ImageView, type Instance, type NodeEntry, type StorePoint, type StoreStatus } from '#lib/api/client.ts';
	import { PERIODS, pick, type Period } from '#lib/chart.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import PeriodPicker from '#lib/components/PeriodPicker.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import StoreState from '#lib/components/StoreState.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct, formatTime, vmLabel } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { storeHolds, storeKind } from '#lib/storage.ts';

	let name = $derived(page.params.name ?? '');
	let node = $derived(page.url.searchParams.get('node'));

	let store = $state.raw<StoreStatus>();
	let nodes = $state.raw<NodeEntry[]>([]);
	let vms = $state.raw<Instance[]>([]);
	let backups = $state.raw<BackupView[]>([]);
	let images = $state.raw<ImageView[]>([]);
	let points = $state.raw<StorePoint[]>([]);
	let period = $state<Period>('day');
	let peaks = $state(false);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	// En un almacén de todos los nodos, `?node=` solo dice desde dónde se ha entrado.
	const mine = (s: { store: string; node: string }, st: StoreStatus) => s.store === st.name && (!st.node || s.node === st.node);
	const nodeName = (id: string) => nodes.find((n) => n.id === id)?.name ?? id;

	$effect(() => {
		const [wanted, from] = [name, node];
		let stale = false;
		store = undefined;
		loaded = false;
		const load = async () => {
			try {
				const [all, v, b, i, n] = await Promise.all([
					api<StoreStatus[]>('GET', '/api/stores'),
					api<Instance[]>('GET', '/api/instances'),
					api<BackupView[]>('GET', '/api/backups'),
					api<ImageView[]>('GET', '/api/images'),
					can('Sys.Audit') ? api<NodeEntry[]>('GET', '/api/nodes') : []
				]);
				if (stale) return;
				const st = all.find((s) => s.name === wanted && (!s.node || s.node === from));
				store = st;
				nodes = n;
				vms = st ? v.filter((x) => mine(x, st)) : [];
				backups = st ? b.filter((x) => mine(x, st)) : [];
				images = st?.kind === 'local' ? i.filter((x) => x.nodes.includes(st.node ?? '')) : [];
				error = null;
			} catch (e) {
				if (!stale) error = errorText(e);
			}
			loaded = true;
		};
		load();
		const timer = setInterval(load, 10_000);
		return () => {
			stale = true;
			clearInterval(timer);
		};
	});

	let owner = $derived(store?.node);
	let known = $derived(!!store);
	$effect(() => {
		if (!known) return;
		const path = `/api/stores/${encodeURIComponent(name)}/metrics?period=${period}&max=${peaks}${owner ? `&node=${encodeURIComponent(owner)}` : ''}`;
		let stale = false;
		points = [];
		const load = async () => {
			try {
				const list = await api<StorePoint[]>('GET', path);
				if (!stale) points = list;
			} catch (e) {
				if (!stale) error = errorText(e);
			}
		};
		load();
		// Hay un punto nuevo cada 5 minutos.
		const timer = setInterval(load, 60_000);
		return () => {
			stale = true;
			clearInterval(timer);
		};
	});

	let used = $derived(store?.total && store.free != null ? store.total - store.free : null);
	let pct = $derived(used != null && store?.total ? (used / store.total) * 100 : 0);
</script>

<svelte:head><title>{t('tree.store', { name })} · Nidal</title></svelte:head>

<p class="mb-2"><a class="link" href="/stores">← {t('nav.stores')}</a></p>
<div class="mb-4 flex flex-wrap items-center gap-x-4 gap-y-1">
	<h1>{t('tree.store', { name })}</h1>
	{#if store}<StoreState {store} />{/if}
</div>
<ErrorBanner message={error} />

{#if store}
	{#each store.problems as p (p.node)}<p class="mb-2 text-sm text-red-800">{#if !store.node}{nodeName(p.node)}:{' '}{/if}{p.message}</p>{/each}
	<section class="card" aria-labelledby="st-h">
		<h2 id="st-h">{t('tab.summary')}</h2>
		<dl class="mt-2 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			<dt class="text-slate-600">{t('bk.kind')}</dt><dd>{t(storeKind[store.kind])}</dd>
			<dt class="text-slate-600">{t('st.holds')}</dt><dd>{t(storeHolds[store.kind])}</dd>
			{#if store.target}<dt class="text-slate-600">{t('st.target')}</dt><dd class="break-all"><code>{store.target}</code></dd>{/if}
			<dt class="text-slate-600">{t('col.node')}</dt><dd>{store.node ? nodeName(store.node) : t('st.allNodes')}</dd>
			{#if used != null}
				<dt class="text-slate-600">{t('st.space')}</dt>
				<dd>
					<div class="flex max-w-xs items-center gap-2"><UsageBar {pct} label={t('st.use', { name })} /><span class="w-12 shrink-0 text-right text-xs">{formatPct(pct)}</span></div>
					{t('st.free', { free: formatBytes(store.free ?? 0), total: formatBytes(store.total ?? 0) })}
				</dd>
			{/if}
		</dl>
	</section>

	<PeriodPicker bind:period bind:peaks empty={!points.length} />
	<div class="card mt-4">
		<Chart range={period === 'hour' ? undefined : PERIODS[period]} title={t(store.kind === 's3' ? 'st.backupSpace' : 'st.space')} unit="bytes" max={store.total ?? undefined} series={[{ label: t('st.used'), color: 'violet', samples: pick(points, (p) => p.used_bytes) }]} />
	</div>

	{#if store.kind !== 's3' && store.kind !== 'disk'}
		<section class="card table-wrap mt-4" aria-labelledby="vms-h">
			<h2 id="vms-h">{t('st.vmsHere')}</h2>
			{#if vms.length}
				<table>
					<thead><tr><th>{t('col.name')}</th><th>{t('col.state')}</th><th>{t('col.node')}</th><th>{t('st.diskSize')}</th></tr></thead>
					<tbody>
						{#each vms as vm (vm.id)}
							<tr>
								<td><a class="link" href="/vms/{vm.id}?tab=hardware">{vmLabel(vm)}</a></td>
								<td><StateBadge state={vm.observed_state} /></td>
								<td>{vm.node_name}</td>
								<td>{vm.disk_gb + vm.data_disks.reduce((n, d) => n + d.size_gb, 0)} GB</td>
							</tr>
						{/each}
					</tbody>
				</table>
			{:else}<p class="text-sm text-slate-600">{t('st.noVms')}</p>{/if}
		</section>
	{/if}

	{#if store.kind !== 'lvm'}
		<section class="card table-wrap mt-4" aria-labelledby="bk-h">
			<h2 id="bk-h">{t('nav.backups')}</h2>
			{#if backups.length}
				<table>
					<thead><tr><th>VM</th><th>{t('bk.date')}</th><th>{t('col.size')}</th><th>{t('bk.origin')}</th></tr></thead>
					<tbody>
						{#each backups as b (b.id)}
							<tr>
								<td>{#if b.instance_id}<a class="link" href="/vms/{b.instance_id}?tab=copias">{vmLabel({ number: b.instance_number, name: b.instance_name })}</a>{:else}{vmLabel({ number: b.instance_number, name: b.instance_name })} <span class="text-xs text-slate-600">({t('bk.deletedVm')})</span>{/if}</td>
								<td>{formatTime(b.created_at)}{#if b.protected}{' '}<span class="text-xs text-slate-600" title={t('bk.protectedTitle')}>({t('bk.protected')})</span>{/if}{#if b.notes}<span class="block text-xs text-slate-600 whitespace-normal">{b.notes}</span>{/if}</td>
								<td>{formatBytes(b.size_bytes)}</td>
								<td>{b.job ?? t('bk.manual')}</td>
							</tr>
						{/each}
					</tbody>
				</table>
				<p class="mt-2 text-sm"><a class="link" href="/backups">{t('st.manageBackups')}</a></p>
			{:else}<p class="text-sm text-slate-600">{t('bk.none')}</p>{/if}
		</section>
	{/if}

	{#if store.kind === 'local'}
		<section class="card table-wrap mt-4" aria-labelledby="img-h">
			<h2 id="img-h">{t('nav.images')}</h2>
			{#if images.length}
				<table>
					<thead><tr><th>{t('col.name')}</th><th>{t('col.format')}</th><th>{t('col.size')}</th></tr></thead>
					<tbody>
						{#each images as img (img.name)}
							<tr><td>{img.name}</td><td>{img.format === 'iso' ? 'ISO' : img.format === 'container' ? t('ct.template') : 'qcow2'}</td><td>{formatBytes(img.size_bytes)}</td></tr>
						{/each}
					</tbody>
				</table>
				<p class="mt-2 text-sm"><a class="link" href="/images?node={encodeURIComponent(store.node ?? '')}">{t('st.manageImages')}</a></p>
			{:else}<p class="text-sm text-slate-600">{t('node.noImages')}</p>{/if}
		</section>
	{/if}
{:else if loaded && !error}
	<p class="card">{t('st.notFound', { name })}</p>
{:else if !loaded}
	<p class="text-slate-600">{t('layout.loading')}</p>
{/if}
