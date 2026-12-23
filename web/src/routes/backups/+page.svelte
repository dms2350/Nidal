<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type BackupJob, type BackupStore, type BackupView, type Instance, type NodeEntry } from '#lib/api/client.ts';
	import { can } from '#lib/session.svelte.ts';
	import { formatBytes, formatTime } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	const DAYS = ['day.0', 'day.1', 'day.2', 'day.3', 'day.4', 'day.5', 'day.6'] as const;

	let backups = $state<BackupView[]>([]);
	let jobs = $state<BackupJob[]>([]);
	let vms = $state<Instance[]>([]);
	// Vacío sin Datastore.Audit: entonces solo se usa `local`.
	let stores = $state<BackupStore[]>([]);
	let sName = $state('');
	let sServer = $state('');
	let sExport = $state('');
	let sKind = $state<'nfs' | 's3'>('nfs');
	const noS3 = () => ({ endpoint: '', region: 'us-east-1', bucket: '', prefix: '', access_key: '', secret_key: '' });
	let s3 = $state(noS3());
	// Almacén S3 al que se le cambian las claves, en el mismo formulario.
	let keysOf = $state<string | null>(null);
	const S3_FIELDS = ['endpoint', 'region', 'bucket', 'prefix', 'access_key', 'secret_key'] as const;
	const S3_LABEL = { endpoint: 'bk.endpoint', region: 'bk.region', bucket: 'bk.bucket', prefix: 'bk.prefix', access_key: 'bk.accessKey', secret_key: 'bk.secretKey' } as const;
	let storeErr = $state<Record<string, string>>({});
	// Copia que se está restaurando como VM nueva.
	let fresh = $state<BackupView | null>(null);
	let newName = $state('');
	let newNode = $state('');
	let newStore = $state('local');
	let nodes = $state<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Formulario de tarea programada (nueva o editando `editId`).
	let editId = $state<string | null>(null);
	let name = $state('');
	let days = $state<number[]>([1, 2, 3, 4, 5]);
	let time = $state('03:00');
	let picked = $state<string[]>([]);
	let keep = $state(7);
	let enabled = $state(true);
	let incremental = $state(false);
	let verify = $state(false);
	let jstore = $state('local');
	let fieldErr = $state<Record<string, string>>({});

	async function load() {
		try {
			[backups, jobs, vms, stores, nodes] = await Promise.all([
				api<BackupView[]>('GET', '/api/backups'),
				can('Sys.Audit') ? api<BackupJob[]>('GET', '/api/backup-jobs') : [],
				api<Instance[]>('GET', '/api/instances'),
				api<BackupStore[]>('GET', '/api/backup-stores').catch(() => []),
				api<NodeEntry[]>('GET', '/api/nodes').catch(() => [])
			]);
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	}
	onMount(load);

	const vmName = (id: string) => vms.find((v) => v.id === id)?.name ?? id.slice(0, 8);

	async function task(method: string, path: string, body?: unknown) {
		error = null;
		busy = true;
		try {
			const res = await api<{ task_id: string }>(method, path, body);
			await goto(`/tasks/${res.task_id}`);
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	function restore(b: BackupView) {
		if (confirm(t('bk.confirmRestore', { name: b.instance_name, time: formatTime(b.created_at) })))
			task('POST', `/api/backups/${b.id}/restore`);
	}

	function toImage(b: BackupView) {
		let disk = 0;
		if (b.data_disks.length) {
			const list = [{ slot: 0, size_gb: b.disk_gb }, ...b.data_disks].map((d) => `${d.slot} (${d.size_gb} GiB)`);
			const answer = prompt(t('bk.diskPrompt', { list: list.join(', ') }), '0');
			if (answer === null) return;
			if (!/^\d+$/.test(answer.trim())) return (error = t('common.needNumber'));
			disk = Number(answer);
		}
		const n = prompt(t('bk.imagePrompt'), `${b.instance_name}-${t('bk.copySuffix')}`);
		if (n) task('POST', `/api/backups/${b.id}/image`, { name: n, disk });
	}

	function openNew(b: BackupView) {
		fresh = b;
		newName = b.instance_id ? `${b.instance_name.slice(0, 55)}-${t('bk.copySuffix')}` : b.instance_name;
		newNode = '';
		newStore = 'local';
	}

	function createVm(e: SubmitEvent) {
		e.preventDefault();
		task('POST', `/api/backups/${fresh!.id}/instance`, { name: newName, node: newNode || undefined, store: newStore });
	}

	async function removeBackup(b: BackupView) {
		if (!confirm(t('bk.confirmDelete', { name: b.instance_name, time: formatTime(b.created_at) }))) return;
		try {
			await api('DELETE', `/api/backups/${b.id}`);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	function edit(j: BackupJob | null) {
		editId = j?.id ?? null;
		name = j?.name ?? '';
		days = j ? [...j.days] : [1, 2, 3, 4, 5];
		time = j?.time ?? '03:00';
		picked = j ? [...j.instances] : [];
		keep = j?.keep_last ?? 7;
		enabled = j?.enabled ?? true;
		incremental = j?.incremental ?? false;
		verify = j?.verify ?? false;
		jstore = j?.store ?? 'local';
		fieldErr = {};
	}

	async function addStore(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		storeErr = {};
		busy = true;
		try {
			if (keysOf) await api('PUT', `/api/backup-stores/${keysOf}/keys`, { access_key: s3.access_key, secret_key: s3.secret_key });
			else await api('POST', '/api/backup-stores', sKind === 's3' ? { name: sName, s3 } : { name: sName, server: sServer, export: sExport });
			sName = sServer = sExport = '';
			s3 = noS3();
			keysOf = null;
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) storeErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	async function removeStore(s: BackupStore) {
		if (!confirm(t('bk.confirmDeleteStore', { name: s.name }))) return;
		try {
			await api('DELETE', `/api/backup-stores/${s.name}`);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	async function saveJob(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		fieldErr = {};
		const body = { name, days: [...days].sort(), time, instances: picked, keep_last: keep, enabled, store: jstore, incremental, verify };
		try {
			if (editId) await api('PUT', `/api/backup-jobs/${editId}`, body);
			else await api('POST', '/api/backup-jobs', body);
			edit(null);
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
	}

	async function removeJob(j: BackupJob) {
		if (!confirm(t('bk.confirmDeleteJob', { name: j.name }))) return;
		try {
			await api('DELETE', `/api/backup-jobs/${j.id}`);
			if (editId === j.id) edit(null);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	function toggle(list: number[], d: number) {
		return list.includes(d) ? list.filter((x) => x !== d) : [...list, d];
	}
</script>

<svelte:head><title>{t('bk.title')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('bk.title')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('bk.intro1')} <code>/var/lib/nidal/backups</code>. {t('bk.intro2')}</p>
<ErrorBanner message={error} />

<section class="card table-wrap mt-3" aria-labelledby="bk-h">
	<h2 id="bk-h" class="mb-2">{t('nav.backups')}</h2>
	<table>
		<thead><tr><th>VM</th><th>{t('bk.date')}</th><th>{t('col.size')}</th><th>{t('bk.resources')}</th><th>{t('bk.origin')}</th><th>{t('bk.store')}</th><th>{t('bk.verified')}</th></tr></thead>
		<tbody>
			{#each backups as b (b.id)}
				<!-- Las acciones, en una segunda línea: en la misma quedarían fuera de la vista. -->
				<tr class="[&>td]:border-b-0">
					<td>{#if b.instance_id}<a class="link" href="/vms/{b.instance_id}">{b.instance_name}</a>{:else}{b.instance_name} <span class="text-xs text-slate-600">({t('bk.deletedVm')})</span>{/if}</td>
					<td>{formatTime(b.created_at)}</td>
					<td>{formatBytes(b.size_bytes)}{#if b.base} <span class="text-xs text-slate-600" title={t('bk.incrementalTitle')}>({t('bk.incrementalMark')})</span>{/if}</td>
					<td class="text-sm">{b.vcpus} vCPU · {b.memory_mb} MiB · {[b.disk_gb, ...b.data_disks.map((d) => d.size_gb)].join(' + ')} GB</td>
					<td class="text-sm">{b.job ?? t('bk.manual')}</td>
					<td class="text-sm">{b.store}</td>
					<td class="text-sm whitespace-normal">{#if b.verify_error}<span class="text-red-400">{t('bk.damaged')}</span><span class="block text-xs text-slate-600">{b.verify_error}</span>{:else if b.verified_at}✓ {formatTime(b.verified_at)}{:else}<span class="text-slate-600">{t('bk.neverVerified')}</span>{/if}</td>
				</tr>
				<tr>
					<td colspan="7" class="pt-0">
						<button type="button" class="btn" disabled={busy || !b.instance_id} title={b.instance_id ? undefined : t('bk.vmGone')} onclick={() => restore(b)}>{t('bk.restore')}</button>
						{#if can('VM.Allocate')}<button type="button" class="btn" disabled={busy} onclick={() => openNew(b)}>{t('bk.toVm')}</button>{/if}
						<button type="button" class="btn" disabled={busy} onclick={() => toImage(b)}>{t('bk.toImage')}</button>
						<button type="button" class="btn" disabled={busy} onclick={() => task('POST', `/api/backups/${b.id}/verify`)}>{t('bk.verify')}</button>
						<button type="button" class="btn btn-danger" onclick={() => removeBackup(b)} aria-label={t('bk.deleteLabel', { name: b.instance_name, time: formatTime(b.created_at) })}>{t('common.delete')}</button>
					</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{loaded ? t('bk.none') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
	{#if fresh}
		<form class="mt-4 flex flex-wrap items-end gap-3 border-t border-slate-700 pt-4" onsubmit={createVm}>
			<h3 class="w-full font-medium">{t('bk.toVmTitle', { name: fresh.instance_name, time: formatTime(fresh.created_at) })}</h3>
			<div>
				<label for="new-name" class="mb-1 block text-sm">{t('col.name')}</label>
				<!-- svelte-ignore a11y_autofocus -->
				<input id="new-name" class="input" bind:value={newName} required pattern="[A-Za-z0-9][A-Za-z0-9\-]*" maxlength="63" autofocus />
			</div>
			{#if fresh.store !== 'local' && nodes.length > 1}
				<div>
					<label for="new-node" class="mb-1 block text-sm">{t('vmd.targetNode')}</label>
					<select id="new-node" class="input" bind:value={newNode}>
						{#each nodes as n (n.id)}<option value={n.id === 'local' ? '' : n.id}>{n.name}</option>{/each}
					</select>
				</div>
			{/if}
			{#if stores.length > 1}
				<div>
					<label for="new-store" class="mb-1 block text-sm">{t('bk.disksIn')}</label>
					<select id="new-store" class="input" bind:value={newStore}>
						{#each stores.filter((s) => !s.s3) as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
					</select>
				</div>
			{/if}
			<button class="btn btn-primary" disabled={busy}>{t('common.create')}</button>
			<button type="button" class="btn" onclick={() => (fresh = null)}>{t('common.cancel')}</button>
			<p class="w-full text-sm text-slate-600">{t('bk.toVmHelp')}</p>
		</form>
	{/if}
	<p class="mt-2 text-xs text-slate-600">{t('bk.help')}</p>
</section>

{#if can('Sys.Audit')}
<section class="card table-wrap mt-4" aria-labelledby="jobs-h">
	<h2 id="jobs-h" class="mb-2">{t('taskKind.backup_job')}</h2>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('bk.when')}</th><th>VMs</th><th>{t('bk.keeps')}</th><th>{t('bk.last')}</th></tr></thead>
		<tbody>
			{#each jobs as j (j.id)}
				<tr class={['[&>td]:border-b-0', !j.enabled && 'opacity-60']}>
					<td>{j.name}{#if !j.enabled} <span class="text-xs">({t('bk.paused')})</span>{/if}{#if j.store !== 'local'} <span class="text-xs text-slate-600">→ {j.store}</span>{/if}</td>
					<td>{t('bk.schedule', { days: j.days.map((d) => t(DAYS[d])).join(' '), time: j.time })}</td>
					<td class="text-sm">{j.instances.length ? j.instances.map(vmName).join(', ') : t('bk.allVms')}</td>
					<td>{t('bk.perVm', { n: j.keep_last })}{#if j.incremental} <span class="text-xs text-slate-600">({t('bk.incrementalMark')})</span>{/if}{#if j.verify} <span class="text-xs text-slate-600">({t('bk.verifyMark')})</span>{/if}</td>
					<td>{j.last_run_at ? formatTime(j.last_run_at) : '–'}</td>
				</tr>
				<tr>
					<td colspan="5" class="pt-0">
						<button type="button" class="btn" disabled={busy} onclick={() => task('POST', `/api/backup-jobs/${j.id}/run`)}>{t('bk.runNow')}</button>
						<button type="button" class="btn" onclick={() => edit(j)}>{t('common.edit')}</button>
						<button type="button" class="btn btn-danger" onclick={() => removeJob(j)} aria-label={t('bk.deleteJobLabel', { name: j.name })}>{t('common.delete')}</button>
					</td>
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{loaded ? t('bk.noJobs') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>

	<form class="mt-4 flex flex-col gap-3 border-t border-slate-700 pt-4" onsubmit={saveJob}>
		<h3 class="font-medium">{editId ? t('bk.editJob', { name }) : t('bk.newJob')}</h3>
		<div class="grid gap-3 sm:grid-cols-3">
			<div>
				<label for="jname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
				<input id="jname" class="input" bind:value={name} placeholder={t('bk.namePh')} aria-invalid={!!fieldErr.name} />
				{#if fieldErr.name}<p class="mt-1 text-sm text-red-400">{fieldErr.name}</p>{/if}
			</div>
			<div>
				<label for="jtime" class="mb-1 block text-sm font-medium">{t('bk.time')}</label>
				<input id="jtime" type="time" class="input" bind:value={time} aria-invalid={!!fieldErr.time} />
				{#if fieldErr.time}<p class="mt-1 text-sm text-red-400">{fieldErr.time}</p>{/if}
			</div>
			<div>
				<label for="jkeep" class="mb-1 block text-sm font-medium">{t('bk.keepLabel')}</label>
				<input id="jkeep" type="number" min="1" max="365" class="input" bind:value={keep} aria-invalid={!!fieldErr.keep_last} />
				{#if fieldErr.keep_last}<p class="mt-1 text-sm text-red-400">{fieldErr.keep_last}</p>{/if}
			</div>
		</div>
		<fieldset>
			<legend class="mb-1 text-sm font-medium">{t('bk.days')}</legend>
			<div class="flex flex-wrap gap-3">
				{#each DAYS as d, i (i)}
					<label class="flex items-center gap-1"><input type="checkbox" checked={days.includes(i)} onchange={() => (days = toggle(days, i))} /> {t(d)}</label>
				{/each}
			</div>
			{#if fieldErr.days}<p class="mt-1 text-sm text-red-400">{fieldErr.days}</p>{/if}
		</fieldset>
		<fieldset>
			<legend class="mb-1 text-sm font-medium">VMs <span class="font-normal text-slate-600">({t('bk.vmsHelp')})</span></legend>
			<div class="flex flex-wrap gap-3">
				{#each vms as v (v.id)}
					<label class="flex items-center gap-1"><input type="checkbox" bind:group={picked} value={v.id} /> {v.name}</label>
				{:else}
					<span class="text-sm text-slate-600">{t('bk.noVms')}</span>
				{/each}
			</div>
			{#if fieldErr.instances}<p class="mt-1 text-sm text-red-400">{fieldErr.instances}</p>{/if}
		</fieldset>
		{#if stores.length > 1}
			<div class="max-w-xs">
				<label for="jstore" class="mb-1 block text-sm font-medium">{t('bk.store')}</label>
				<select id="jstore" class="input" bind:value={jstore}>
					{#each stores as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
				</select>
			</div>
		{/if}
		<label class="flex items-center gap-2"><input type="checkbox" bind:checked={incremental} /> <span>{t('bk.incremental')} <span class="text-sm text-slate-600">({t('bk.incrementalHelp')})</span></span></label>
		<label class="flex items-center gap-2"><input type="checkbox" bind:checked={verify} /> <span>{t('bk.verifyJob')} <span class="text-sm text-slate-600">({t('bk.verifyJobHelp')})</span></span></label>
		<label class="flex items-center gap-2"><input type="checkbox" bind:checked={enabled} /> {t('bk.enabled')}</label>
		<div class="flex gap-2">
			<button class="btn btn-primary">{editId ? t('common.save') : t('common.create')}</button>
			{#if editId}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
		</div>
	</form>
</section>
{/if}

{#if stores.length}
	<section class="card table-wrap mt-4" aria-labelledby="stores-h">
		<h2 id="stores-h" class="mb-2">{t('bk.stores')}</h2>
		<p class="mb-2 text-sm text-slate-600">{t('bk.storesHelp')}</p>
		<table>
			<thead><tr><th>{t('col.name')}</th><th>{t('bk.kind')}</th><th>{t('bk.where')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				{#each stores as s (s.name)}
					<tr>
						<td>{s.name}</td>
						{#if s.s3}<td>S3</td><td><code>{[s.s3.endpoint, s.s3.bucket, s.s3.prefix].filter(Boolean).join('/')}</code></td>{:else if s.server}<td>NFS</td><td><code>{s.server}:{s.export}</code></td>{:else}<td colspan="2" class="text-sm text-slate-600">{t('bk.localStore')}</td>{/if}
						<td>{#if s.s3 && can('Datastore.Allocate')}<button type="button" class="btn mr-1" onclick={() => { keysOf = s.name; s3 = noS3(); storeErr = {}; }}>{t('bk.changeKeys')}</button> {/if}{#if s.name !== 'local' && can('Datastore.Allocate')}<button type="button" class="btn btn-danger" onclick={() => removeStore(s)}>{t('common.delete')}</button>{/if}</td>
					</tr>
				{/each}
			</tbody>
		</table>
		{#if can('Datastore.Allocate')}
			<form class="mt-4 grid gap-3 border-t border-slate-700 pt-4 sm:grid-cols-4 sm:items-end" onsubmit={addStore}>
				{#if keysOf}<h3 class="font-medium sm:col-span-4">{t('bk.changeKeysOf', { name: keysOf })}</h3>{:else}
				<div>
					<label for="skind" class="mb-1 block text-sm font-medium">{t('bk.kind')}</label>
					<select id="skind" class="input" bind:value={sKind}><option value="nfs">NFS</option><option value="s3">S3</option></select>
				</div>
				<div>
					<label for="sname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
					<input id="sname" class="input" bind:value={sName} placeholder="nas" aria-invalid={!!storeErr.name} />
					{#if storeErr.name}<p class="mt-1 text-sm text-red-400">{storeErr.name}</p>{/if}
				</div>
				{/if}
				{#if keysOf || sKind === 's3'}
					{#each keysOf ? (['access_key', 'secret_key'] as const) : S3_FIELDS as f (f)}
						<div>
							<label for="s3-{f}" class="mb-1 block text-sm font-medium">{t(S3_LABEL[f])}</label>
							<input id="s3-{f}" class="input" type={f === 'secret_key' ? 'password' : 'text'} autocomplete="off" bind:value={s3[f]} placeholder={f === 'endpoint' ? 'https://s3.eu-west-1.amazonaws.com' : undefined} aria-invalid={!!storeErr[f]} />
						</div>
					{/each}
					<!-- Debajo y a lo ancho: el motivo que da el servicio puede ser largo. -->
					{#each S3_FIELDS.filter((f) => storeErr[f]) as f (f)}<p class="text-sm text-red-400 sm:col-span-4">{t(S3_LABEL[f])}: {storeErr[f]}</p>{/each}
				{:else}
				<div>
					<label for="sserver" class="mb-1 block text-sm font-medium">{t('bk.server')}</label>
					<input id="sserver" class="input" bind:value={sServer} placeholder="192.168.1.5" aria-invalid={!!storeErr.server} />
					{#if storeErr.server}<p class="mt-1 text-sm text-red-400">{storeErr.server}</p>{/if}
				</div>
				<div>
					<label for="sexport" class="mb-1 block text-sm font-medium">{t('bk.export')}</label>
					<input id="sexport" class="input" bind:value={sExport} placeholder="/srv/nidal" aria-invalid={!!storeErr.export} />
					{#if storeErr.export}<p class="mt-1 text-sm text-red-400">{storeErr.export}</p>{/if}
				</div>
				{/if}
				<div class="flex gap-2">
					<button class="btn btn-primary" disabled={busy}>{busy && (keysOf || sKind === 's3') ? t('bk.testing') : keysOf ? t('common.save') : t('bk.addStore')}</button>
					{#if keysOf}<button type="button" class="btn" onclick={() => { keysOf = null; s3 = noS3(); storeErr = {}; }}>{t('common.cancel')}</button>{/if}
				</div>
			</form>
		{/if}
	</section>
{/if}
