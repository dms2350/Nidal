<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type BackupJob, type BackupStore, type BackupView, type Instance, type NodeEntry } from '#lib/api/client.ts';
	import { uncovered } from '#lib/backups.ts';
	import { can } from '#lib/session.svelte.ts';
	import { formatBytes, formatRam, formatTime, vmLabel } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { named } from '#lib/stores/vms.svelte.ts';

	const DAYS = ['day.0', 'day.1', 'day.2', 'day.3', 'day.4', 'day.5', 'day.6'] as const;

	let backups = $state<BackupView[]>([]);
	let jobs = $state<BackupJob[]>([]);
	let vms = $state<Instance[]>([]);
	// Vacío sin Datastore.Audit: entonces solo se usa `local`.
	let stores = $state<BackupStore[]>([]);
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
	let daily = $state(0);
	let weekly = $state(0);
	let monthly = $state(0);
	let limit = $state<number | null>(null);
	let enabled = $state(true);
	let incremental = $state(false);
	let verify = $state(false);
	let jstore = $state('local');
	let fieldErr = $state<Record<string, string>>({});
	/** Próximas veces con el horario del formulario. */
	let runs = $state<number[]>([]);
	let missing = $derived(uncovered(vms, jobs, stores));
	$effect(() => {
		const query = days.length && time ? `days=${days.join(',')}&time=${time}` : '';
		let stale = false;
		runs = [];
		if (query && can('Sys.Audit')) api<number[]>('GET', `/api/backup-schedule?${query}`).then((r) => stale || (runs = r), () => {});
		return () => (stale = true);
	});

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

	/** El número que tenía al hacer la copia, y el nombre de entonces. */
	const label = (b: BackupView) => vmLabel({ number: b.instance_number, name: b.instance_name });
	const vmName = (id: string) => named(id, id.slice(0, 8));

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
		if (confirm(t('bk.confirmRestore', { name: label(b), time: formatTime(b.created_at) })))
			task('POST', `/api/backups/${b.id}/restore`);
	}

	function toImage(b: BackupView) {
		let disk = 0;
		if (b.data_disks.length) {
			const list = [{ slot: 0, size_gb: b.disk_gb }, ...b.data_disks].map((d) => `${d.slot} (${d.size_gb} GB)`);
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
		if (!confirm(t('bk.confirmDelete', { name: label(b), time: formatTime(b.created_at) }))) return;
		try {
			await api('DELETE', `/api/backups/${b.id}`);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	async function patch(b: BackupView, body: { notes?: string; protected?: boolean }) {
		error = null;
		try {
			await api('PATCH', `/api/backups/${b.id}`, body);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	function editNotes(b: BackupView) {
		const notes = prompt(t('bk.notesPrompt'), b.notes);
		if (notes !== null) patch(b, { notes: notes.trim() });
	}

	function edit(j: BackupJob | null) {
		editId = j?.id ?? null;
		name = j?.name ?? '';
		days = j ? [...j.days] : [1, 2, 3, 4, 5];
		time = j?.time ?? '03:00';
		picked = j ? [...j.instances] : [];
		keep = j?.keep_last ?? 7;
		daily = j?.keep_daily ?? 0;
		weekly = j?.keep_weekly ?? 0;
		monthly = j?.keep_monthly ?? 0;
		limit = j?.limit_mib ?? null;
		enabled = j?.enabled ?? true;
		incremental = j?.incremental ?? false;
		verify = j?.verify ?? false;
		jstore = j?.store ?? 'local';
		fieldErr = {};
	}

	async function saveJob(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		fieldErr = {};
		const body = { name, days: [...days].sort(), time, instances: picked, keep_last: keep, keep_daily: daily, keep_weekly: weekly, keep_monthly: monthly, enabled, store: jstore, incremental, verify, limit_mib: limit };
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
<p class="mb-4 text-sm text-slate-600">{t('bk.intro1')} <code>/var/lib/nidal/backups</code>. {t('bk.intro2')}{#if stores.length}{' '}{t('bk.seeStores')} <a class="link" href="/stores">{t('nav.stores')}</a>.{/if}</p>
<ErrorBanner message={error} />

<section class="card table-wrap mt-3" aria-labelledby="bk-h">
	<h2 id="bk-h" class="mb-2">{t('nav.backups')}</h2>
	<table>
		<thead><tr><th>VM</th><th>{t('bk.date')}</th><th>{t('col.size')}</th><th>{t('bk.resources')}</th><th>{t('bk.origin')}</th><th>{t('bk.store')}</th><th>{t('bk.verified')}</th></tr></thead>
		<tbody>
			{#each backups as b (b.id)}
				<!-- Las acciones, en una segunda línea: en la misma quedarían fuera de la vista. -->
				<tr class="[&>td]:border-b-0">
					<td>{#if b.instance_id}<a class="link" href="/vms/{b.instance_id}">{label(b)}</a>{:else}{label(b)} <span class="text-xs text-slate-600">({t('bk.deletedVm')})</span>{/if}</td>
					<td>{formatTime(b.created_at)}{#if b.protected}{' '}<span class="text-xs text-slate-600" title={t('bk.protectedTitle')}>({t('bk.protected')})</span>{/if}</td>
					<td>{formatBytes(b.size_bytes)}{#if b.base}{' '}<span class="text-xs text-slate-600" title={t('bk.incrementalTitle')}>({t('bk.incrementalMark')})</span>{/if}</td>
					<td class="text-sm">{b.vcpus} vCPU · {formatRam(b.memory_mb)} · {[b.disk_gb, ...b.data_disks.map((d) => d.size_gb)].join(' + ')} GB</td>
					<td class="text-sm">{b.job ?? t('bk.manual')}</td>
					<td class="text-sm">{b.store}</td>
					<td class="text-sm whitespace-normal">{#if b.verify_error}<span class="text-red-400">{t('bk.damaged')}</span><span class="block text-xs text-slate-600">{b.verify_error}</span>{:else if b.verified_at}✓ {formatTime(b.verified_at)}{:else}<span class="text-slate-600">{t('bk.neverVerified')}</span>{/if}</td>
				</tr>
				<tr>
					<td colspan="7" class="pt-0">
						{#if b.notes}<p class="mb-2 text-sm break-words whitespace-pre-wrap">{b.notes}</p>{/if}
						<button type="button" class="btn" disabled={busy || !b.instance_id} title={b.instance_id ? undefined : t('bk.vmGone')} onclick={() => restore(b)}>{t('bk.restore')}</button>
						{#if can('VM.Allocate')}<button type="button" class="btn" disabled={busy} onclick={() => openNew(b)}>{t('bk.toVm')}</button>{/if}
						<button type="button" class="btn" disabled={busy} onclick={() => toImage(b)}>{t('bk.toImage')}</button>
						<button type="button" class="btn" disabled={busy} onclick={() => task('POST', `/api/backups/${b.id}/verify`)}>{t('bk.verify')}</button>
						<button type="button" class="btn" onclick={() => editNotes(b)}>{t('bk.notes')}</button>
						{#if can('Datastore.Allocate')}<button type="button" class="btn" onclick={() => patch(b, { protected: !b.protected })}>{t(b.protected ? 'bk.unprotect' : 'bk.protect')}</button>{/if}
						<button type="button" class="btn btn-danger" disabled={b.protected} title={b.protected ? t('bk.protectedTitle') : undefined} onclick={() => removeBackup(b)} aria-label={t('bk.deleteLabel', { name: label(b), time: formatTime(b.created_at) })}>{t('common.delete')}</button>
					</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{loaded ? t('bk.none') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
	{#if fresh}
		<form class="mt-4 flex flex-wrap items-end gap-3 border-t border-slate-700 pt-4" onsubmit={createVm}>
			<h3 class="w-full font-medium">{t('bk.toVmTitle', { name: label(fresh), time: formatTime(fresh.created_at) })}</h3>
			<div>
				<label for="new-name" class="mb-1 block text-sm">{t('col.name')}</label>
				<!-- svelte-ignore a11y_autofocus -->
				<input id="new-name" class="input" bind:value={newName} required pattern="[A-Za-z0-9][A-Za-z0-9\-]*" maxlength="63" autofocus />
			</div>
			{#if fresh.store !== 'local' && !stores.find((s) => s.name === fresh?.store)?.node && nodes.length > 1}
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
						{#each stores.filter((s) => !s.s3 && !s.node && s.enabled) as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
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
		<thead><tr><th>{t('col.name')}</th><th>{t('bk.when')}</th><th>VMs</th><th>{t('bk.keeps')}</th><th>{t('bk.last')}</th><th>{t('bk.next')}</th></tr></thead>
		<tbody>
			{#each jobs as j (j.id)}
				<tr class={['[&>td]:border-b-0', !j.enabled && 'opacity-60']}>
					<td>{j.name}{#if !j.enabled}{' '}<span class="text-xs">({t('bk.paused')})</span>{/if}{#if j.store !== 'local'}{' '}<span class="text-xs text-slate-600">→ {j.store}</span>{/if}</td>
					<td>{t('bk.schedule', { days: j.days.map((d) => t(DAYS[d])).join(' '), time: j.time })}</td>
					<td class="text-sm">{j.instances.length ? j.instances.map(vmName).join(', ') : t('bk.allVms')}</td>
					<td>{[t('bk.perVm', { n: j.keep_last }), j.keep_daily && t('bk.nDaily', { n: j.keep_daily }), j.keep_weekly && t('bk.nWeekly', { n: j.keep_weekly }), j.keep_monthly && t('bk.nMonthly', { n: j.keep_monthly })].filter(Boolean).join(' + ')}{#if j.incremental}{' '}<span class="text-xs text-slate-600">({t('bk.incrementalMark')})</span>{/if}{#if j.verify}{' '}<span class="text-xs text-slate-600">({t('bk.verifyMark')})</span>{/if}</td>
					<td>{j.last_run_at ? formatTime(j.last_run_at) : '–'}</td>
					<td>{formatTime(j.next_run_at)}</td>
				</tr>
				<tr>
					<td colspan="6" class="pt-0">
						<button type="button" class="btn" disabled={busy} onclick={() => task('POST', `/api/backup-jobs/${j.id}/run`)}>{t('bk.runNow')}</button>
						<button type="button" class="btn" onclick={() => edit(j)}>{t('common.edit')}</button>
						<button type="button" class="btn btn-danger" onclick={() => removeJob(j)} aria-label={t('bk.deleteJobLabel', { name: j.name })}>{t('common.delete')}</button>
					</td>
				</tr>
			{:else}
				<tr><td colspan="6" class="text-center text-slate-600">{loaded ? t('bk.noJobs') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>

	{#if loaded && missing.length}
		<p class="mt-3 text-sm whitespace-normal"><strong>{t('bk.uncovered')}</strong>{' '}{#each missing as v, i (v.id)}{i ? ', ' : ''}<a class="link" href="/vms/{v.id}">{vmLabel(v)}</a>{/each}</p>
	{/if}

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
			<div>
				<label for="jdaily" class="mb-1 block text-sm font-medium">{t('bk.keepDaily')}</label>
				<input id="jdaily" type="number" min="0" max="365" required class="input" bind:value={daily} aria-invalid={!!fieldErr.keep_daily} />
				{#if fieldErr.keep_daily}<p class="mt-1 text-sm text-red-400">{fieldErr.keep_daily}</p>{/if}
			</div>
			<div>
				<label for="jweekly" class="mb-1 block text-sm font-medium">{t('bk.keepWeekly')}</label>
				<input id="jweekly" type="number" min="0" max="365" required class="input" bind:value={weekly} aria-invalid={!!fieldErr.keep_weekly} />
				{#if fieldErr.keep_weekly}<p class="mt-1 text-sm text-red-400">{fieldErr.keep_weekly}</p>{/if}
			</div>
			<div>
				<label for="jmonthly" class="mb-1 block text-sm font-medium">{t('bk.keepMonthly')}</label>
				<input id="jmonthly" type="number" min="0" max="365" required class="input" bind:value={monthly} aria-invalid={!!fieldErr.keep_monthly} />
				{#if fieldErr.keep_monthly}<p class="mt-1 text-sm text-red-400">{fieldErr.keep_monthly}</p>{/if}
			</div>
		</div>
		<p class="text-sm text-slate-600">{t('bk.keepHelp')}</p>
		<div class="max-w-sm">
			<label for="jlimit" class="mb-1 block text-sm font-medium">{t('limit.task')}</label>
			<input id="jlimit" type="number" min="0" max="100000" class="input" placeholder={t('limit.asCenter')} bind:value={limit} aria-describedby="jlimit-help" aria-invalid={!!fieldErr.limit_mib} />
			<p id="jlimit-help" class="mt-1 text-xs text-slate-600">{t('limit.help')}</p>
			{#if fieldErr.limit_mib}<p class="mt-1 text-sm text-red-400">{fieldErr.limit_mib}</p>{/if}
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
		{#if runs.length}
			<details class="text-sm">
				<summary>{t('bk.nextRuns', { time: formatTime(runs[0]) })}</summary>
				<ol class="mt-1 list-decimal pl-6">{#each runs as r (r)}<li>{formatTime(r)}</li>{/each}</ol>
			</details>
		{/if}
		<fieldset>
			<legend class="mb-1 text-sm font-medium">VMs <span class="font-normal text-slate-600">({t('bk.vmsHelp')})</span></legend>
			<div class="flex flex-wrap gap-3">
				{#each vms as v (v.id)}
					<label class="flex items-center gap-1"><input type="checkbox" bind:group={picked} value={v.id} /> {vmLabel(v)}</label>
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
					{#each stores as s (s.name)}<option value={s.name}>{s.name}{#if s.node}{' '}({t('bk.onlyNode', { node: nodes.find((n) => n.id === s.node)?.name ?? s.node })}){/if}</option>{/each}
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
