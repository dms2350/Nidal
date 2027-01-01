<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import { api, ApiError, errorText, type DiskOptions, type Instance, type NetworkView, type SharedFolder } from '#lib/api/client.ts';
	import { buildConfig, configForm } from '#lib/container.ts';
	import { toGb, toMb } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import Actions from './Actions.svelte';
	import ContainerFields from '#lib/components/ContainerFields.svelte';

	/** Recursos, red y opciones de un contenedor. */
	let { vm, networks, moveTargets, noSwap, onchange, onerror }: { vm: Instance; networks: NetworkView[]; /** Su nodo no tiene intercambio. */ noSwap: boolean; /** Almacenes a los que se pueden llevar los discos. */ moveTargets: string[]; onchange: () => Promise<void>; onerror: (message: string | null) => void } = $props();

	let off = $derived(vm.observed_state === 'stopped');
	// Copia para editar: no la pisa la recarga de cada 5 s.
	const fresh = () => ({
		vcpus: vm.vcpus,
		memoryGb: toGb(vm.memory_mb),
		diskGb: vm.disk_gb,
		cpuLimit: vm.cpu_limit ?? null,
		config: configForm(vm.container!),
		network: vm.network,
		ip: vm.ip_source === 'static' ? `${vm.ip}/${vm.ip_prefix}` : '',
		gateway: vm.ip_source === 'static' ? (vm.gateway ?? '') : '',
		connected: !vm.nic_link_down,
		rate: vm.nic_rate_mbit ?? null
	});
	let f = $state(untrack(fresh));
	let fields = $state<Record<string, string>>({});
	let busy = $state(false);
	let saved = $state<'res' | 'net' | null>(null);
	let bridged = $derived(networks.find((n) => n.name === f.network)?.kind === 'bridge');

	async function save(e: SubmitEvent, what: 'res' | 'net') {
		e.preventDefault();
		busy = true;
		saved = null;
		fields = {};
		onerror(null);
		const base = `/api/instances/${vm.id}`;
		try {
			if (what === 'res')
				await api('PATCH', base, {
					vcpus: f.vcpus,
					memory_mb: toMb(f.memoryGb),
					disk_gb: f.diskGb,
					// Sin cambios no se manda: en marcha volvería a aplicarlo.
					cpu_limit: f.cpuLimit === (vm.cpu_limit ?? null) ? undefined : (f.cpuLimit ?? 0),
					container: { ...vm.container, swap_mb: toMb(f.config.swapGb) }
				});
			else {
				await api('PATCH', `${base}/nics/0`, {
					network: f.network,
					ip: (bridged && f.ip.trim()) || null,
					gateway: (bridged && f.gateway.trim()) || null,
					link_down: !f.connected,
					rate_mbit: f.rate ?? 0
				});
				await api('PATCH', base, { container: { ...buildConfig(f.config), swap_mb: vm.container!.swap_mb } });
			}
			saved = what;
			await onchange();
		} catch (err) {
			if (err instanceof ApiError) fields = Object.fromEntries(err.fields.map((x) => [x.field, x.message]));
			onerror(errorText(err));
		} finally {
			busy = false;
		}
	}

	let folders = $state.raw<SharedFolder[]>([]);
	onMount(() => {
		if (can('Sys.Modify') && can('Sys.Audit')) api<SharedFolder[]>('GET', `/api/nodes/${vm.node}/folders`).then((x) => (folders = x), () => {});
	});
	let disk = $state({ size: 8, mount: '', readOnly: false });
	let folder = $state({ name: '', readOnly: false });
	let store = $state('');
	let free = $derived(folders.filter((x) => !vm.folders.some((o) => o.name === x.name)));

	/** Lo que se hace en la lista de discos y carpetas. */
	async function act(run: () => Promise<unknown>) {
		busy = true;
		saved = null;
		onerror(null);
		try {
			await run();
			await onchange();
			f.diskGb = vm.disk_gb;
		} catch (err) {
			onerror(errorText(err));
		} finally {
			busy = false;
		}
	}
	const url = () => `/api/instances/${vm.id}`;
	/** El servidor las da siempre enteras. */
	const setDisk = (slot: number, options: Partial<DiskOptions>) => act(() => api('PATCH', `${url()}/disks/${slot}`, { options }));
	const grow = (slot: number, size_gb: number) => act(() => api('PATCH', `${url()}/disks/${slot}`, { size_gb }));
	const addDisk = (e: SubmitEvent) => {
		e.preventDefault();
		act(async () => {
			await api('POST', `${url()}/disks`, { size_gb: disk.size, mount: disk.mount.trim(), read_only: disk.readOnly });
			disk = { size: 8, mount: '', readOnly: false };
		});
	};
	const setFolders = (list: { name: string; read_only?: boolean }[]) => act(() => api('PATCH', url(), { folders: list }));
	const addFolder = (e: SubmitEvent) => {
		e.preventDefault();
		setFolders([...vm.folders, { name: folder.name, read_only: folder.readOnly }]).then(() => (folder = { name: '', readOnly: false }));
	};
	const move = (e: SubmitEvent) => {
		e.preventDefault();
		act(async () => {
			const task = await api<{ task_id: string }>('POST', `${url()}/move-store`, { store });
			await goto(`/tasks/${task.task_id}`);
		});
	};
