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
		type InstanceEvent,
		type BackupStore,
		type NodeThinPool,
		type BackupView,
		type InstanceSnapshot,
		type NetworkView,
		type NodeEntry,
		type Point,
		type Priv,
		type RuntimeInfo
	} from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { PERIODS, pick, type Period } from '#lib/chart.ts';
	import { CPU_MODELS, NIC_MODELS, actionLabel, formatBytes, formatIp, formatPct, formatTime, formatUptime, isSharedStore, parseTags } from '#lib/format.ts';
	import type { NicModel } from '#lib/api/client.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import FirewallEditor from '#lib/components/FirewallEditor.svelte';
	import Icon from '#lib/components/Icon.svelte';
	import SerialConsole from '#lib/components/SerialConsole.svelte';
	import UsageBar from '#lib/components/UsageBar.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import VmActions from '#lib/components/VmActions.svelte';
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
	let picked = $state<[string, string]>(['', '']);
	let tplName = $state('');
	let cloneName = $state('');
	let cloneNode = $state('');
	let cloneLinked = $state(true);
	let nodes = $state<NodeEntry[]>([]);
	let migrateTo = $state('');
	let moveTo = $state('');
	// Las pestañas (`?tab=`) salen en la segunda columna del menú; aquí solo en pantallas estrechas.
	let tabs = $derived(vmTabs(nodes.length > 1 && !!vm && can('VM.Allocate', vm.id)));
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
	let editing = $state<{ vcpus: number; memory_mb: number; disk_gb: number } | null>(null);
	let runtime = $state<RuntimeInfo>();
	let events = $state<InstanceEvent[]>([]);
	let now = $state(Date.now() / 1000);
	// Copia editable: no la pisa la recarga de cada 5 s.
	let settings = $state<{ autostart: boolean; start_order: number; protection: boolean; ha: boolean; cpu: string; tpm: boolean; secure_boot: boolean; template: boolean } | null>(null);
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
	let snapBusy = $state(false);
	let backups = $state<BackupView[]>([]);
	let stores = $state<BackupStore[]>([]);
	let pools = $state<NodeThinPool[]>([]);
	// Adónde se pueden mover los discos: con HA, solo a un almacén compartido.
	let moveTargets = $derived(
		[...stores.filter((s) => !s.s3).map((s) => s.name), ...pools.filter((p) => p.node === vm?.node).map((p) => p.name)].filter(
			(s) => s !== vm?.store && (!vm?.ha || isSharedStore(s))
		)
	);
	let backupStore = $state('local');
	let nicNet = $state('default');
	let diskGb = $state(10);
	let nicModel = $state<NicModel>('virtio');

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
	/** Encendida, solo se conectan y quitan discos virtio. */
	let disksLocked = $derived(hibernated || (alive && !(vm?.observed_state === 'running' && vm.disk_bus === 'virtio')));
	let nicsLocked = $derived(vm?.observed_state === 'paused' || hibernated);

	async function load() {
		try {
			vm = await api<Instance>('GET', `/api/instances/${page.params.id}`);
			loadError = null;
			metrics.loadVm(vm.id);
			settings ??= { autostart: vm.autostart, start_order: vm.start_order, protection: vm.protection, ha: vm.ha, cpu: vm.cpu, tpm: vm.tpm, secure_boot: vm.secure_boot, template: vm.template };
			now = Date.now() / 1000;
			const id = vm.id;
			api<InstanceEvent[]>('GET', `/api/instances/${id}/events`).then((e) => (events = e), () => {});
			api<InstanceSnapshot[]>('GET', `/api/instances/${id}/snapshots`).then((x) => (snapshots = x), () => {});
			api<BackupView[]>('GET', `/api/backups?instance=${id}`).then((x) => (backups = x), () => {});
			// Puede tardar 2 s si el invitado no tiene Guest Agent: no bloquea el resto.
			api<RuntimeInfo>('GET', `/api/instances/${id}/runtime`).then((r) => (runtime = r), () => {});
		} catch (e) {
			notFound = (e as { status?: number }).status === 404;
			loadError = errorText(e);
		}
	}

	async function setCdrom(slot: number, iso: string | null) {
		error = null;
		try {
			vm = await api<Instance>('PUT', `/api/instances/${vm!.id}/cdroms/${slot}`, { iso });
			picked[slot] = '';
		} catch (e) {
			error = errorText(e);
		}
	}

	async function saveResources(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		try {
			vm = await api<Instance>('PATCH', `/api/instances/${vm!.id}`, editing);
			editing = null;
		} catch (err) {
			error = errorText(err);
		}
	}

	async function saveSettings(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		savedSettings = false;
		try {
			const s = settings!;
			vm = await api<Instance>('PATCH', `/api/instances/${vm!.id}`, {
				autostart: s.autostart,
				start_order: s.start_order,
				protection: s.protection,
				ha: s.ha,
				cpu: s.cpu,
				tpm: s.tpm,
				secure_boot: s.secure_boot,
				template: s.template
			});
			savedSettings = true;
			load();
		} catch (err) {
			error = errorText(err);
		}
	}

	/** Cambia un ajuste suelto desde la cabecera o el Resumen, sin tocar lo que haya a medio escribir en Opciones. */
	async function patch(body: { tags: string[] } | { notes: string } | { template: boolean } | { ha: boolean }) {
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
			await api('POST', `/api/instances/${vm!.id}/snapshots`, { name: snapName, description: snapDesc });
			snapName = snapDesc = '';
		});
	}

	function revertSnapshot(name: string) {
		if (!confirm(t('vmd.confirmRevert', { vm: vm!.name, name }))) return;
		snapAction(() => api('POST', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}/revert`));
	}

	function deleteSnapshot(name: string) {
		if (!confirm(t('vmd.confirmDeleteSnap', { name }))) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}`));
	}

	function addDisk(e: SubmitEvent) {
		e.preventDefault();
		snapAction(() => api('POST', `/api/instances/${vm!.id}/disks`, { size_gb: diskGb }));
	}

	function growDisk(slot: number, now: number) {
		const answer = prompt(t('vmd.growPrompt', { slot, now }), String(now));
		if (!answer) return;
		if (!/^\d+$/.test(answer.trim())) return (error = t('common.needNumber'));
		snapAction(() => api('PATCH', `/api/instances/${vm!.id}/disks/${slot}`, { size_gb: Number(answer) }));
	}

	function removeDisk(slot: number) {
		if (!confirm(t('vmd.confirmRemoveDisk', { slot, vm: vm!.name }))) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/disks/${slot}`));
	}

	function addNic(e: SubmitEvent) {
		e.preventDefault();
		snapAction(() => api('POST', `/api/instances/${vm!.id}/nics`, { network: nicNet, model: nicModel }));
	}

	function removeNic(slot: number) {
		if (!confirm(t('vmd.confirmRemoveNic', { slot, vm: vm!.name }))) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/nics/${slot}`));
	}

	function changeNic(slot: number, now: string, select: HTMLSelectElement) {
		const network = select.value;
		// El desplegable vuelve a la red actual hasta que el cambio esté hecho.
		select.value = now;
		if (!confirm(t('vmd.confirmChangeNic', { slot, vm: vm!.name, net: network }))) return;
		snapAction(() => api('PATCH', `/api/instances/${vm!.id}/nics/${slot}`, { network }));
	}

	function changeIp(e: SubmitEvent) {
		e.preventDefault();
		const form = new FormData(e.currentTarget as HTMLFormElement);
		const text = (name: string) => String(form.get(name)).trim() || null;
		const body = { network: vm!.network, ip: text('ip'), gateway: text('gateway') };
		if (!confirm(t('vmd.confirmChangeIp', { vm: vm!.name, ip: body.ip ?? 'DHCP' }))) return;
		snapAction(() => api('PATCH', `/api/instances/${vm!.id}/nics/0`, body));
	}

	async function backupNow() {
		error = null;
		snapBusy = true;
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/backup`, { store: backupStore });
			await goto(`/tasks/${res.task_id}`);
		} catch (e) {
			error = errorText(e);
		}
		snapBusy = false;
	}

	async function saveImage(e: SubmitEvent) {
		e.preventDefault();
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/save-image`, { name: tplName });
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

	async function moveStore(e: SubmitEvent) {
		e.preventDefault();
		try {
			const res = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/move-store`, { store: moveTo });
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	async function migrate(e: SubmitEvent) {
		e.preventDefault();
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
		api<BackupStore[]>('GET', '/api/backup-stores').then((s) => (stores = s), () => {});
		api<NodeThinPool[]>('GET', '/api/thin-pools').then((p) => (pools = p), () => {});
		api<ImageView[]>('GET', '/api/images').then((i) => (isos = i.filter((x) => x.format === 'iso')), () => {});
		api<NetworkView[]>('GET', '/api/networks').then((n) => (networks = n), () => {});
		const timer = setInterval(load, 5000);
		metrics.start();
		return () => {
			clearInterval(timer);
			metrics.stop();
		};
	});
</script>

<svelte:head><title>{vm?.name ?? 'VM'} · Nidal</title></svelte:head>

<p class="mb-2"><a class="link" href="/vms">← VMs</a></p>
<ErrorBanner message={error ?? loadError} />
{#if vm}
	<div class="mt-2 mb-4 flex flex-wrap items-center gap-3">
		<h1>{vm.name}</h1>
		<StateBadge state={vm.observed_state} />
		{#if tagsDraft !== null}
			<form class="flex flex-wrap items-center gap-2" onsubmit={saveTags}>
				<!-- svelte-ignore a11y_autofocus -->
				<input class="input w-64" aria-label={t('vmd.tagsLabel')} title={t('vmd.tagsHelp')} placeholder="prod, web" autofocus bind:value={tagsDraft} onkeydown={(e) => e.key === 'Escape' && (tagsDraft = null)} />
				<button class="btn btn-sm btn-primary">{t('common.save')}</button>
				<button type="button" class="btn btn-sm" onclick={() => (tagsDraft = null)}>{t('common.cancel')}</button>
			</form>
		{:else}
			{#each vm.tags as tag (tag)}<span class="rounded bg-slate-100 px-2 py-0.5 text-xs text-slate-700">{tag}</span>{/each}
			{#if can('VM.Config', vm.id)}
				<button type="button" class="btn btn-sm" aria-label={t('vmd.editTags')} title={t('vmd.editTags')} onclick={() => (tagsDraft = vm!.tags.join(', '))}><Icon name="tag" size={14} />{#if !vm.tags.length}<span class="ml-1">{t('vmd.addTags')}</span>{/if}</button>
			{/if}
		{/if}
	</div>
	{#snippet more()}
		{@const off = vm!.observed_state === 'stopped'}
		{#if can('VM.Allocate')}<a class="btn btn-sm text-center" href="/vms/{vm!.id}?tab=opciones#clone-h">{t('vmd.clone')}</a>{/if}
		{#if tabs.some(([id]) => id === 'migrar')}<a class="btn btn-sm text-center" href="/vms/{vm!.id}?tab=migrar">{t('tab.migrate')}</a>{/if}
		{#if can('VM.Config', vm!.id)}
			<button type="button" class="btn btn-sm" disabled={!off || vm!.ha} title={!off || vm!.ha ? t('vmd.templateNeeds') : undefined} onclick={() => (vm!.template || confirm(t('vmd.confirmTemplate', { vm: vm!.name }))) && patch({ template: !vm!.template })}>{t(vm!.template ? 'vmd.fromTemplate' : 'vmd.toTemplate')}</button>
			<button type="button" class="btn btn-sm" disabled={!off || vm!.template || !isSharedStore(vm!.store)} title={off && isSharedStore(vm!.store) ? undefined : t('vmd.haNeeds')} onclick={() => patch({ ha: !vm!.ha })}>{t(vm!.ha ? 'vmd.haOff' : 'vmd.haOn')}</button>
		{/if}
	{/snippet}
	<VmActions {vm} more={can('VM.Allocate') || can('VM.Allocate', vm.id) || can('VM.Config', vm.id) ? more : undefined} onchange={() => { error = null; load(); }} ondeleted={() => goto('/vms')} onerror={(m) => (error = m)} />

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
			<dt class="text-slate-600">MAC</dt><dd class="font-mono">{vm.mac}</dd>
			<dt class="text-slate-600">{t('col.image')}</dt><dd>{vm.image} ({vm.image_format === 'iso' ? 'ISO' : 'qcow2'})</dd>
			<dt class="text-slate-600">vCPU</dt>
			<dd>{#if vm.booted_vcpus != null && vm.booted_vcpus !== vm.vcpus}{vm.booted_vcpus} <span class="text-amber-800">→ {vm.vcpus} {t('vmd.onReboot')}</span>{:else}{vm.vcpus}{/if}</dd>
			<dt class="text-slate-600">RAM</dt>
			<dd>{#if vm.booted_memory_mb != null && vm.booted_memory_mb !== vm.memory_mb}{vm.booted_memory_mb} MiB <span class="text-amber-800">→ {vm.memory_mb} MiB {t('vmd.onReboot')}</span>{:else}{vm.memory_mb} MiB{/if}</dd>
			<dt class="text-slate-600">{t('col.disk')}</dt><dd>{vm.disk_gb} GiB · {vm.store === 'local' ? t('new.localDisk') : vm.store}{vm.ha ? ' · HA' : ''}{#if vm.linked_to} · <a class="underline" href="/vms/{vm.linked_to}">{t('vmd.linkedClone')}</a>{/if}</dd>
			<dt class="text-slate-600">Firmware</dt><dd>{vm.firmware.toUpperCase()}{vm.secure_boot ? ' + Secure Boot' : ''}{vm.tpm ? ' · TPM' : ''} · CPU {vm.cpu}</dd>
			<dt class="text-slate-600">{t('vmd.diskNet')}</dt><dd>{vm.disk_bus === 'sata' ? 'SATA' : 'virtio'} · {NIC_MODELS[vm.nic_model]}</dd>
			<dt class="text-slate-600">{t('vmd.desired')}</dt><dd>{vm.desired_state === 'running' ? t('vmd.wantRunning') : t('vmd.wantStopped')}</dd>
			<dt class="text-slate-600">{t('vmd.uptime')}</dt>
			<dd>{runtime?.started_at != null ? formatUptime(now - runtime.started_at) : '—'}</dd>
			<dt class="text-slate-600">{t('vmd.guestIps')}</dt>
			<dd>
				{#if runtime?.guest_agent}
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
				<div class="flex flex-wrap items-end gap-4">
					<label class="flex items-center gap-2 text-sm">
						<input type="checkbox" bind:checked={settings.autostart} /> {t('vmd.autostart')}
					</label>
					<div>
						<label for="order" class="mb-1 block text-sm">{t('vmd.order')}</label>
						<input id="order" type="number" class="input w-24" min="0" max="9999" bind:value={settings.start_order} disabled={!settings.autostart} aria-describedby="order-help" />
					</div>
				</div>
				<p id="order-help" class="text-xs text-slate-600">{t('vmd.orderHelp')}</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.protection} aria-describedby="prot-help" /> {t('vmd.protection')}
				</label>
				<p id="prot-help" class="-mt-2 text-xs text-slate-600">{t('vmd.protectionHelp')}</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.ha} disabled={!isSharedStore(vm.store) || vm.observed_state !== 'stopped'} aria-describedby="ha-help" /> {t('vmd.ha')}
				</label>
				<p id="ha-help" class="-mt-2 text-xs text-slate-600">{t(isSharedStore(vm.store) ? 'vmd.haHelp' : 'vmd.haLocal')}</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.template} disabled={vm.ha || vm.observed_state !== 'stopped'} aria-describedby="tpl-help" /> {t('vmd.template')}
				</label>
				<p id="tpl-help" class="-mt-2 text-xs text-slate-600">{t('vmd.templateHelp')}</p>
				{#if vm.firmware === 'uefi'}
					<label class="flex items-center gap-2 text-sm">
						<input type="checkbox" bind:checked={settings.secure_boot} disabled={vm.observed_state !== 'stopped'} aria-describedby="sb-help" /> {t('new.secureBoot')}
					</label>
					<p id="sb-help" class="-mt-2 text-xs text-slate-600">{t('new.secureBootHelp')}</p>
				{/if}
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.tpm} disabled={vm.observed_state !== 'stopped'} aria-describedby="tpm-help" /> {t('new.tpm')}
				</label>
				<p id="tpm-help" class="-mt-2 text-xs text-slate-600">{t('new.tpmHelp')}</p>
				<div>
					<label for="cpu" class="mb-1 block text-sm font-medium">{t('new.cpu')}</label>
					<select id="cpu" class="input" bind:value={settings.cpu} disabled={vm.observed_state !== 'stopped'} aria-describedby="cpu-help">
						{#each CPU_MODELS as c (c)}<option value={c}>{c}</option>{/each}
					</select>
					<p id="cpu-help" class="mt-1 text-xs text-slate-600">{t('new.cpuHelp')}</p>
				</div>
				<div class="flex items-center gap-3">
					<button class="btn btn-primary">{t('common.save')}</button>
					{#if savedSettings}<span class="text-sm text-emerald-800" role="status">{t('vmd.saved')}</span>{/if}
				</div>
			</form>
		</section>
	{/if}

	{/if}
	{#if tab === 'hardware'}
	<section class="card mt-4" aria-label={t('bk.resources')}>
		<h2>{t('bk.resources')}</h2>
		{#if vm.observed_state !== 'stopped' && vm.observed_state !== 'running'}
			<p class="text-sm text-slate-600">{t('vmd.resNeedState')}</p>
		{:else if editing}
			{@const live = vm.observed_state === 'running'}
			<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={saveResources}>
				<div>
					<label for="vcpus" class="mb-1 block text-sm">vCPU</label>
					<input id="vcpus" type="number" class="input w-24" min="1" max="64" bind:value={editing.vcpus} required />
				</div>
				<div>
					<label for="mem" class="mb-1 block text-sm">RAM (MiB)</label>
					<input id="mem" type="number" class="input w-32" min="256" max="262144" step="128" bind:value={editing.memory_mb} required />
				</div>
				<div>
					<label for="disk" class="mb-1 block text-sm">{t('vmd.diskGrow')}</label>
					<input id="disk" type="number" class="input w-32" min={vm.disk_gb} max="2048" bind:value={editing.disk_gb} required />
				</div>
				<button class="btn btn-primary">{t('common.save')}</button>
				<button type="button" class="btn" onclick={() => (editing = null)}>{t('common.cancel')}</button>
			</form>
			{#if live}
				<p class="mt-2 text-sm text-slate-600">{t('vmd.hotplug')}</p>
			{/if}
			{#if editing.disk_gb > vm.disk_gb}
				<p class="mt-2 text-sm">{t('vmd.growPartition')}</p>
			{/if}
		{:else}
			<p class="mt-1 text-sm">{vm.vcpus} vCPU · {vm.memory_mb} MiB · {vm.disk_gb} GiB</p>
			<button type="button" class="btn mt-2" onclick={() => (editing = { vcpus: vm!.vcpus, memory_mb: vm!.memory_mb, disk_gb: vm!.disk_gb })}>{t('vmd.editRes')}</button>
		{/if}
	</section>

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

	<div class="mt-4 flex flex-wrap items-center gap-3 text-sm">
		<label class="flex items-center gap-2">{t('vmd.period')}
			<select class="input w-auto" bind:value={period}>
				<option value="hour">{t('period.hour')}</option>
				<option value="day">{t('period.day')}</option>
				<option value="week">{t('period.week')}</option>
				<option value="month">{t('period.month')}</option>
				<option value="year">{t('period.year')}</option>
			</select>
		</label>
		{#if period !== 'hour'}
			<label class="flex items-center gap-2"><input type="checkbox" bind:checked={peaks} /> {t('vmd.peaks')}</label>
			{#if !history.length}<span class="text-slate-600">{t('vmd.noHistory')}</span>{/if}
		{/if}
	</div>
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
	{#if tab === 'hardware'}
	<section class="card mt-4" aria-label={t('vmd.cdDrives')}>
		<h2>{t('vmd.cdDrives')}</h2>
		{#each [0, 1] as slot (slot)}
			<div class="mt-2 flex flex-wrap items-end gap-2">
				<span class="w-24 text-sm">CD {slot}: <strong>{vm.cdroms[slot] ?? t('vmd.empty')}</strong></span>
				<div>
					<label for="cd{slot}" class="sr-only">{t('vmd.isoFor', { slot })}</label>
					<select id="cd{slot}" class="input" bind:value={picked[slot]}>
						<option value="">{t('vmd.chooseIso')}</option>
						{#each isos as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
					</select>
				</div>
				<button type="button" class="btn" disabled={!picked[slot]} onclick={() => setCdrom(slot, picked[slot])}>{t('vmd.mount')}</button>
				<button type="button" class="btn" disabled={!vm.cdroms[slot]} onclick={() => setCdrom(slot, null)}>{t('vmd.eject')}</button>
			</div>
		{/each}
	</section>

	<section class="card mt-4" aria-labelledby="disk-h">
		<h2 id="disk-h">{t('nav.disks')}</h2>
		<div class="overflow-x-auto"><table class="mt-2 w-full text-sm">
			<thead><tr class="text-left text-slate-600"><th>{t('vmd.no')}</th><th>{t('col.size')}</th><th>{t('task.kind')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				<tr><td>0</td><td>{vm.disk_gb} GiB</td><td>{t('vmd.systemDisk')}</td><td></td></tr>
				{#each vm.data_disks as d (d.slot)}
					<tr>
						<td>{d.slot}</td><td>{d.size_gb} GiB</td><td>{t('vmd.dataDisk')}</td>
						<td>
							<button type="button" class="btn" disabled={snapBusy} onclick={() => growDisk(d.slot, d.size_gb)}>{t('action.disk_resize')}</button>
							<button type="button" class="btn" disabled={disksLocked || snapBusy} onclick={() => removeDisk(d.slot)}>{t('users.remove')}</button>
						</td>
					</tr>
				{/each}
			</tbody>
		</table></div>
		<p class="mt-2 text-sm text-slate-600">{t('vmd.dataDiskHelp')}</p>
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={addDisk}>
			<div>
				<label for="disk-gb" class="block text-sm">{t('vmd.sizeGib')}</label>
				<input id="disk-gb" class="input w-28" type="number" min="1" max="2048" required bind:value={diskGb} />
			</div>
			<button class="btn" disabled={disksLocked || snapBusy || vm.data_disks.length >= 3}>{t('action.disk_add')}</button>
			{#if disksLocked}<p class="text-sm text-slate-600">{t('vmd.stopForDisks')}</p>{/if}
		</form>
		{#if moveTargets.length && can('Datastore.Allocate')}
			<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={moveStore}>
				<div>
					<label for="move-store" class="block text-sm">{t('vmd.moveDisks')} ({t('vmd.nowIn', { store: vm.store === 'local' ? t('new.localDisk') : vm.store })})</label>
					<select id="move-store" class="input" bind:value={moveTo} required>
						<option value="" disabled>{t('vmd.chooseStore')}</option>
						{#each moveTargets as s (s)}<option value={s}>{s === 'local' ? t('new.localDisk') : s}</option>{/each}
					</select>
				</div>
				<button class="btn" disabled={alive || snapBusy || !moveTo}>{t('vmd.move')}</button>
				<p class="w-full text-sm text-slate-600">{t(alive ? 'vmd.stopToMove' : 'vmd.moveHelp')}</p>
			</form>
		{/if}
	</section>

	<section class="card mt-4" aria-labelledby="nic-h">
		<h2 id="nic-h">{t('vmd.nics')}</h2>
		{#snippet nicNetwork(slot: number, now: string)}
			<select class="input" aria-label={t('vmd.nicNetwork', { slot })} value={now} disabled={nicsLocked || snapBusy} onchange={(e) => changeNic(slot, now, e.currentTarget)}>
				<option value={now}>{now}</option>
				{#each networks.filter((n) => n.name !== now) as n (n.name)}<option value={n.name}>{n.name}</option>{/each}
			</select>
		{/snippet}
		<div class="overflow-x-auto"><table class="mt-2 w-full text-sm">
			<thead><tr class="text-left text-slate-600"><th>{t('vmd.no')}</th><th>{t('new.network')}</th><th>{t('vmd.model')}</th><th>MAC</th><th>IP</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				<tr><td>0</td><td>{@render nicNetwork(0, vm.network)}</td><td>{NIC_MODELS[vm.nic_model]}</td><td class="font-mono">{vm.mac}</td><td>{formatIp(vm)}</td><td class="text-slate-600">{t('vmd.primary')}</td></tr>
				{#each vm.extra_nics as n (n.slot)}
					<tr>
						<td>{n.slot}</td><td>{@render nicNetwork(n.slot, n.network)}</td><td>{NIC_MODELS[n.model]}</td><td class="font-mono">{n.mac}</td><td>{n.ip ?? t('vmd.byDhcp')}</td>
						<td><button type="button" class="btn" disabled={nicsLocked || snapBusy} onclick={() => removeNic(n.slot)}>{t('users.remove')}</button></td>
					</tr>
				{/each}
			</tbody>
		</table></div>
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={addNic}>
			<div>
				<label for="nic-net" class="block text-sm">{t('new.network')}</label>
				<select id="nic-net" class="input" bind:value={nicNet}>
					{#each networks as n (n.name)}<option value={n.name}>{n.name}</option>{/each}
				</select>
			</div>
			<div>
				<label for="nic-model" class="block text-sm">{t('vmd.model')}</label>
				<select id="nic-model" class="input" bind:value={nicModel}>
					{#each Object.entries(NIC_MODELS) as [v, label] (v)}<option value={v}>{label}</option>{/each}
				</select>
			</div>
			<button class="btn" disabled={nicsLocked || snapBusy || vm.extra_nics.length >= 7}>{t('vmd.addNic')}</button>
			{#if nicsLocked}<p class="text-sm text-slate-600">{t('vmd.stopForNics')}</p>{/if}
		</form>
		{#if network?.kind === 'bridge'}
			{@const fixed = vm.ip_source === 'static'}
			<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={changeIp}>
				<div>
					<label for="nic-ip" class="block text-sm">{t('vmd.fixedIp')}</label>
					<input id="nic-ip" name="ip" class="input font-mono" placeholder="192.168.1.50/24" value={fixed ? `${vm.ip}/${vm.ip_prefix}` : ''} aria-describedby="nic-ip-help" />
				</div>
				<div>
					<label for="nic-gw" class="block text-sm">{t('new.gateway')}</label>
					<input id="nic-gw" name="gateway" class="input font-mono" placeholder="192.168.1.1" value={fixed ? vm.gateway : ''} />
				</div>
				<button class="btn" disabled={nicsLocked || snapBusy}>{t('common.save')}</button>
				<p id="nic-ip-help" class="w-full text-sm text-slate-600">{t('vmd.fixedIpHelp')}</p>
			</form>
		{/if}
		<p class="mt-2 text-sm text-slate-600">{t('vmd.nicsHelp')}</p>
	</section>

	{/if}
	{#if tab === 'instantaneas'}
	<section class="card mt-4" aria-label={t('tab.snapshots')}>
		<h2>{t('tab.snapshots')}</h2>
		<p class="text-sm text-slate-600">
			{t('vmd.snapIntro')}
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
								<td class="py-1 pr-4 whitespace-nowrap">{formatTime(sn.created_at)}{#if sn.vm_running}<span class="text-slate-600"> · {t('vmd.wantRunning')}</span>{/if}</td>
								<td class="py-1 pr-4">{sn.description}</td>
								<td class="py-1 whitespace-nowrap">
									<button type="button" class="btn" disabled={snapBusy || vm.observed_state !== 'stopped'} title={vm.observed_state !== 'stopped' ? t('vmd.stopToRevert') : undefined} onclick={() => revertSnapshot(sn.name)}>{t('vmd.revert')}</button>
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
				<thead><tr class="text-left text-slate-600"><th class="py-1 pr-4 font-normal">{t('bk.date')}</th><th class="py-1 pr-4 font-normal">{t('col.size')}</th><th class="py-1 font-normal">{t('bk.origin')}</th></tr></thead>
				<tbody>
					{#each backups.slice(0, 5) as b (b.id)}
						<tr><td class="py-1 pr-4 whitespace-nowrap">{formatTime(b.created_at)}</td><td class="py-1 pr-4">{formatBytes(b.size_bytes)}</td><td class="py-1">{b.job ?? t('bk.manual')}</td></tr>
					{/each}
				</tbody>
			</table>
		{/if}
		<div class="flex flex-wrap items-center gap-3">
			{#if stores.length > 1}
				<label class="flex items-center gap-2 text-sm">{t('bk.store')}
					<select class="input w-auto" bind:value={backupStore}>
						{#each stores as s (s.name)}<option value={s.name}>{s.name}</option>{/each}
					</select>
				</label>
			{/if}
			<button type="button" class="btn btn-primary" disabled={snapBusy} onclick={backupNow}>{t('vmd.backupNow')}</button>
			<a class="link text-sm" href="/backups">{backups.length > 1 ? t('vmd.seeN', { n: backups.length }) : backups.length ? t('vmd.seeOne') : t('vmd.schedule')}</a>
		</div>
	</section>

	{/if}
	</fieldset>
	{#if tab === 'opciones'}
	{#if can('Datastore.Allocate')}
	<section class="card mt-4" aria-label={t('vmd.saveImage')}>
		<h2>{t('vmd.saveImage')}</h2>
		{#if vm.observed_state === 'stopped'}
			<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={saveImage}>
				<div>
					<label for="tpl" class="mb-1 block text-sm">{t('img.imageName')}</label>
					<input id="tpl" class="input" bind:value={tplName} required />
				</div>
				<button class="btn btn-primary" disabled={!tplName}>{t('common.save')}</button>
			</form>
		{:else}
			<p class="text-sm text-slate-600">{t('vmd.stopToSave')}</p>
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
			<p class="mt-2 text-sm text-slate-600">{t('vmd.cloneHelp')}</p>
			{#if vm.template}<p id="linked-help" class="mt-2 text-sm text-slate-600">{t('vmd.cloneLinkedHelp')}</p>{/if}
			{#if alive}<p class="mt-2 text-sm text-slate-600">{t('vmd.cloneLiveHelp')}</p>{/if}
			{#if hibernated}<p class="mt-2 text-sm text-slate-600">{t('vmd.cloneHibernatedHelp')}</p>{/if}
		{/if}
	</section>
	{/if}

	{/if}
	{#if tab === 'migrar'}
	{#if nodes.length > 1 && can('VM.Allocate', vm.id)}
		<section class="card mt-4" aria-label={t('tab.migrate')}>
			<h2>{t('vmd.migrateTitle')}</h2>
			{#if vm.observed_state === 'stopped' || (vm.observed_state === 'running' && isSharedStore(vm.store))}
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
					{t(vm.observed_state === 'running' ? 'vmd.liveMigrateHelp' : 'vmd.migrateHelp')}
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
			<button type="button" class="btn" aria-pressed={console_ === 'serial'} disabled={!alive || !!readOnly} onclick={() => (console_ = console_ === 'serial' ? null : 'serial')}>{t('vmd.serial')}</button>
			<button type="button" class="btn" aria-pressed={console_ === 'vnc'} disabled={!alive || !!readOnly} onclick={() => (console_ = console_ === 'vnc' ? null : 'vnc')}>{t('vmd.vnc')}</button>
			{#if alive && !readOnly && console_}<a class="btn" href="/console/{vm.id}{console_ === 'serial' ? '?kind=serial' : ''}" target="_blank" onclick={() => setTimeout(() => (console_ = null))}>{t('con.window')} ↗</a>{/if}
		</div>
		{#if !alive}<p class="mt-2 text-sm text-slate-600">{t('vmd.consoleNeedsRun')}</p>{/if}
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
	<section class="card mt-4" aria-label={t('tab.history')}>
		<h2>{t('tab.history')}</h2>
		{#if events.length}
			<div class="mt-2 overflow-x-auto">
				<table class="w-full text-left text-sm">
					<thead class="text-slate-600">
						<tr><th class="py-1 pr-4 font-normal">{t('bk.when')}</th><th class="py-1 pr-4 font-normal">{t('vmd.action')}</th><th class="py-1 pr-4 font-normal">{t('vmd.who')}</th><th class="py-1 font-normal">{t('vmd.result')}</th></tr>
					</thead>
					<tbody>
						{#each events as e, i (i)}
							<tr class="border-t border-slate-100">
								<td class="py-1 pr-4 whitespace-nowrap">{formatTime(e.at)}</td>
								<td class="py-1 pr-4">{actionLabel(e.action)}</td>
								<td class="py-1 pr-4">{e.user ?? 'Nidal'}</td>
								<td class="py-1">{#if e.error}<span class="text-red-800">{e.error}</span>{:else}{t('vmd.ok')}{/if}</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		{:else}
			<p class="mt-2 text-sm text-slate-600">{t('vmd.noEvents')}</p>
		{/if}
	</section>
	{/if}
		</div>
	</div>
{:else if notFound}
	<p>{t('vmd.notFound')}</p>
{/if}
