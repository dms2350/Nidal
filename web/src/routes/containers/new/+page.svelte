<script lang="ts">
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import {
		api,
		ApiError,
		errorText,
		type BackupStore,
		type ContainerTemplate,
		type ImageView,
		type Instance,
		type NetworkView,
		type NodeCapacity,
		type NodeEntry,
		type NodeThinPool,
		type TaskView
	} from '#lib/api/client.ts';
	import { buildContainer, containerExcess, newContainer, templates, validateContainer } from '#lib/container.ts';
	import type { Room } from '#lib/create.ts';
	import { formatBytes, formatRam } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';
	import ContainerFields from '#lib/components/ContainerFields.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	const STEPS = ['ct.template', 'bk.resources', 'new.network', 'new.review'] as const;
	const FIELD_STEP: Record<string, number> = { template: 0, image: 0, name: 0, number: 0, password: 0, password2: 0, ssh_keys: 0, vcpus: 1, memory_mb: 1, swap_mb: 1, disk_gb: 1, node: 1, store: 1, network: 2, ip: 2, gateway: 2, ip6: 2, gateway6: 2, dns: 2, tags: 1 };

	let step = $state(0);
	let form = $state(newContainer());
	let images = $state.raw<ImageView[]>([]);
	let official = $state.raw<ContainerTemplate[]>([]);
	/** La plantilla que se está bajando, y cuánto lleva. */
	let getting = $state<{ name: string; pct: number | null }>();
	let networks = $state.raw<NetworkView[]>([]);
	let nodes = $state.raw<NodeEntry[]>([]);
	let stores = $state.raw<BackupStore[]>([]);
	let pools = $state.raw<NodeThinPool[]>([]);
	let capacity = $state.raw<NodeCapacity[]>([]);
	let nextNumber = $state<number>();
	let loaded = $state(false);
	let busy = $state(false);
	let error = $state<string | null>(null);
	let serverFields = $state<Record<string, string>>({});

	let mine = $derived(templates(images));
	let missing = $derived(can('Datastore.Allocate') ? official.filter((o) => !o.present) : []);
	let network = $derived(networks.find((n) => n.name === form.network));
	let place = $derived(capacity.find((n) => (form.node ? n.node === form.node : n.auto)));
	let placeName = $derived(nodes.find((n) => n.id === place?.node)?.name ?? '');
	let poolNames = $derived([...new Set(pools.filter((p) => !form.node || p.node === form.node).map((p) => p.name))]);
	let room = $derived<Room>({
		cpus: place?.cpus,
		memoryMb: place?.memory_vm_mb,
		disk: !form.store ? place?.disk_free : pools.find((p) => p.name === form.store && p.node === place?.node)?.free
	});
	let over = $derived(containerExcess(form, room));
	let problems = $derived(validateContainer(form));
	const problem = (f: string) => serverFields[f] ?? problems.find((p) => p.field === f)?.message;
	// Lo que falta por escribir no se marca en rojo hasta que se intenta seguir.
	let tried = $state(false);
	const shown = (f: string) => (tried || serverFields[f] ? problem(f) : undefined);
	let stepOk = $derived(!problems.some((p) => FIELD_STEP[p.field] === step));
	const title = (name: string) => official.find((o) => o.name === name)?.title ?? name.replace(/\.ct$/, '');

	async function loadImages() {
		[images, official] = await Promise.all([api<ImageView[]>('GET', '/api/images'), api<ContainerTemplate[]>('GET', '/api/container-templates').catch(() => [])]);
		if (!form.template && templates(images).length === 1) form.template = templates(images)[0].name;
	}

	async function loadCapacity() {
		if (!can('Sys.Audit')) return;
		const q = new URLSearchParams({ image: form.template, extra_iso: '', store: form.store });
		capacity = await api<NodeCapacity[]>('GET', `/api/capacity?${q}`).catch(() => []);
	}

	let gone = false;
	onMount(() => {
		(async () => {
			try {
				await loadImages();
				networks = (await api<NetworkView[]>('GET', '/api/networks')).filter((n) => n.available);
				api<{ number: number }>('GET', '/api/next-vm-number').then((n) => (nextNumber = n.number), () => {});
				nodes = await api<NodeEntry[]>('GET', '/api/nodes').catch(() => []);
				stores = (await api<BackupStore[]>('GET', '/api/backup-stores').catch(() => [])).filter((s) => s.name !== 'local' && !s.s3 && !s.node && s.enabled);
				pools = await api<NodeThinPool[]>('GET', '/api/thin-pools').catch(() => []);
			} catch (e) {
				error = errorText(e);
			}
			loaded = true;
		})();
		return () => (gone = true);
	});

	/** Baja una plantilla sin salir del asistente y la deja elegida. */
	async function get(name: string) {
		error = null;
		getting = { name, pct: null };
		try {
			const { task_id } = await api<{ task_id: string }>('POST', `/api/container-templates/${encodeURIComponent(name)}`);
			for (;;) {
				await new Promise((r) => setTimeout(r, 1000));
				if (gone) return;
				const task = await api<TaskView>('GET', `/api/tasks/${task_id}`);
				getting = { name, pct: task.progress ?? null };
				if (task.status === 'succeeded') break;
				if (task.status !== 'queued' && task.status !== 'running') throw new Error(task.error ? tr(task.error) : t('ct.getFailed'));
			}
			await loadImages();
			form.template = name;
		} catch (e) {
			error = errorText(e);
		} finally {
			getting = undefined;
		}
	}

	async function next() {
		tried = true;
		if (!stepOk) return;
		tried = false;
		if (step === 0) await loadCapacity();
		step += 1;
	}

	function networkChanged() {
		if (network?.kind !== 'bridge') form.ip = form.gateway = '';
	}

	async function create() {
		busy = true;
		error = null;
		serverFields = {};
		try {
			const ct = await api<Instance>('POST', '/api/containers', buildContainer(form));
			await goto(`/vms/${ct.id}`);
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) {
				serverFields = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
				step = Math.min(...e.fields.map((f) => FIELD_STEP[f.field] ?? 3));
			}
			error = errorText(e);
		} finally {
			busy = false;
		}
	}