</script>

<section class="card mt-4" aria-labelledby="res-h">
	<h2 id="res-h">{t('bk.resources')}</h2>
	<form class="mt-2 grid gap-3" onsubmit={(e) => save(e, 'res')}>
		<div class="grid max-w-xl grid-cols-2 gap-3 text-sm sm:grid-cols-3">
			<label>CPU<input type="number" class="input mt-1" min="1" max="64" required bind:value={f.vcpus} /></label>
			<label>RAM (GB)<input type="number" class="input mt-1" min="0.0625" max="256" step="any" required bind:value={f.memoryGb} /></label>
			<label>{t('ct.swap')}<input type="number" class="input mt-1" min="0" max="256" step="any" required bind:value={f.config.swapGb} /></label>
			<label>{t('new.diskGib')}<input type="number" class="input mt-1" min={vm.disk_gb} max="2048" required disabled={!off} title={off ? undefined : t('ct.diskOff')} bind:value={f.diskGb} /></label>
			<label>{t('hw.cpuLimit')} (%)<input type="number" class="input mt-1" min="10" max="6400" placeholder={t('hw.noLimit')} bind:value={f.cpuLimit} /></label>
		</div>
		{#if noSwap && f.config.swapGb > 0}<p class="text-sm text-amber-800" role="status">{t('ct.noSwap')}</p>{/if}
		<p class="text-sm text-slate-600">{t('ct.liveHelp')}</p>
		<div class="flex items-center gap-3">
			<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
			{#if saved === 'res'}<span class="text-sm text-emerald-800" role="status">{t('common.ok')}</span>{/if}
		</div>
	</form>
</section>

<section class="card mt-4" aria-labelledby="disks-h">
	<h2 id="disks-h">{t('ct.disks')}</h2>
	{#if !off}<p class="text-sm text-slate-600">{t('ct.disksOff')}</p>{/if}
	<ul class="mt-2 divide-y divide-slate-100 text-sm">
		<li class="py-2"><span class="font-medium">{t('ct.rootDisk')}</span> · {vm.disk_gb} GB · <code>/</code> · {vm.store === 'local' ? t('new.localDisk') : vm.store}</li>
		{#each vm.data_disks as d (d.slot)}
			<li class="flex flex-wrap items-center gap-x-4 gap-y-1 py-2">
				<span class="mr-auto"><span class="font-medium">{t('ct.disk', { slot: d.slot })}</span></span>
				<label class="flex items-center gap-2">{t('ct.mountShort')} <input class="input w-44 font-mono" value={d.options?.mount} disabled={busy || !off} onchange={(e) => setDisk(d.slot, { ...d.options, mount: e.currentTarget.value.trim() })} /></label>
				<label class="flex items-center gap-2">GB <input type="number" class="input w-20" min={d.size_gb} max="2048" value={d.size_gb} disabled={busy || !off} onchange={(e) => grow(d.slot, e.currentTarget.valueAsNumber)} /></label>
				<label class="flex items-center gap-2"><input type="checkbox" checked={d.options?.backup} disabled={busy} onchange={(e) => setDisk(d.slot, { ...d.options, backup: e.currentTarget.checked })} /> {t('ct.inBackups')}</label>
				<label class="flex items-center gap-2"><input type="checkbox" checked={d.options?.read_only} disabled={busy || !off} onchange={(e) => setDisk(d.slot, { ...d.options, read_only: e.currentTarget.checked })} /> {t('ct.readOnly')}</label>
				<Actions of={t('ct.disk', { slot: d.slot })} items={[{ icon: 'trash', label: t('users.remove'), name: `${t('users.remove')}: ${t('ct.disk', { slot: d.slot })}`, hint: off ? undefined : t('ct.disksOff'), danger: true, disabled: busy || !off, run: () => confirm(t('ct.confirmRemoveDisk', { slot: d.slot, name: vm.name })) && act(() => api('DELETE', `${url()}/disks/${d.slot}`)) }]} />
			</li>
		{/each}
		{#each vm.folders as x (x.name)}
			<li class="flex flex-wrap items-center gap-x-4 gap-y-1 py-2">
				<span class="mr-auto">{t('ct.folderAt', { name: x.name })}{x.read_only ? ` · ${t('hw.readOnly')}` : ''}</span>
				<Actions of={x.name} items={[{ icon: 'close', label: t('users.remove'), name: `${t('users.remove')}: ${x.name}`, hint: off ? undefined : t('ct.disksOff'), disabled: busy || !off, run: () => setFolders(vm.folders.filter((o) => o.name !== x.name)) }]} />
			</li>
		{/each}
	</ul>
	{#if vm.data_disks.length < 3}
		<form class="mt-2 flex flex-wrap items-end gap-3 text-sm" onsubmit={addDisk}>
			<label>{t('new.diskGib')}<input type="number" class="input mt-1 w-24" min="1" max="2048" required bind:value={disk.size} /></label>
			<label>{t('ct.mount')}<input class="input mt-1 font-mono" required placeholder="/srv/datos" bind:value={disk.mount} aria-describedby="mount-help" /></label>
			<label class="flex items-center gap-2 py-2"><input type="checkbox" bind:checked={disk.readOnly} /> {t('ct.readOnly')}</label>
			<button class="btn" disabled={busy || !off}>{t('ct.addDisk')}</button>
			<p id="mount-help" class="w-full text-xs text-slate-600">{t('ct.mountHelp')}</p>
		</form>
	{/if}
	{#if free.length}
		<form class="mt-3 flex flex-wrap items-end gap-3 text-sm" onsubmit={addFolder}>
			<label>{t('hw.folder')}<select class="input mt-1" required bind:value={folder.name}><option value="" disabled>{t('hw.chooseFolder')}</option>{#each free as x (x.name)}<option value={x.name}>{x.name} · {x.path}</option>{/each}</select></label>
			<label class="flex items-center gap-2 py-2"><input type="checkbox" bind:checked={folder.readOnly} /> {t('ct.readOnly')}</label>
			<button class="btn" disabled={busy || !off || vm.folders.length >= 4}>{t('ct.addFolder')}</button>
			<p class="w-full text-xs text-slate-600">{t('ct.folderHelp')}</p>
		</form>
	{/if}
	{#if moveTargets.length && can('Datastore.Allocate')}
		<form class="mt-3 flex flex-wrap items-end gap-3 text-sm" onsubmit={move}>
			<label>{t('vmd.moveDisks')}<select class="input mt-1" required bind:value={store}><option value="" disabled>{t('vmd.chooseStore')}</option>{#each moveTargets as x (x)}<option value={x}>{x === 'local' ? t('new.localDisk') : x}</option>{/each}</select></label>
			<button class="btn" disabled={busy || !off}>{t('vmd.move')}</button>
		</form>
	{/if}
</section>

<section class="card mt-4" aria-labelledby="net-h">
	<h2 id="net-h">{t('new.network')}</h2>
	<form class="mt-2 grid max-w-xl gap-3" onsubmit={(e) => save(e, 'net')}>
		<div class="grid gap-3 text-sm sm:grid-cols-2">
			<label>{t('new.network')}<select class="input mt-1" bind:value={f.network}>{#each networks as n (n.name)}<option value={n.name}>{n.name}</option>{/each}</select></label>
			<label>{t('hw.rate')}<input type="number" class="input mt-1" min="1" max="100000" placeholder={t('hw.noLimit')} bind:value={f.rate} /></label>
			{#if bridged}
				<label>{t('ct.ip')}<input class="input mt-1 font-mono" placeholder={t('ct.dhcp')} bind:value={f.ip} aria-invalid={!!fields.ip} /></label>
				<label>{t('new.gateway')}<input class="input mt-1 font-mono" placeholder="192.168.1.1" bind:value={f.gateway} aria-invalid={!!fields.gateway} /></label>
			{/if}
		</div>
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={f.connected} /> {t('hw.connected')}</label>
		<ContainerFields bind:config={f.config} problem={(x) => fields[x]} />
		<p class="text-sm text-slate-600">{t('ct.restartHelp')}</p>
		<div class="flex items-center gap-3">
			<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
			{#if saved === 'net'}<span class="text-sm text-emerald-800" role="status">{t('common.ok')}</span>{/if}
		</div>
	</form>
</section>
