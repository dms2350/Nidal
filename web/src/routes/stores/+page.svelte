<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { api, ApiError, errorText, type NodeEntry, type StoreStatus } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import { formatBytes, formatPct } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	const KIND = { local: 'st.local', nfs: 'st.nfs', s3: 'st.s3', lvm: 'st.lvm' } as const;
	const HOLDS = { local: 'st.holdsAll', nfs: 'st.holdsNfs', s3: 'st.holdsS3', lvm: 'st.holdsLvm' } as const;

	let node = $derived(page.url.searchParams.get('node'));
	let all = $state.raw<StoreStatus[]>([]);
	let stores = $derived(all.filter((s) => !node || !s.node || s.node === node));
	let nodes = $state.raw<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	let name = $state('');
	let server = $state('');
	let exported = $state('');
	let kind = $state<'nfs' | 's3'>('nfs');
	const noS3 = () => ({ endpoint: '', region: 'us-east-1', bucket: '', prefix: '', access_key: '', secret_key: '' });
	let s3 = $state(noS3());
	// Almacén S3 al que se le cambian las claves, en el mismo formulario.
	let keysOf = $state<string | null>(null);
	const S3_FIELDS = ['endpoint', 'region', 'bucket', 'prefix', 'access_key', 'secret_key'] as const;
	const S3_LABEL = { endpoint: 'bk.endpoint', region: 'bk.region', bucket: 'bk.bucket', prefix: 'bk.prefix', access_key: 'bk.accessKey', secret_key: 'bk.secretKey' } as const;
	let fieldErr = $state<Record<string, string>>({});

	const nodeName = (id: string) => nodes.find((n) => n.id === id)?.name ?? id;

	async function load() {
		try {
			all = await api<StoreStatus[]>('GET', '/api/stores');
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(() => {
		if (can('Sys.Audit')) api<NodeEntry[]>('GET', '/api/nodes').then((n) => (nodes = n), () => {});
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});

	function reset(keys: string | null = null) {
		keysOf = keys;
		s3 = noS3();
		fieldErr = {};
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		fieldErr = {};
		busy = true;
		try {
			if (keysOf) await api('PUT', `/api/backup-stores/${keysOf}/keys`, { access_key: s3.access_key, secret_key: s3.secret_key });
			else await api('POST', '/api/backup-stores', kind === 's3' ? { name, s3 } : { name, server, export: exported });
			name = server = exported = '';
			reset();
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	async function remove(s: StoreStatus) {
		if (!confirm(t('bk.confirmDeleteStore', { name: s.name }))) return;
		error = null;
		try {
			await api('DELETE', `/api/backup-stores/${s.name}`);
			if (keysOf === s.name) reset();
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}
</script>

<svelte:head><title>{t('nav.stores')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.stores')}</h1>
<ErrorBanner message={error} />

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('bk.kind')}</th><th>{t('col.node')}</th><th>{t('col.state')}</th><th>{t('st.space')}</th><th>VMs</th><th>{t('nav.backups')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
		<tbody>
			{#each stores as s (`${s.node}/${s.name}`)}
				<tr class={[s.problems.length && '[&>td]:border-b-0']}>
					<td>{s.name}{#if s.target}<code class="block text-xs">{s.target}</code>{/if}</td>
					<td>{t(KIND[s.kind])}<span class="block text-xs text-slate-600">{t(HOLDS[s.kind])}</span></td>
					<td>{s.node ? nodeName(s.node) : t('st.allNodes')}</td>
					<td>
						{#if s.problems.length}
							<span class="inline-flex items-center gap-1.5 rounded-full bg-red-100 px-2 py-0.5 text-xs font-medium text-red-900"><span class="h-1.5 w-1.5 rounded-full bg-red-500" aria-hidden="true"></span>{t('st.fails')}</span>
						{:else}
							<span class="inline-flex items-center gap-1.5 rounded-full bg-green-100 px-2 py-0.5 text-xs font-medium text-green-900"><span class="h-1.5 w-1.5 rounded-full bg-green-500" aria-hidden="true"></span>{t('st.ready')}</span>
						{/if}
					</td>
					<td>
						{#if s.total && s.free != null}
							{@const pct = ((s.total - s.free) / s.total) * 100}
							<div class="flex min-w-28 items-center gap-2"><UsageBar {pct} label={t('st.use', { name: s.name })} /><span class="w-12 shrink-0 text-right text-xs">{formatPct(pct)}</span></div>
							<span class="text-xs text-slate-600">{t('st.free', { free: formatBytes(s.free), total: formatBytes(s.total) })}</span>
						{:else}–{/if}
					</td>
					<td>{s.kind === 's3' ? '–' : s.vms}</td>
					<td>{#if s.kind === 'lvm'}–{:else}{s.backups}{#if s.backups}{' '}<span class="text-xs text-slate-600">({formatBytes(s.backup_bytes)})</span>{/if}{/if}</td>
					<td>
						{#if !s.node && can('Datastore.Allocate')}
							{#if s.kind === 's3'}<button type="button" class="btn mr-1" onclick={() => reset(s.name)}>{t('bk.changeKeys')}</button>{/if}
							<button type="button" class="btn btn-danger" aria-label={t('st.removeLabel', { name: s.name })} onclick={() => remove(s)}>{t('st.remove')}</button>
						{/if}
					</td>
				</tr>
				{#if s.problems.length}
					<tr><td colspan="8" class="pt-0 whitespace-normal">{#each s.problems as p (p.node)}<p class="text-sm text-red-800">{#if !s.node}{nodeName(p.node)}:{' '}{/if}{p.message}</p>{/each}</td></tr>
				{/if}
			{:else}
				<tr><td colspan="8" class="text-center text-slate-600">{error ? '–' : loaded ? t('st.none') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

{#if can('Datastore.Allocate')}
	<form class="card mt-4 grid gap-3 sm:grid-cols-4 sm:items-end" onsubmit={save}>
		<h2 class="sm:col-span-4">{keysOf ? t('bk.changeKeysOf', { name: keysOf }) : t('bk.addStore')}</h2>
		{#if !keysOf}
			<div>
				<label for="skind" class="mb-1 block text-sm font-medium">{t('bk.kind')}</label>
				<select id="skind" class="input" bind:value={kind}><option value="nfs">NFS</option><option value="s3">S3</option></select>
			</div>
			<div>
				<label for="sname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
				<input id="sname" class="input" bind:value={name} placeholder="nas" aria-invalid={!!fieldErr.name} />
				{#if fieldErr.name}<p class="mt-1 text-sm text-red-400">{fieldErr.name}</p>{/if}
			</div>
		{/if}
		{#if keysOf || kind === 's3'}
			{#each keysOf ? (['access_key', 'secret_key'] as const) : S3_FIELDS as f (f)}
				<div>
					<label for="s3-{f}" class="mb-1 block text-sm font-medium">{t(S3_LABEL[f])}</label>
					<input id="s3-{f}" class="input" type={f === 'secret_key' ? 'password' : 'text'} autocomplete="off" bind:value={s3[f]} placeholder={f === 'endpoint' ? 'https://s3.eu-west-1.amazonaws.com' : undefined} aria-invalid={!!fieldErr[f]} />
				</div>
			{/each}
			<!-- Debajo y a lo ancho: el motivo que da el servicio puede ser largo. -->
			{#each S3_FIELDS.filter((f) => fieldErr[f]) as f (f)}<p class="text-sm text-red-400 sm:col-span-4">{t(S3_LABEL[f])}: {fieldErr[f]}</p>{/each}
		{:else}
			<div>
				<label for="sserver" class="mb-1 block text-sm font-medium">{t('bk.server')}</label>
				<input id="sserver" class="input" bind:value={server} placeholder="192.168.1.5" aria-invalid={!!fieldErr.server} />
				{#if fieldErr.server}<p class="mt-1 text-sm text-red-400">{fieldErr.server}</p>{/if}
			</div>
			<div>
				<label for="sexport" class="mb-1 block text-sm font-medium">{t('bk.export')}</label>
				<input id="sexport" class="input" bind:value={exported} placeholder="/srv/nidal" aria-invalid={!!fieldErr.export} />
				{#if fieldErr.export}<p class="mt-1 text-sm text-red-400">{fieldErr.export}</p>{/if}
			</div>
		{/if}
		<div class="flex gap-2">
			<button class="btn btn-primary" disabled={busy}>{busy && (keysOf || kind === 's3') ? t('bk.testing') : keysOf ? t('common.save') : t('bk.addStore')}</button>
			{#if keysOf}<button type="button" class="btn" onclick={() => reset()}>{t('common.cancel')}</button>{/if}
		</div>
	</form>
{/if}
<p class="mt-3 text-sm text-slate-600">{t('bk.storesHelp')}</p>