</script>

{#snippet field(id: string, label: string, name: string, help?: string)}
	<label for={id} class="mb-1 block text-sm font-medium">{label}</label>
	{@const bad = shown(name)}
	{#if bad || help}<p id="{id}-help" class="mb-1 text-sm {bad ? 'text-red-800' : 'text-slate-600'}">{bad ?? help}</p>{/if}
{/snippet}

<svelte:head><title>{t('ct.create')} · Nidal</title></svelte:head>

<h1 class="mb-2">{t('ct.create')}</h1>
<ol class="mb-4 flex flex-wrap gap-2 text-sm" aria-label={t('new.steps')}>
	{#each STEPS as s, i (s)}
		<li aria-current={i === step ? 'step' : undefined} class="rounded px-3 py-1 {i === step ? 'bg-sel font-medium text-on-sel' : 'bg-slate-200'}">{i + 1}. {t(s)}</li>
	{/each}
</ol>
<ErrorBanner message={error} />

<form
	class="card mt-3 flex max-w-xl flex-col gap-4"
	novalidate
	onsubmit={(e) => {
		e.preventDefault();
		if (step < 3) next();
		else create();
	}}
>
	{#if !loaded}
		<p role="status">{t('layout.loading')}</p>
	{:else if step === 0}
		<p class="rounded bg-amber-100 px-3 py-2 text-sm text-amber-900">{t('ct.isolation')}</p>
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-1 text-sm font-medium">{t('ct.template')}</legend>
			{#each mine as i (i.id)}
				<label class="flex items-center gap-2"><input type="radio" name="template" value={i.name} bind:group={form.template} /> {title(i.name)}</label>
			{:else}
				<p class="text-sm text-slate-600">{t(missing.length ? 'ct.noTemplates' : 'ct.noTemplatesAsk')}</p>
			{/each}
			{#if missing.length}
				<div class="flex flex-wrap gap-2">
					{#each missing as o (o.name)}
						<button type="button" class="btn btn-sm" disabled={!!getting} onclick={() => get(o.name)}>{t('ct.get', { name: o.title })}</button>
					{/each}
				</div>
			{/if}
			{#if getting}
				<p class="text-sm" role="status">{t('ct.getting', { name: title(getting.name) })}{getting.pct != null ? ` ${getting.pct} %` : ''}</p>
				<progress class="w-full" max="100" value={getting.pct ?? undefined} aria-label={t('ct.getting', { name: title(getting.name) })}></progress>
			{/if}
			{#if shown('template')}<p class="text-sm text-red-800">{shown('template')}</p>{/if}
		</fieldset>
		<div class="grid gap-3 sm:grid-cols-2">
			<div>
				{@render field('name', t('new.nameOpt'), 'name')}
				<input id="name" class="input" bind:value={form.name} placeholder={t('new.namePh')} autocapitalize="off" spellcheck="false" aria-invalid={!!shown('name')} />
			</div>
			<div>
				{@render field('number', t('new.number'), 'number')}
				<input id="number" type="number" class="input" bind:value={form.number} min="100" max="999999999" placeholder={nextNumber ? String(nextNumber) : ''} aria-invalid={!!shown('number')} />
			</div>
			<div>
				{@render field('password', t('ct.password'), 'password')}
				<input id="password" type="password" class="input" autocomplete="new-password" bind:value={form.password} aria-invalid={!!shown('password')} />
			</div>
			<div>
				{@render field('password2', t('ct.password2'), 'password2')}
				<input id="password2" type="password" class="input" autocomplete="new-password" bind:value={form.password2} aria-invalid={!!shown('password2')} />
			</div>
		</div>
		<div>
			{@render field('keys', t('new.keys'), 'ssh_keys', t('ct.keysHelp'))}
			<textarea id="keys" rows="3" class="input font-mono text-xs" bind:value={form.sshKeys} aria-describedby="keys-help" aria-invalid={!!shown('ssh_keys')}></textarea>
		</div>
	{:else if step === 1}
		{#if place}
			<div class="rounded border border-sky-200 bg-sky-50 p-3 text-sm" role="status">
				<p class="font-medium">{t(form.node || nodes.length < 2 ? 'new.room' : 'new.roomAuto', { name: placeName })}</p>
				<ul>
					<li>{t('new.roomCpuTotal', { total: place.cpus })}</li>
					<li>{t('ct.roomRam', { total: formatRam(place.memory_mb), ct: formatRam(place.memory_vm_mb) })}</li>
					{#if room.disk != null}<li>{t('new.roomDisk', { store: form.store || t('new.localDisk'), free: formatBytes(room.disk) })}</li>{/if}
				</ul>
			</div>
		{/if}
		<div class="grid grid-cols-2 gap-3">
			<div>
				{@render field('vcpus', 'CPU', 'vcpus')}
				<input id="vcpus" type="number" class="input" bind:value={form.vcpus} min="1" max="64" aria-invalid={!!shown('vcpus')} />
			</div>
			<div>
				{@render field('disk', t('new.diskGib'), 'disk_gb')}
				<input id="disk" type="number" class="input" bind:value={form.diskGb} min="1" max="2048" aria-invalid={!!shown('disk_gb')} />
			</div>
			<div>
				{@render field('mem', 'RAM (GB)', 'memory_mb')}
				<input id="mem" type="number" class="input" bind:value={form.memoryGb} min="0.0625" max="256" step="any" aria-invalid={!!shown('memory_mb')} />
			</div>
			<div>
				{@render field('swap', t('ct.swap'), 'swap_mb')}
				<input id="swap" type="number" class="input" bind:value={form.config.swapGb} min="0" max="256" step="any" aria-invalid={!!shown('swap_mb')} />
			</div>
		</div>
		{#if place?.swap_mb === 0 && form.config.swapGb > 0}<p class="text-sm text-amber-800" role="status">{t('ct.noSwap')}</p>{/if}
		{#if over.length}
			<ul class="text-sm text-amber-800" role="status">
				{#each over as x (x)}<li>{x === 'vcpus' ? t('ct.overCpu', { n: room.cpus! }) : x === 'memory' ? t('ct.overRam', { free: formatRam(room.memoryMb!) }) : t('ct.overDisk', { free: formatBytes(room.disk!) })}</li>{/each}
			</ul>
		{/if}
		{#if nodes.length > 1}
			<div>
				{@render field('node', t('col.node'), 'node')}
				<select id="node" class="input" bind:value={form.node} onchange={() => form.store.includes('/') && !poolNames.includes(form.store) && (form.store = '')}>
					<option value="">{t('new.auto')}</option>
					{#each nodes as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
				</select>
			</div>
		{/if}
		{#if stores.length || poolNames.length}
			<div>
				{@render field('store', t('bk.store'), 'store')}
				<select id="store" class="input" bind:value={form.store} onchange={loadCapacity}>
					<option value="">{t('new.localDisk')}</option>
					{#each stores as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
					{#each poolNames as p (p)}<option value={p}>{p} (LVM-thin)</option>{/each}
				</select>
			</div>
		{/if}
		<div>
			{@render field('tags', t('new.tags'), 'tags')}
			<input id="tags" class="input" bind:value={form.tags} placeholder={t('new.tagsPh')} />
		</div>
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={form.autostart} /> {t('new.autostart')}</label>
	{:else if step === 2}
		<div>
			{@render field('net', t('new.network'), 'network')}
			<select id="net" class="input" bind:value={form.network} onchange={networkChanged}>
				{#each networks as n (n.name)}
					<option value={n.name}>{n.kind === 'bridge' ? t('new.netBridge', { name: n.name, bridge: n.bridge }) : t('new.netNat', { name: n.name, cidr: n.cidr })}</option>
				{/each}
			</select>
		</div>
		{#if network?.kind === 'bridge'}
			<div class="grid gap-3 sm:grid-cols-2">
				<div>
					{@render field('ip', t('ct.ip'), 'ip')}
					<input id="ip" class="input font-mono" placeholder={t('ct.dhcp')} bind:value={form.ip} aria-invalid={!!shown('ip')} />
				</div>
				<div>
					{@render field('gw', t('new.gateway'), 'gateway')}
					<input id="gw" class="input font-mono" placeholder="192.168.1.1" bind:value={form.gateway} aria-invalid={!!shown('gateway')} />
				</div>
				<p class="text-sm text-slate-600 sm:col-span-2">{t('ct.ipHelp')}</p>
			</div>
		{/if}
		<ContainerFields bind:config={form.config} problem={shown} />
	{:else}
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			<dt class="text-slate-600">{t('ct.template')}</dt><dd>{title(form.template)}</dd>
			<dt class="text-slate-600">{t('new.number')}</dt><dd>{form.number ?? nextNumber ?? `(${t('new.autoLower')})`}</dd>
			<dt class="text-slate-600">{t('col.name')}</dt><dd>{form.name.trim() || `(${t('new.autoLower')})`}</dd>
			<dt class="text-slate-600">{t('ct.access')}</dt><dd>{[form.password && t('ct.withPassword'), form.sshKeys.trim() && t('new.sshKeys')].filter(Boolean).join(' · ')}</dd>
			<dt class="text-slate-600">{t('bk.resources')}</dt><dd>{form.vcpus} CPU · {formatRam(form.memoryGb * 1024)} + {formatRam(form.config.swapGb * 1024)} {t('ct.swapLower')} · {form.diskGb} GB</dd>
			<dt class="text-slate-600">{t('new.network')}</dt><dd>{form.network} · {form.ip.trim() || (network?.kind === 'bridge' ? 'DHCP' : t('ct.ipNidal'))}</dd>
			{#if nodes.length > 1}<dt class="text-slate-600">{t('col.node')}</dt><dd>{nodes.find((n) => n.id === form.node)?.name ?? t('new.autoLower')}</dd>{/if}
			{#if stores.length || poolNames.length}<dt class="text-slate-600">{t('bk.store')}</dt><dd>{form.store || t('new.localDisk')}</dd>{/if}
		</dl>
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={form.start} /> {t('ct.startNow')}</label>
	{/if}

	<div class="flex justify-between gap-2">
		<button type="button" class="btn" disabled={step === 0} onclick={() => ((tried = false), (step -= 1))}>{t('new.back')}</button>
		{#if step < 3}
			<button class="btn btn-primary" disabled={!loaded || !!getting}>{t('new.next')}</button>
		{:else}
			<button class="btn btn-primary" disabled={busy || problems.length > 0}>{busy ? t('new.creating') : t('ct.create')}</button>
		{/if}
	</div>
</form>
