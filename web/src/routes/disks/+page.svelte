<script lang="ts">
	import { page } from '$app/state';
	import { api, ApiError, errorText, type HostDisk } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct, formatUptime } from '#lib/format.ts';
	import { i18n, t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { storeHref } from '#lib/storage.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let disks = $state<HostDisk[]>([]);
	/** Disco con sus datos a la vista. */
	let open = $state<string | null>(null);
	let shown = $derived(disks.find((d) => d.path === open));
	let loading = $state(true);
	let error = $state<string | null>(null);

	let dialog = $state<HTMLDialogElement>();
	/** Disco vacío donde se va a crear un almacén. */
	let target = $state('');
	let purpose = $state<'vms' | 'backups'>('vms');
	let name = $state('');
	let typed = $state('');
	let busy = $state(false);
	let failed = $state<string | null>(null);
	/** Almacén recién creado, y su nodo. */
	let created = $state<{ name: string; node: string } | null>(null);
	let canCreate = $derived(can('Sys.Modify') && can('Datastore.Allocate'));

	function ask(path: string) {
		target = path;
		name = typed = '';
		failed = null;
		dialog?.showModal();
	}

	async function create(e: SubmitEvent) {
		e.preventDefault();
		const id = node;
		busy = true;
		failed = null;
		try {
			await api('POST', `/api/nodes/${encodeURIComponent(id)}/${purpose === 'vms' ? 'thin-pools' : 'disk-stores'}`, { disk: typed, name });
			created = { name: purpose === 'vms' ? `${name}/vms` : name, node: id };
			dialog?.close();
			if (id === node) load(id);
		} catch (e) {
			failed = e instanceof ApiError && e.fields.length ? e.fields.map((f) => f.message).join(' ') : errorText(e);
		}
		busy = false;
	}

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
		created = null;
		dialog?.close();
		load(node);
	});

	const kind = (d: HostDisk) =>
		(d.bus === 'nvme' ? 'NVMe' : d.rotational ? t('hd.hdd') : 'SSD') + (d.bus && d.bus !== 'nvme' ? ` · ${d.bus.toUpperCase()}` : '');
	const use = (d: HostDisk) => d.uses.join(', ') || t(d.empty ? 'hd.empty' : 'hd.unused');
</script>

<svelte:head><title>{t('nav.hostDisks')} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-center gap-4">
	<h1>{t('nav.hostDisks')}</h1>
	<Actions items={[{ icon: 'reboot', label: t('hd.reload'), disabled: loading, run: () => load(node) }]} />
</div>
<ErrorBanner message={error} />
{#if created}<p role="status" class="mt-3 text-sm">{t('hd.created')} <a class="link" href={storeHref(created.name, created.node)}>{created.name}</a></p>{/if}

{#snippet badge(ok: boolean | null | undefined)}
	{#if ok == null}<span class="text-slate-600">{t('hd.unknown')}</span>
	{:else}<span class="inline-flex items-center gap-1.5"><StateDot state={ok ? 'running' : 'error'} text={t(ok ? 'common.ok' : 'hd.failing')} /><span aria-hidden="true">{t(ok ? 'common.ok' : 'hd.failing')}</span></span>{/if}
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
						<Actions
							of={d.path}
							items={[
								!!h?.values.length && { icon: 'eye', label: t('hd.details'), name: `${t('hd.details')}: ${d.path}`, expanded: open === d.path, run: () => (open = open === d.path ? null : d.path) },
								d.empty && canCreate && { icon: 'plus', label: t('hd.createStore'), name: `${t('hd.createStore')}: ${d.path}`, run: () => ask(d.path) }
							]}
						/>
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

<dialog bind:this={dialog} class="m-auto w-full max-w-md rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="pool-h">
	<form class="grid gap-3" onsubmit={create}>
		<h2 id="pool-h">{t('hd.createTitle', { disk: target })}</h2>
		<div>
			<label for="pool-use" class="block text-sm">{t('st.holds')}</label>
			<select id="pool-use" class="input" bind:value={purpose}><option value="vms">{t('hd.forVms')}</option><option value="backups">{t('hd.forBackups')}</option></select>
		</div>
		<p class="text-sm">{t(purpose === 'vms' ? 'hd.vmsHelp' : 'hd.backupsHelp')} {t('hd.createHelp')}</p>
		<ErrorBanner message={failed} />
		<div>
			<label for="pool-name" class="block text-sm">{t('col.name')}</label>
			<input id="pool-name" class="input" bind:value={name} autocomplete="off" maxlength="63" placeholder="datos" required />
			<p class="mt-1 text-xs text-slate-600">{t('hd.nameHelp')}{#if purpose === 'vms'}{' '}{t('hd.createName', { name: name || 'datos' })}{/if}</p>
		</div>
		<div>
			<label for="pool-disk" class="block text-sm">{t('pw.type', { name: target })}</label>
			<input id="pool-disk" class="input" bind:value={typed} autocomplete="off" />
		</div>
		<div class="flex justify-end gap-2">
			<button type="button" class="btn" onclick={() => dialog?.close()}>{t('common.cancel')}</button>
			<button class="btn btn-danger" disabled={typed !== target || busy}>{t('hd.createStore')}</button>
		</div>
	</form>
</dialog>
