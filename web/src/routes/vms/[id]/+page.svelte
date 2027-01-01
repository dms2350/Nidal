<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { vmTabs } from '#lib/menu.ts';
	import { onMount } from 'svelte';
	import {
		api,
		errorText,
		type ImageView,
		type Instance,
		type BackupStore,
		type NodeThinPool,
		type BackupView,
		type InstanceSnapshot,
		type NetworkView,
		type NodeCapacity,
		type NodeEntry,
		type Point,
		type Priv,
		type RuntimeInfo
	} from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { PERIODS, pick, type Period } from '#lib/chart.ts';
	import { canMove } from '#lib/ha.ts';
	import { NIC_MODELS, formatBytes, formatIp, formatPct, formatRam, formatTime, formatUptime, isSharedStore, parseTags, vmLabel } from '#lib/format.ts';
	import BootOrder from '#lib/components/BootOrder.svelte';
	import Chart from '#lib/components/Chart.svelte';
	import CloudInit from '#lib/components/CloudInit.svelte';
	import Tag from '#lib/components/Tag.svelte';
	import SshHint from '#lib/components/SshHint.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import FirewallEditor from '#lib/components/FirewallEditor.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import PeriodPicker from '#lib/components/PeriodPicker.svelte';
	import SerialConsole from '#lib/components/SerialConsole.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import VmActions from '#lib/components/VmActions.svelte';
	import ContainerHardware from '#lib/components/ContainerHardware.svelte';
	import VmHardware from '#lib/components/VmHardware.svelte';
	import VmHistory from '#lib/components/VmHistory.svelte';
	import Permissions from '#lib/components/Permissions.svelte';
	import VncConsole from '#lib/components/VncConsole.svelte';
	import { can } from '#lib/session.svelte.ts';

	let vm = $state<Instance>();
	let isos = $state<ImageView[]>([]);
	let networks = $state<NetworkView[]>([]);
	let network = $derived(networks.find((x) => x.name === vm?.network));
	let error = $state<string | null>(null);
	/** Fallo de la recarga periódica, aparte: si no, cada recarga borraría el error de la última acción. */
	let loadError = $state<string | null>(null);
	let notFound = $state(false);
	let console_ = $state<'serial' | 'vnc' | null>(null);
	let tplName = $state('');
	let cloneName = $state('');
	let cloneNode = $state('');
	let cloneLinked = $state(true);
	let nodes = $state<NodeEntry[]>([]);
	let migrateTo = $state('');
	// Las pestañas (`?tab=`) salen en la segunda columna del menú; aquí solo en pantallas estrechas.
	let tabs = $derived(vmTabs(nodes.length > 1 && !!vm && can('VM.Allocate', vm.id), can('User.Modify')));
	let tab = $derived(tabs.find(([id]) => id === page.url.searchParams.get('tab'))?.[0] ?? 'resumen');
	// Privilegio que falta para usar los formularios de la pestaña (`null`: ninguno). Quien decide es la API.
	const TAB_PRIVS: Partial<Record<string, Priv>> = {
		opciones: 'VM.Config',
		hardware: 'VM.Config',
		cortafuegos: 'VM.Config',
		instantaneas: 'VM.Snapshot',
		copias: 'VM.Backup',
		consola: 'VM.Console'
	};
	let readOnly = $derived.by(() => {
		const p = TAB_PRIVS[tab];
		return p && vm && !can(p, vm.id) ? p : null;
	});
	let capacity = $state.raw<NodeCapacity[]>([]);
	/** El nodo del contenedor no tiene intercambio, así que dentro tampoco. */
	let noSwap = $derived(capacity.find((n) => n.node === vm?.node)?.swap_mb === 0);
	let runtime = $state<RuntimeInfo>();
	let now = $state(Date.now() / 1000);
	// Copia editable: no la pisa la recarga de cada 5 s.
	let settings = $state<{ name: string; rtc_local: boolean; autostart: boolean; start_order: number; start_delay: number; shutdown_timeout: number; protection: boolean; ha: boolean; template: boolean } | null>(null);
	let savedSettings = $state(false);
	/** Etiquetas y notas que se están editando; `null`: no se editan. */
	let tagsDraft = $state<string | null>(null);
	let notesDraft = $state<string | null>(null);
	let period = $state<Period>('hour');
	let peaks = $state(false);
	let history = $state.raw<Point[]>([]);
	let snapshots = $state<InstanceSnapshot[]>([]);
	let snapName = $state('');
	let snapDesc = $state('');
	let snapRam = $state(false);
	let snapBusy = $state(false);
	/** Instantánea cuya descripción se está editando. */
	let snapEdit = $state<{ name: string; description: string } | null>(null);
	let backups = $state<BackupView[]>([]);
	let stores = $state<BackupStore[]>([]);
	let pools = $state<NodeThinPool[]>([]);
	// Adónde se pueden mover los discos: con HA, solo a un almacén compartido.
	let moveTargets = $derived(
		[...stores.filter((s) => !s.s3 && !s.node).map((s) => s.name), ...pools.filter((p) => p.node === vm?.node).map((p) => p.name)].filter(
			(s) => s !== vm?.store && (!vm?.ha || isSharedStore(s))
		)
	);
	let backupStore = $state('local');
	let backupNotes = $state('');
	let backupProtected = $state(false);
	// Uno en un disco solo sirve a las VMs de su nodo.
	let backupStores = $derived(stores.filter((s) => !s.node || s.node === vm?.node));

	let live = $derived(vm ? (metrics.vms[vm.id] ?? []) : []);
	let points = $derived(period === 'hour' ? live : history);
	let range = $derived(period === 'hour' ? undefined : PERIODS[period]);
	/** Uso de ahora mismo; apagada, la última muestra ya no vale. */
	let usage = $derived(vm?.observed_state === 'running' ? live.at(-1) : undefined);
	let ramBytes = $derived((vm?.booted_memory_mb ?? vm?.memory_mb ?? 0) * 1024 * 1024);

	// El historial que guarda el servidor crece cada 5 minutos: basta con pedirlo cada uno.
	$effect(() => {
		if (period === 'hour' || tab !== 'resumen') return;
		const query = `period=${period}&max=${peaks}`;
		let stale = false;
		history = [];
		const fetchHistory = async () => {
			try {
				const h = await api<Point[]>('GET', `/api/instances/${page.params.id}/metrics?${query}`);
				if (!stale) history = h;
			} catch (e) {
				if (!stale) error = errorText(e);
			}
		};
		fetchHistory();
		const timer = setInterval(fetchHistory, 60_000);
		return () => {
			stale = true;
			clearInterval(timer);
		};
	});
	let alive = $derived(vm?.observed_state === 'running' || vm?.observed_state === 'paused');
	let hibernated = $derived(vm?.observed_state === 'hibernated');

	async function load() {
		try {
			vm = await api<Instance>('GET', `/api/instances/${page.params.id}`);
			loadError = null;
			metrics.loadVm(vm.id);
			settings ??= { name: vm.name, rtc_local: vm.rtc_local, autostart: vm.autostart, start_order: vm.start_order, start_delay: vm.start_delay, shutdown_timeout: vm.shutdown_timeout, protection: vm.protection, ha: vm.ha, template: vm.template };
			now = Date.now() / 1000;
			const id = vm.id;
			api<InstanceSnapshot[]>('GET', `/api/instances/${id}/snapshots`).then((x) => (snapshots = x), () => {});
			api<BackupView[]>('GET', `/api/backups?instance=${id}`).then((x) => (backups = x), () => {});
			// Puede tardar 2 s si el invitado no tiene Guest Agent: no bloquea el resto.
			api<RuntimeInfo>('GET', `/api/instances/${id}/runtime`).then((r) => (runtime = r), () => {});
		} catch (e) {
			notFound = (e as { status?: number }).status === 404;
			loadError = errorText(e);
		}
	}

	async function saveSettings(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		savedSettings = false;
		try {
			const s = settings!;
			vm = await api<Instance>('PATCH', `/api/instances/${vm!.id}`, {
				name: s.name,
				...(vm!.container ? {} : { rtc_local: s.rtc_local }),
				ha: s.ha,
				template: s.template,
				autostart: s.autostart,
				start_order: s.start_order,
				start_delay: s.start_delay,
				shutdown_timeout: s.shutdown_timeout,
				protection: s.protection
			});
			savedSettings = true;
			load();
		} catch (err) {
			error = errorText(err);
		}
	}

	/** Cambia un ajuste suelto desde la cabecera o el Resumen, sin tocar lo que haya a medio escribir en Opciones. */
	async function patch(body: { tags: string[] } | { notes: string } | { template: boolean } | { ha: boolean } | { boot_order: string[] }) {
		error = null;
		try {
			vm = await api<Instance>('PATCH', `/api/instances/${vm!.id}`, body);
			if (settings && ('template' in body || 'ha' in body)) Object.assign(settings, body);
			return true;
		} catch (err) {
			error = errorText(err);
			return false;
		}
	}

	async function saveTags(e: SubmitEvent) {
		e.preventDefault();
		if (await patch({ tags: parseTags(tagsDraft!) })) tagsDraft = null;
	}

	async function saveNotes(e: SubmitEvent) {
		e.preventDefault();
		if (await patch({ notes: notesDraft! })) notesDraft = null;
	}

	/** Acción sobre las instantáneas; recarga la ficha al terminar. */
	async function snapAction(run: () => Promise<unknown>) {
		error = null;
		snapBusy = true;
		try {
			await run();
			await load();
		} catch (err) {
			error = errorText(err);
		} finally {
			snapBusy = false;
		}
	}

	function createSnapshot(e: SubmitEvent) {
		e.preventDefault();
		snapAction(async () => {
			const ram = snapRam && vm!.observed_state === 'running';
			const res = await api<InstanceSnapshot | { task_id: string }>('POST', `/api/instances/${vm!.id}/snapshots`, { name: snapName, description: snapDesc, ram });
			snapName = snapDesc = '';
			if ('task_id' in res) await goto(`/tasks/${res.task_id}`);
		});
	}

	function saveSnapDescription(e: SubmitEvent) {
		e.preventDefault();
		const { name, description } = snapEdit!;
		snapAction(async () => {
			await api('PATCH', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}`, { description });
			snapEdit = null;
		});
	}

	function revertSnapshot(name: string, ram: boolean) {
		if (!confirm(t('vmd.confirmRevert', { vm: vm!.name, name }) + (ram ? ` ${t('vmd.revertRamNote')}` : ''))) return;
		snapAction(() => api('POST', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}/revert?ram=${ram}`));
	}

	function deleteSnapshot(name: string) {
		if (!confirm(t('vmd.confirmDeleteSnap', { name }))) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}`));
	}

	async function backupNow() {
		error = null;
		snapBusy = true;
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/backup`, { store: backupStore, notes: backupNotes.trim(), protected: backupProtected });
			await goto(`/tasks/${res.task_id}`);
		} catch (e) {
			error = errorText(e);
		}
		snapBusy = false;
	}

	async function saveImage(e: SubmitEvent) {
		e.preventDefault();
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/save-image`, { name: vm!.container && !tplName.endsWith('.ct') ? `${tplName}.ct` : tplName });
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	async function cloneVm(e: SubmitEvent) {
		e.preventDefault();
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/clone`, {
				name: cloneName,
				node: cloneNode || undefined,
				linked: vm!.template && cloneLinked
			});
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	async function migrate(e: SubmitEvent) {
		e.preventDefault();
		if (vm!.container && vm!.observed_state === 'running' && !confirm(t('ct.confirmMigrate', { name: vmLabel(vm!) }))) return;
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/migrate`, {
				node: migrateTo,
				online: vm!.observed_state === 'running'
			});
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	onMount(() => {
		load();
		api<NodeEntry[]>('GET', '/api/nodes').then((n) => (nodes = n), () => {});
		api<BackupStore[]>('GET', '/api/backup-stores').then((s) => (stores = s.filter((x) => x.enabled)), () => {});
		api<NodeThinPool[]>('GET', '/api/thin-pools').then((p) => (pools = p), () => {});
		api<ImageView[]>('GET', '/api/images').then((i) => (isos = i.filter((x) => x.format === 'iso')), () => {});
		api<NetworkView[]>('GET', '/api/networks').then((n) => (networks = n), () => {});
		if (can('Sys.Audit')) api<NodeCapacity[]>('GET', '/api/capacity').then((c) => (capacity = c), () => {});
		const timer = setInterval(load, 5000);
		metrics.start();
		return () => {
			clearInterval(timer);
			metrics.stop();
		};
	});
</script>

<svelte:head><title>{vm ? vmLabel(vm) : 'VM'} · Nidal</title></svelte:head>

<p class="mb-2"><a class="link" href="/vms">← VMs</a></p>
<ErrorBanner message={error ?? loadError} />
{#if vm}
	<div class="mt-2 mb-4 flex flex-wrap items-center gap-3">
		<h1>{vmLabel(vm)}</h1>
		<StateBadge state={vm.observed_state} />
		{#if tagsDraft !== null}
			<form class="flex flex-wrap items-center gap-2" onsubmit={saveTags}>
				<!-- svelte-ignore a11y_autofocus -->
				<input class="input w-64" aria-label={t('vmd.tagsLabel')} title={t('vmd.tagsHelp')} placeholder="prod, web" autofocus bind:value={tagsDraft} onkeydown={(e) => e.key === 'Escape' && (tagsDraft = null)} />
				<button class="btn btn-sm btn-primary">{t('common.save')}</button>
				<button type="button" class="btn btn-sm" onclick={() => (tagsDraft = null)}>{t('common.cancel')}</button>
			</form>
		{:else}
			{#each vm.tags as tag (tag)}<Tag {tag} />{/each}
			{#if can('VM.Config', vm.id)}
				<button type="button" class="btn btn-sm inline-flex items-center" aria-label={t('vmd.editTags')} title={t('vmd.editTags')} onclick={() => (tagsDraft = vm!.tags.join(', '))}><Icon name="tag" size={14} />{#if !vm.tags.length}<span class="ml-1">{t('vmd.addTags')}</span>{/if}</button>
			{/if}
		{/if}
	</div>
	{#if vm.container}<p class="-mt-2 mb-3 text-sm text-slate-600">{t('ct.container')} ({t('ct.testing')})</p>{/if}
	{#snippet more()}
		{@const off = vm!.observed_state === 'stopped'}
		{#if can('VM.Allocate')}<a class="btn btn-sm text-center" href="/vms/{vm!.id}?tab=opciones#clone-h">{t('vmd.clone')}</a>{/if}
		{#if tabs.some(([id]) => id === 'migrar')}<a class="btn btn-sm text-center" href="/vms/{vm!.id}?tab=migrar">{t('tab.migrate')}</a>{/if}
		{#if can('VM.Config', vm!.id)}
			<button type="button" class="btn btn-sm" disabled={!off || vm!.ha} title={!off || vm!.ha ? t('vmd.templateNeeds') : undefined} onclick={() => (vm!.template || confirm(t('vmd.confirmTemplate', { vm: vmLabel(vm!) }))) && patch({ template: !vm!.template })}>{t(vm!.template ? 'vmd.fromTemplate' : 'vmd.toTemplate')}</button>
			<button type="button" class="btn btn-sm" disabled={!off || vm!.template || !canMove(vm!)} title={off && canMove(vm!) ? undefined : t('vmd.haNeeds')} onclick={() => patch({ ha: !vm!.ha })}>{t(vm!.ha ? 'vmd.haOff' : 'vmd.haOn')}</button>
		{/if}
	{/snippet}
	<VmActions {vm} more={(can('VM.Allocate') || can('VM.Allocate', vm.id) || can('VM.Config', vm.id)) ? more : undefined} onchange={() => { error = null; load(); }} ondeleted={() => goto('/vms')} onerror={(m) => (error = m)} />

	<div class="mt-4">
		<nav aria-label={t('vmd.sections')} class="mb-2 flex flex-wrap gap-1 lg:hidden">
			{#each tabs as [id, name] (id)}
				<a href="/vms/{vm.id}?tab={id}" aria-current={tab === id ? 'page' : undefined} class="rounded px-3 py-1.5 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]">{t(name)}</a>
			{/each}
		</nav>
		<div class="min-w-0 flex-1 [&>section:first-child]:mt-0 [&>fieldset:first-child>section:first-child]:mt-0">
	{#if tab === 'resumen'}
	<section class="mt-4 grid gap-4 sm:grid-cols-2" aria-label={t('vmd.usage')}>
		<div class="card">
			<p class="mb-1 flex justify-between gap-2 text-sm"><span class="font-medium">{t('dash.cpuUse')}</span><span>{usage ? formatPct(usage.cpu_pct) : '—'} {t('vmd.ofVcpus', { n: vm.booted_vcpus ?? vm.vcpus })}</span></p>
			<UsageBar pct={usage?.cpu_pct ?? 0} label={t('dash.cpuUse')} />
		</div>
		<div class="card">
			<p class="mb-1 flex justify-between gap-2 text-sm"><span class="font-medium">{t('dash.memUse')}</span><span>{usage ? formatBytes(usage.mem_bytes) : '—'} {t('vmd.ofTotal', { total: formatBytes(ramBytes) })}</span></p>
			<UsageBar pct={usage && ramBytes ? (usage.mem_bytes / ramBytes) * 100 : 0} label={t('dash.memUse')} />
		</div>
	</section>

	<section class="card mt-4" aria-label={t('vmd.data')}>
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm sm:grid-cols-[auto_1fr_auto_1fr]">
			<dt class="text-slate-600">{t('new.network')}</dt><dd>{vm.network}</dd>
			<dt class="text-slate-600">IP</dt><dd>{formatIp(vm)}</dd>
			<SshHint {vm} />
			<dt class="text-slate-600">MAC</dt><dd class="font-mono">{vm.mac}</dd>
			{#if vm.container}<dt class="text-slate-600">{t('ct.template')}</dt><dd>{vm.image.replace(/\.ct$/, '')}</dd>{:else}<dt class="text-slate-600">{t('col.image')}</dt><dd>{vm.image} ({vm.image_format === 'iso' ? 'ISO' : 'qcow2'})</dd>{/if}
			<dt class="text-slate-600">vCPU</dt>
			<dd>{#if vm.booted_vcpus != null && vm.booted_vcpus !== vm.vcpus}{vm.booted_vcpus} <span class="text-amber-800">→ {vm.vcpus} {t('vmd.onReboot')}</span>{:else}{vm.vcpus}{/if}</dd>
			<dt class="text-slate-600">RAM</dt>
			<dd>{#if vm.booted_memory_mb != null && vm.booted_memory_mb !== vm.memory_mb}{formatRam(vm.booted_memory_mb)} <span class="text-amber-800">→ {formatRam(vm.memory_mb)} {t('vmd.onReboot')}</span>{:else}{formatRam(vm.memory_mb)}{/if}</dd>
			<dt class="text-slate-600">{t('col.disk')}</dt><dd>{vm.disk_gb} GB · {vm.store === 'local' ? t('new.localDisk') : vm.store}{vm.ha ? ' · HA' : ''}{#if vm.linked_to} · <a class="underline" href="/vms/{vm.linked_to}">{t('vmd.linkedClone')}</a>{/if}</dd>
			{#if vm.container}
				<dt class="text-slate-600">{t('ct.swapName')}</dt><dd>{formatRam(vm.container.swap_mb ?? 0)}{#if noSwap && vm.container.swap_mb}{' '}<span class="text-amber-800">· {t('ct.noSwap')}</span>{/if}</dd>
			{:else}
			<dt class="text-slate-600">Firmware</dt><dd>{vm.firmware.toUpperCase()}{vm.secure_boot ? ' + Secure Boot' : ''}{vm.tpm ? ' · TPM' : ''} · CPU {vm.cpu}</dd>
			<dt class="text-slate-600">{t('vmd.diskNet')}</dt><dd>{vm.disk_bus === 'sata' ? 'SATA' : 'virtio'} · {NIC_MODELS[vm.nic_model]}</dd>
			{/if}
			<dt class="text-slate-600">{t('vmd.desired')}</dt><dd>{vm.desired_state === 'running' ? t('vmd.wantRunning') : t('vmd.wantStopped')}</dd>
			<dt class="text-slate-600">{t('vmd.uptime')}</dt>
			<dd>{runtime?.started_at != null ? formatUptime(now - runtime.started_at) : '—'}</dd>
			<dt class="text-slate-600">{t('vmd.guestIps')}</dt>
			<dd>
				{#if vm.container}
					{runtime?.guest_ips.join(', ') || '—'}
				{:else if runtime?.guest_agent}
					{runtime.guest_ips.length ? runtime.guest_ips.join(', ') : t('vmd.noAddresses')}
				{:else if alive}
					<details>
						<summary class="cursor-pointer text-slate-600">{t('vmd.installAgent')}</summary>
						<p class="mt-1 text-sm">{t('vmd.agentHelp')}</p>
						<p class="mt-2 text-sm">Debian, Ubuntu</p>
						<code class="block break-words select-all">sudo apt update && sudo apt install -y qemu-guest-agent && sudo systemctl start qemu-guest-agent</code>
						<p class="mt-2 text-sm">Fedora, Rocky, AlmaLinux</p>
						<code class="block break-words select-all">sudo dnf install -y qemu-guest-agent && sudo systemctl start qemu-guest-agent</code>
						<p class="mt-2 text-sm">Windows</p>
						<p class="text-sm">{t('vmd.agentWindows')} <code>guest-agent\qemu-ga-x86_64.msi</code></p>
					</details>
				{:else}—{/if}
			</dd>
		</dl>
	</section>

	{/if}
	{#if readOnly}<p class="card mb-4 text-sm">{t('vmd.readOnly', { priv: readOnly })}</p>{/if}
	<fieldset class="contents" disabled={!!readOnly}>
	{#if tab === 'opciones'}
	{#if settings}
		<section class="card mt-4" aria-label={t('vmd.notesBoot')}>
			<h2>{t('vmd.notesBoot')}</h2>
			<form class="mt-2 grid gap-3" onsubmit={saveSettings}>
				<div>
					<label for="vm-name" class="mb-1 block text-sm">{t('col.name')}</label>
					<input id="vm-name" class="input max-w-xs" bind:value={settings.name} required pattern="[a-z0-9]([a-z0-9\-]*[a-z0-9])?" maxlength="63" aria-describedby="name-help" />
					<p id="name-help" class="mt-1 text-xs text-slate-600">{t(vm.container ? 'ct.rename' : 'vmd.nameHelp')}</p>
				</div>
				<div class="flex flex-wrap items-end gap-4">
					<label class="flex items-center gap-2 text-sm">
						<input type="checkbox" bind:checked={settings.autostart} /> {t('vmd.autostart')}
					</label>
					<div>
						<label for="order" class="mb-1 block text-sm">{t('vmd.order')}</label>
						<input id="order" type="number" class="input w-24" min="0" max="9999" bind:value={settings.start_order} required aria-describedby="order-help" />
					</div>
					<div>
						<label for="delay" class="mb-1 block text-sm">{t('vmd.delay')}</label>
						<input id="delay" type="number" class="input w-24" min="0" max="3600" required bind:value={settings.start_delay} disabled={!settings.autostart} aria-describedby="order-help" />
					</div>
				</div>
				<p id="order-help" class="text-xs text-slate-600">{t('vmd.orderHelp')}</p>
				<div>
					<label for="stop-timeout" class="mb-1 block text-sm">{t('vmd.stopTimeout')}</label>
					<input id="stop-timeout" type="number" class="input w-24" min="10" max="300" required bind:value={settings.shutdown_timeout} aria-describedby="stop-help" />
					<p id="stop-help" class="mt-1 text-xs text-slate-600">{t('vmd.stopHelp')}</p>
				</div>
				{#if !vm.container}
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.rtc_local} disabled={vm.observed_state !== 'stopped'} aria-describedby="rtc-help" /> {t('vmd.rtcLocal')}
				</label>
				<p id="rtc-help" class="-mt-2 text-xs text-slate-600">{t('vmd.rtcLocalHelp')}</p>
				{/if}
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.protection} aria-describedby="prot-help" /> {t('vmd.protection')}
				</label>
				<p id="prot-help" class="-mt-2 text-xs text-slate-600">{t('vmd.protectionHelp')}</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.ha} disabled={!canMove(vm) || vm.observed_state !== 'stopped'} aria-describedby="ha-help" /> {t('vmd.ha')}
				</label>
				<p id="ha-help" class="-mt-2 text-xs text-slate-600">{t(canMove(vm) ? 'vmd.haHelp' : 'vmd.haLocal')}</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.template} disabled={vm.ha || vm.observed_state !== 'stopped'} aria-describedby="tpl-help" /> {t('vmd.template')}
				</label>
				<p id="tpl-help" class="-mt-2 text-xs text-slate-600">{t('vmd.templateHelp')}</p>
				<div class="flex items-center gap-3">
					<button class="btn btn-primary">{t('common.save')}</button>
					{#if savedSettings}<span class="text-sm text-emerald-800" role="status">{t('vmd.saved')}</span>{/if}
				</div>
			</form>
		</section>
		{#if !vm.container}
			<BootOrder {vm} save={(boot_order) => patch({ boot_order })} />
			<CloudInit id={vm.id} onerror={(m) => (error = m)} />
		{/if}
	{/if}

	{/if}
	{#if tab === 'hardware'}
		{#if vm.container}<ContainerHardware {vm} {networks} {moveTargets} {noSwap} onchange={load} onerror={(m) => (error = m)} />{:else}<VmHardware {vm} {isos} {networks} {moveTargets} onchange={load} onerror={(m) => (error = m)} />{/if}
	{/if}
	{#if tab === 'resumen'}
	{#if vm.image_format === 'iso' && vm.ip && vm.ip_prefix != null && vm.gateway}
		<section class="card mt-4" aria-label={t('vmd.installerNet')}>
			<h2>{t('vmd.installerNet')}</h2>
			{#if vm.ip_source === 'static'}
				<p class="text-sm">{t('vmd.installerStatic')}</p>
			{:else}
				<p class="text-sm">{t('vmd.installerDhcp')}</p>
			{/if}
			<dl class="mt-2 grid grid-cols-[auto_1fr] gap-x-4 text-sm">
				<dt class="text-slate-600">{t('nodes.address')}</dt><dd><code>{vm.ip}/{vm.ip_prefix}</code></dd>
				<dt class="text-slate-600">{t('new.gateway')}</dt><dd><code>{vm.gateway}</code></dd>
				{#if network?.dns.length}<dt class="text-slate-600">DNS</dt><dd><code>{network.dns.join(', ')}</code></dd>{/if}
			</dl>
		</section>
	{/if}

	<section class="card mt-4" aria-labelledby="notes-h">
		<div class="flex items-center justify-between gap-2">
			<h2 id="notes-h">{t('nav.notes')}</h2>
			{#if notesDraft === null && can('VM.Config', vm.id)}<button type="button" class="btn btn-sm" onclick={() => (notesDraft = vm!.notes)}>{t('common.edit')}</button>{/if}
		</div>
		{#if notesDraft !== null}
			<form class="mt-2 grid gap-2" onsubmit={saveNotes}>
				<textarea class="input h-32 w-full" maxlength="4000" aria-labelledby="notes-h" bind:value={notesDraft}></textarea>
				<div class="flex gap-2">
					<button class="btn btn-sm btn-primary">{t('common.save')}</button>
					<button type="button" class="btn btn-sm" onclick={() => (notesDraft = null)}>{t('common.cancel')}</button>
				</div>
			</form>
		{:else if vm.notes}
			<p class="mt-1 text-sm break-words whitespace-pre-wrap">{vm.notes}</p>
		{:else}
			<p class="mt-1 text-sm text-slate-600">{t('vmd.noNotes')}</p>
		{/if}
	</section>

	<PeriodPicker bind:period bind:peaks empty={!history.length} />
	<section class="mt-4 grid gap-4 lg:grid-cols-2" aria-label={t('vmd.metrics')}>
		<div class="card"><Chart {range} title="CPU" unit="pct" series={[{ label: 'CPU', samples: pick(points, (p) => p.cpu_pct) }]} /></div>
		<div class="card"><Chart {range} title={t('dash.memory')} unit="bytes" max={vm.memory_mb * 1024 * 1024} series={[{ label: t('dash.used'), color: 'violet', samples: pick(points, (p) => p.mem_bytes) }]} /></div>
		<div class="card">
			<Chart {range} title={t('col.disk')} unit="rate" series={[
				{ label: t('vmd.read'), samples: pick(points, (p) => p.disk_rd_bps) },
				{ label: t('vmd.write'), color: 'amber', samples: pick(points, (p) => p.disk_wr_bps) }
			]} />
		</div>
		<div class="card">
			<Chart {range} title={t('new.network')} unit="rate" series={[
				{ label: t('vmd.received'), color: 'emerald', samples: pick(points, (p) => p.net_rx_bps) },
				{ label: t('vmd.sent'), color: 'sky', samples: pick(points, (p) => p.net_tx_bps) }
			]} />
		</div>
	</section>

	{/if}
	{#if tab === 'instantaneas'}
	<section class="card mt-4" aria-label={t('tab.snapshots')}>
		<h2>{t('tab.snapshots')}</h2>
		<p class="text-sm text-slate-600">
			{t(vm.container ? 'ct.snapIntro' : 'vmd.snapIntro')}
		</p>
		{#if snapshots.length}
			<div class="mt-2 overflow-x-auto">
				<table class="w-full text-left text-sm">
					<thead class="text-slate-600">
						<tr><th class="py-1 pr-4 font-normal">{t('col.name')}</th><th class="py-1 pr-4 font-normal">{t('vmd.created')}</th><th class="py-1 pr-4 font-normal">{t('vmd.description')}</th><th class="py-1 font-normal"><span class="sr-only">{t('col.actions')}</span></th></tr>
					</thead>
					<tbody>
						{#each snapshots as sn (sn.name)}
							<tr class="border-t border-slate-100">
								<td class="py-1 pr-4 font-medium">{sn.name}</td>
								<td class="py-1 pr-4 whitespace-nowrap">{formatTime(sn.created_at)}{#if sn.vm_running}<span class="text-slate-600"> · {t(sn.ram ? 'vmd.withRam' : 'vmd.wantRunning')}</span>{/if}</td>
								<td class="py-1 pr-4">
									{#if snapEdit?.name === sn.name}
										<form class="flex flex-wrap gap-2" onsubmit={saveSnapDescription}>
											<input class="input min-w-48 flex-1" maxlength="500" aria-label={t('vmd.description')} bind:value={snapEdit.description} />
											<button class="btn btn-primary" disabled={snapBusy}>{t('common.save')}</button>
											<button type="button" class="btn" onclick={() => (snapEdit = null)}>{t('common.cancel')}</button>
										</form>
									{:else}
										{sn.description}
									{/if}
								</td>
								<td class="py-1 whitespace-nowrap">
									<button type="button" class="btn" disabled={snapBusy || vm.observed_state !== 'stopped'} title={vm.observed_state !== 'stopped' ? t('vmd.stopToRevert') : undefined} onclick={() => revertSnapshot(sn.name, sn.ram)}>{t('vmd.revert')}</button>
									{#if sn.ram}
										<button type="button" class="btn" disabled={snapBusy || vm.observed_state !== 'stopped'} title={vm.observed_state !== 'stopped' ? t('vmd.stopToRevert') : t('vmd.revertDisksHelp')} onclick={() => revertSnapshot(sn.name, false)}>{t('vmd.revertDisks')}</button>
									{/if}
									<button type="button" class="btn" disabled={snapBusy} aria-label={t('vmd.editSnap', { name: sn.name })} onclick={() => (snapEdit = { name: sn.name, description: sn.description })}>{t('common.edit')}</button>
									<button type="button" class="btn" disabled={snapBusy} onclick={() => deleteSnapshot(sn.name)}>{t('common.delete')}</button>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
			<p class="mt-2 text-xs text-slate-600">{t('vmd.snapHelp')}</p>
		{/if}
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={createSnapshot}>
			<div>
				<label for="snapname" class="mb-1 block text-sm">{t('col.name')}</label>
				<input id="snapname" class="input" placeholder={t('vmd.snapPh')} maxlength="40" bind:value={snapName} required />
			</div>
			<div class="min-w-48 flex-1">
				<label for="snapdesc" class="mb-1 block text-sm">{t('vmd.descOpt')}</label>
				<input id="snapdesc" class="input w-full" maxlength="500" bind:value={snapDesc} />
			</div>
			<button class="btn btn-primary" disabled={snapBusy || !snapName}>{t('action.snapshot')}</button>
			{#if !vm.container}
			<label class="flex w-full items-center gap-2 text-sm">
				<input type="checkbox" bind:checked={snapRam} disabled={vm.observed_state !== 'running'} />
				{t('vmd.snapRam')}
			</label>
			<p class="w-full text-xs text-slate-600">{t(vm.observed_state === 'running' ? 'vmd.snapRamHelp' : 'vmd.snapRamOff')}</p>
			{/if}
		</form>
	</section>

	{/if}
	{#if tab === 'cortafuegos'}
	<section class="card mt-4" aria-labelledby="fw-h">
		<h2 id="fw-h">{t('tab.firewall')}</h2>
		<p class="mb-2 text-sm text-slate-600">{t('vmd.fwIntro')}</p>
		<FirewallEditor url={`/api/instances/${vm.id}/firewall`} warnNoAccept />
	</section>

	{/if}
	{#if tab === 'copias'}
	<section class="card mt-4" aria-labelledby="bk-h">
		<h2 id="bk-h">{t('bk.title')}</h2>
		<p class="mb-2 text-sm text-slate-600">{t('vmd.bkIntro')}</p>
		{#if backups.length}
			<table class="mb-2 w-full text-sm">
				<thead><tr class="text-left text-slate-600"><th class="py-1 pr-4 font-normal">{t('bk.date')}</th><th class="py-1 pr-4 font-normal">{t('col.size')}</th><th class="py-1 pr-4 font-normal">{t('bk.origin')}</th><th class="py-1 font-normal">{t('bk.notes')}</th></tr></thead>
				<tbody>
					{#each backups.slice(0, 5) as b (b.id)}
						<tr><td class="py-1 pr-4 whitespace-nowrap">{formatTime(b.created_at)}{#if b.protected}{' '}<span class="text-xs text-slate-600" title={t('bk.protectedTitle')}>({t('bk.protected')})</span>{/if}</td><td class="py-1 pr-4">{formatBytes(b.size_bytes)}</td><td class="py-1 pr-4">{b.job ?? t('bk.manual')}</td><td class="py-1 break-words">{b.notes}</td></tr>
					{/each}
				</tbody>
			</table>
		{/if}
		<div class="flex flex-wrap items-center gap-3">
			{#if backupStores.length > 1}
				<label class="flex items-center gap-2 text-sm">{t('bk.store')}
					<select class="input w-auto" bind:value={backupStore}>
						{#each backupStores as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
					</select>
				</label>
			{/if}
			<label class="flex items-center gap-2 text-sm">{t('bk.notes')} <input class="input w-auto" maxlength="1000" bind:value={backupNotes} /></label>
			{#if can('Datastore.Allocate')}<label class="flex items-center gap-2 text-sm"><input type="checkbox" bind:checked={backupProtected} /> {t('bk.protectNew')}</label>{/if}
			<button type="button" class="btn btn-primary" disabled={snapBusy} onclick={backupNow}>{t('vmd.backupNow')}</button>
			<a class="link text-sm" href="/backups">{backups.length > 1 ? t('vmd.seeN', { n: backups.length }) : backups.length ? t('vmd.seeOne') : t('vmd.schedule')}</a>
		</div>
	</section>

	{/if}
	</fieldset>
	{#if tab === 'opciones'}
	{#if can('Datastore.Allocate')}
	<section class="card mt-4" aria-label={t(vm.container ? 'ct.saveTemplate' : 'vmd.saveImage')}>
		<h2>{t(vm.container ? 'ct.saveTemplate' : 'vmd.saveImage')}</h2>
		{#if vm.container}<p class="text-sm text-slate-600">{t('ct.saveTemplateHelp')}</p>{/if}
		{#if vm.observed_state === 'stopped'}
			<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={saveImage}>
				<div>
					<label for="tpl" class="mb-1 block text-sm">{t('img.imageName')}</label>
					<input id="tpl" class="input" bind:value={tplName} required placeholder={vm.container ? `${vm.name}.ct` : undefined} />
				</div>
				<button class="btn btn-primary" disabled={!tplName}>{t('common.save')}</button>
			</form>
		{:else}
			<p class="text-sm text-slate-600">{t(vm.container ? 'ct.stopToSave' : 'vmd.stopToSave')}</p>
		{/if}
	</section>
	{/if}
	{#if can('VM.Allocate')}
	<section class="card mt-4" aria-labelledby="clone-h">
		<h2 id="clone-h">{t('vmd.clone')}</h2>
		{#if vm.observed_state !== 'error'}
			<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={cloneVm}>
				<div>
					<label for="clone-name" class="mb-1 block text-sm">{t('col.name')}</label>
					<input id="clone-name" class="input" bind:value={cloneName} required pattern="[A-Za-z0-9][A-Za-z0-9\-]*" maxlength="63" />
				</div>
				{#if isSharedStore(vm.store) && nodes.length > 1}
					<div>
						<label for="clone-node" class="mb-1 block text-sm">{t('vmd.targetNode')}</label>
						<select id="clone-node" class="input" bind:value={cloneNode}>
							<option value="">{t('vmd.cloneSameNode')}</option>
							{#each nodes.filter((n) => n.id !== vm?.node) as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
						</select>
					</div>
				{/if}
				{#if vm.template}
					<label class="flex items-center gap-2 py-2 text-sm">
						<input type="checkbox" bind:checked={cloneLinked} aria-describedby="linked-help" /> {t('vmd.cloneLinked')}
					</label>
				{/if}
				<button class="btn btn-primary" disabled={!cloneName}>{t('vmd.cloneBtn')}</button>
			</form>
			<p class="mt-2 text-sm text-slate-600">{t(vm.container ? 'ct.cloneHelp' : 'vmd.cloneHelp')}</p>
			{#if vm.template}<p id="linked-help" class="mt-2 text-sm text-slate-600">{t('vmd.cloneLinkedHelp')}</p>{/if}
			{#if alive && !vm.container}<p class="mt-2 text-sm text-slate-600">{t('vmd.cloneLiveHelp')}</p>{/if}
			{#if hibernated}<p class="mt-2 text-sm text-slate-600">{t('vmd.cloneHibernatedHelp')}</p>{/if}
		{/if}
	</section>
	{/if}

	{/if}
	{#if tab === 'migrar'}
	{#if nodes.length > 1 && can('VM.Allocate', vm.id)}
		<section class="card mt-4" aria-label={t('tab.migrate')}>
			<h2>{t('vmd.migrateTitle')}</h2>
			{#if vm.observed_state === 'stopped' || (vm.observed_state === 'running' && (vm.container || isSharedStore(vm.store)))}
				<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={migrate}>
					<div>
						<label for="migrate-node" class="mb-1 block text-sm">{t('vmd.targetNode')}</label>
						<select id="migrate-node" class="input" bind:value={migrateTo} required>
							<option value="" disabled>{t('vmd.chooseNode')}</option>
							{#each nodes.filter((n) => n.id !== vm?.node) as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
						</select>
					</div>
					<button class="btn btn-primary" disabled={!migrateTo}>{t('tab.migrate')}</button>
				</form>
				<p class="mt-2 text-sm text-slate-600">
					{t(vm.observed_state !== 'running' ? 'vmd.migrateHelp' : vm.container ? 'ct.migrateHelp' : 'vmd.liveMigrateHelp')}
				</p>
			{:else}
				<p class="text-sm text-slate-600">{t('vmd.stopToMigrate')}</p>
			{/if}
		</section>
	{/if}

	{/if}
	{#if tab === 'consola'}
	<section class="card mt-4" aria-label={t('vmd.consoles')}>
		<h2>{t('vmd.consoles')}</h2>
		<div class="mt-2 flex flex-wrap gap-2">
			<button type="button" class="btn" aria-pressed={console_ === 'serial'} disabled={!alive || !!readOnly} onclick={() => (console_ = console_ === 'serial' ? null : 'serial')}>{t(vm.container ? 'tab.console' : 'vmd.serial')}</button>
			{#if !vm.container}<button type="button" class="btn" aria-pressed={console_ === 'vnc'} title={vm.display === 'none' ? t('hw.noDisplay') : undefined} disabled={!alive || !!readOnly || vm.display === 'none'} onclick={() => (console_ = console_ === 'vnc' ? null : 'vnc')}>{t('vmd.vnc')}</button>{/if}
			{#if alive && !readOnly && console_}<a class="btn" href="/console/{vm.id}{console_ === 'serial' ? '?kind=serial' : ''}" target="_blank" onclick={() => setTimeout(() => (console_ = null))}>{t('con.window')} ↗</a>{/if}
		</div>
		{#if !alive}<p class="mt-2 text-sm text-slate-600">{t('vmd.consoleNeedsRun')}</p>{:else if vm.container}<p class="mt-2 text-sm text-slate-600">{t('ct.consoleHelp')}</p>{/if}
		<div class="mt-3">
			{#if alive && console_ === 'serial'}
				{#key vm.id}<SerialConsole id={vm.id} />{/key}
			{:else if alive && console_ === 'vnc'}
				{#key vm.id}<VncConsole id={vm.id} />{/key}
			{/if}
		</div>
	</section>

	{/if}
	{#if tab === 'historial'}
	<VmHistory id={vm.id} />
	{/if}
	{#if tab === 'permisos'}
	<Permissions {vm} />
	{/if}
		</div>
	</div>
{:else if notFound}
	<p>{t('vmd.notFound')}</p>
{/if}
