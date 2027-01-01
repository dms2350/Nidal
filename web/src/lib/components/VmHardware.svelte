<script lang="ts" module>
	/** Lo que se edita o se añade en la ventana. */
	type Target = { kind: 'vcpus' | 'memory' | 'cpu' | 'secure_boot' | 'tpm' | 'cpu_limit' | 'display' | 'balloon' | 'add-disk' | 'add-nic' | 'add-usb' | 'add-folder' | 'move' } | { kind: 'cd' | 'disk' | 'give' | 'nic'; slot: number };
</script>

<script lang="ts">
	import { untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import Actions from './Actions.svelte';
	import { api, errorText, type ImageView, type DiskOptions, type Instance, type NetworkView, type NicModel, type SharedFolder, type UsbDevice } from '#lib/api/client.ts';
	import { CPU_MODELS, NIC_MODELS, formatIp, formatRam, toGb, toMb, vmLabel } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let {
		vm,
		isos,
		networks,
		moveTargets,
		onchange,
		onerror
	}: {
		vm: Instance;
		isos: ImageView[];
		networks: NetworkView[];
		/** Almacenes a los que se pueden llevar los discos. */
		moveTargets: string[];
		onchange: () => Promise<void>;
		onerror: (message: string | null) => void;
	} = $props();

	let dialog = $state<HTMLDialogElement>();
	let target = $state<Target | null>(null);
	let busy = $state(false);
	/** Dentro de la ventana: fuera, ella lo taparía. */
	let error = $state<string | null>(null);
	let number = $state(0);
	let choice = $state('');
	let on = $state(false);
	let model = $state<NicModel>('virtio');
	let ip = $state('');
	let gateway = $state('');
	let connected = $state(true);
	const PLAIN: DiskOptions = { cache: 'writeback', discard: true, ssd: false, backup: true, read_mbps: null, write_mbps: null, read_iops: null, write_iops: null, mount: null, read_only: false };
	let disk = $state<DiskOptions>({ ...PLAIN });
	/** Mbit/s en una tarjeta, % de un núcleo en la CPU; vacío, sin límite. */
	let rate = $state<number | null>(null);
	let mac = $state('');
	/** VMs a las que se puede pasar un disco: las del mismo nodo y almacén. */
	let peers = $state<Instance[]>([]);

	/** Los del nodo; vacío si no se pueden ver. */
	let usb = $state<UsbDevice[]>([]);
	let folders = $state<SharedFolder[]>([]);

	const base = $derived(`/api/instances/${vm.id}`);
	let st = $derived(vm.observed_state);
	let off = $derived(st === 'stopped');
	// Por qué no se puede cambiar ahora cada cosa; sin texto, se puede.
	let noResources = $derived(off || st === 'running' ? undefined : t('vmd.resNeedState'));
	let noFixed = $derived(off ? undefined : t('hw.needsOff'));
	let noCd = $derived(st === 'hibernated' ? t('hw.hibernated') : undefined);
	/** Encendida, solo se conectan y quitan discos virtio. */
	let noDisks = $derived(off || (st === 'running' && vm.disk_bus === 'virtio') ? undefined : t('vmd.stopForDisks'));
	let noGive = $derived(!off ? t('hw.needsOff') : vm.linked_to ? t('hw.giveLinked') : undefined);
	let noNics = $derived(off || st === 'running' ? undefined : t('vmd.stopForNics'));
	let store = $derived(vm.store === 'local' ? t('new.localDisk') : vm.store);
	/** La red elegida es un puente: ahí la IP fija se pone a mano. */
	let bridged = $derived(networks.find((n) => n.name === choice)?.kind === 'bridge');

	/** Un USB se busca por lo que es o por dónde está enchufado; el nombre solo se sabe si está. */
	function usbLabel(ref: string): string {
		const d = usb.find((d) => d.port === ref || d.id === ref);
		const where = ref.includes(':') ? ref : t('hw.usbPort', { port: ref });
		return d ? `${where} · ${d.name || d.id}` : where;
	}
	async function loadUsb() {
		if (can('Sys.Audit')) usb = await api<UsbDevice[]>('GET', `/api/nodes/${vm.node}/usb`);
	}
	// Sin la lista solo faltan los nombres.
	$effect(() => {
		if (vm.usb.length) untrack(() => loadUsb().catch(() => {}));
	});

	const nics = $derived([
		{ slot: 0, network: vm.network, model: vm.nic_model, mac: vm.mac, ip: formatIp(vm), link_down: vm.nic_link_down, rate_mbit: vm.nic_rate_mbit },
		...vm.extra_nics.map((n) => ({ ...n, ip: n.ip ?? t('vmd.byDhcp') }))
	]);
	const disks = $derived([{ slot: 0, size_gb: vm.disk_gb, options: vm.disk_options }, ...vm.data_disks].map((d) => ({ ...d, options: { ...PLAIN, ...d.options } })));

	const LIMITS = ['read_mbps', 'write_mbps', 'read_iops', 'write_iops'] as const;
	/** Lo que un disco tiene distinto de lo normal, para su fila. */
	function diskNotes(o: DiskOptions): string {
		return [
			o.cache !== 'writeback' && `${t('hw.cache')}: ${t(`hw.cache.${o.cache}`)}`,
			!o.discard && t('hw.noDiscard'),
			o.ssd && 'SSD',
			LIMITS.some((k) => o[k]) && t('hw.limited'),
			!o.backup && t('hw.noBackup')
		]
			.filter(Boolean)
			.map((s) => ` · ${s}`)
			.join('');
	}

	function open(x: Target) {
		target = x;
		error = null;
		choice = ip = gateway = '';
		if (x.kind === 'vcpus') number = vm.vcpus;
		if (x.kind === 'memory') number = toGb(vm.memory_mb);
		if (x.kind === 'cpu') choice = vm.cpu;
		if (x.kind === 'secure_boot') on = vm.secure_boot;
		if (x.kind === 'tpm') on = vm.tpm;
		if (x.kind === 'balloon') on = vm.balloon;
		if (x.kind === 'display') choice = vm.display;
		if (x.kind === 'cpu_limit') rate = vm.cpu_limit ?? null;
		if (x.kind === 'cd') choice = vm.cdroms[x.slot] ?? '';
		if (x.kind === 'disk') {
			const d = disks.find((d) => d.slot === x.slot)!;
			number = d.size_gb;
			disk = { ...d.options };
		}
		if (x.kind === 'nic') {
			const nic = nics.find((n) => n.slot === x.slot)!;
			choice = nic.network;
			connected = !nic.link_down;
			rate = nic.rate_mbit ?? null;
			mac = nic.mac;
			if (x.slot === 0 && vm.ip_source === 'static') {
				ip = `${vm.ip}/${vm.ip_prefix}`;
				gateway = vm.gateway ?? '';
			}
		}
		if (x.kind === 'give') {
			peers = [];
			api<Instance[]>('GET', '/api/instances').then(
				(all) => (peers = all.filter((v) => v.id !== vm.id && v.node === vm.node && v.store === vm.store)),
				(e) => (error = errorText(e))
			);
		}
		if (x.kind === 'add-usb') {
			on = false;
			loadUsb().catch((e) => (error = errorText(e)));
		}
		if (x.kind === 'add-folder') {
			on = false;
			api<SharedFolder[]>('GET', `/api/nodes/${vm.node}/folders`).then(
				(all) => (folders = all),
				(e) => (error = errorText(e))
			);
		}
		if (x.kind === 'add-disk') number = 10;
		if (x.kind === 'add-nic') {
			choice = 'default';
			model = 'virtio';
		}
		dialog?.showModal();
	}

	/** El tamaño del disco del sistema es de la VM; el de los demás, del disco. */
	async function saveDisk(slot: number) {
		const grown = number !== disks.find((d) => d.slot === slot)!.size_gb;
		if (grown && slot === 0) await api('PATCH', base, { disk_gb: number });
		await api('PATCH', `${base}/disks/${slot}`, { size_gb: grown && slot ? number : null, options: disk });
	}

	function request(x: Target): Promise<unknown> {
		switch (x.kind) {
			case 'vcpus':
				return api('PATCH', base, { vcpus: number });
			case 'memory':
				return api('PATCH', base, { memory_mb: toMb(number) });
			case 'cpu':
				return api('PATCH', base, { cpu: choice });
			case 'secure_boot':
			case 'tpm':
			case 'balloon':
				return api('PATCH', base, { [x.kind]: on });
			case 'display':
				return api('PATCH', base, { display: choice });
			case 'cpu_limit':
				return api('PATCH', base, { cpu_limit: rate ?? 0 });
			case 'cd':
				return api('PUT', `${base}/cdroms/${x.slot}`, { iso: choice || null });
			case 'disk':
				return saveDisk(x.slot);
			case 'nic': {
				const fixed = x.slot === 0 && bridged;
				return api('PATCH', `${base}/nics/${x.slot}`, {
					network: choice,
					ip: (fixed && ip.trim()) || null,
					gateway: (fixed && gateway.trim()) || null,
					link_down: !connected,
					rate_mbit: rate ?? 0,
					mac: off ? mac : null
				});
			}
			case 'give':
				return api('POST', `${base}/disks/${x.slot}/give`, { to: choice });
			case 'add-disk':
				return api('POST', `${base}/disks`, { size_gb: number });
			case 'add-nic':
				return api('POST', `${base}/nics`, { network: choice, model });
			case 'add-usb': {
				const d = usb.find((d) => d.port === choice)!;
				return api('PATCH', base, { usb: [...vm.usb, on ? d.port : d.id] });
			}
			case 'add-folder':
				return api('PATCH', base, { folders: [...vm.folders, { name: choice, read_only: on }] });
			case 'move':
				return api<{ task_id: string }>('POST', `${base}/move-store`, { store: choice }).then((r) => goto(`/tasks/${r.task_id}`));
		}
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = null;
		onerror(null);
		try {
			await request(target!);
			dialog?.close();
			await onchange();
		} catch (err) {
			error = errorText(err);
		} finally {
			busy = false;
		}
	}

	/** Lo que se hace desde la fila, sin ventana. */
	async function act(run: () => Promise<unknown>) {
		busy = true;
		onerror(null);
		try {
			await run();
			await onchange();
		} catch (err) {
			onerror(errorText(err));
		} finally {
			busy = false;
		}
	}

	function title(x: Target): string {
		switch (x.kind) {
			case 'vcpus':
				return 'vCPU';
			case 'memory':
				return t('dash.memory');
			case 'cpu':
				return t('new.cpu');
			case 'secure_boot':
				return t('new.secureBoot');
			case 'tpm':
				return t('new.tpm');
			case 'cpu_limit':
				return t('hw.cpuLimit');
			case 'display':
				return t('hw.display');
			case 'balloon':
				return t('hw.balloon');
			case 'cd':
				return `CD ${x.slot}`;
			case 'disk':
				return t('hw.disk', { slot: x.slot });
			case 'give':
				return t('hw.giveTitle', { slot: x.slot });
			case 'nic':
				return t('hw.nic', { slot: x.slot });
			case 'add-disk':
				return t('action.disk_add');
			case 'add-nic':
				return t('vmd.addNic');
			case 'add-usb':
				return t('hw.addUsb');
			case 'add-folder':
				return t('hw.addFolder');
			case 'move':
				return t('vmd.moveDisks');
		}
	}
	/** Los USB y las carpetas son del nodo. */
	const host = $derived(can('Sys.Modify') && can('Sys.Audit'));
</script>

{#snippet row(x: Target, value: string, locked?: string, pending?: { value: string; undo: () => Promise<unknown> } | null, remove?: { locked?: string; ask: string; run: () => Promise<unknown> }, give?: number)}
	<tr class="border-t border-slate-100">
		<th scope="row" class="py-2 pr-4 text-left font-medium whitespace-nowrap">{title(x)}</th>
		<td class="w-full py-2 pr-4">
			{value}
			{#if pending}
				<span class="text-amber-800">→ {pending.value} {t('vmd.onReboot')}</span>
				<span class="inline-block align-middle"><Actions of={title(x)} items={[{ icon: 'undo', label: t('hw.undo'), disabled: busy || !!noResources, run: () => act(pending.undo) }]} /></span>
			{/if}
		</td>
		<td class="py-0.5 whitespace-nowrap">
			<Actions
				of={title(x)}
				items={[
					{ icon: 'edit', label: t('common.edit'), name: `${t('common.edit')}: ${title(x)}`, hint: locked, disabled: busy || !!locked, run: () => open(x) },
					!!give && { icon: 'send', label: t('hw.give'), name: t('hw.giveTitle', { slot: give }), hint: noGive, disabled: busy || !!noGive, run: () => open({ kind: 'give', slot: give }) },
					remove && { icon: 'trash', label: t('users.remove'), name: `${t('users.remove')}: ${title(x)}`, hint: remove.locked, danger: true, disabled: busy || !!remove.locked, run: () => confirm(remove.ask) && act(remove.run) }
				]}
			/>
		</td>
	</tr>
{/snippet}

<section class="card mt-4" aria-labelledby="hw-h">
	<div class="flex flex-wrap items-center gap-2">
		<h2 id="hw-h" class="mr-auto">{t('tab.hardware')}</h2>
		<Actions
			button={t('hw.add')}
			items={[
				{ icon: 'disk', label: t('action.disk_add'), hint: noDisks, disabled: busy || !!noDisks || vm.data_disks.length >= 3, run: () => open({ kind: 'add-disk' }) },
				{ icon: 'net', label: t('vmd.addNic'), hint: noNics, disabled: busy || !!noNics || vm.extra_nics.length >= 7, run: () => open({ kind: 'add-nic' }) },
				host && { icon: 'usb', label: t('hw.addUsb'), hint: vm.ha ? t('hw.usbNoHa') : noResources, disabled: busy || vm.ha || !!noResources || vm.usb.length >= 3, run: () => open({ kind: 'add-usb' }) },
				host && { icon: 'folder', label: t('hw.addFolder'), hint: vm.ha ? t('hw.folderNoHa') : noFixed, disabled: busy || vm.ha || !!noFixed || vm.folders.length >= 4, run: () => open({ kind: 'add-folder' }) }
			]}
		/>
		<Actions items={[!!moveTargets.length && can('Datastore.Allocate') && { icon: 'move', label: t('vmd.moveDisks'), hint: off ? undefined : t('vmd.stopToMove'), disabled: busy || !off, run: () => open({ kind: 'move' }) }]} />
	</div>
	{#if st === 'hibernated'}<p class="mt-2 text-sm text-slate-600">{t('hw.hibernated')}</p>{/if}
	<div class="mt-2 overflow-x-auto">
		<table class="w-full text-sm">
			<tbody>
				{@render row({ kind: 'vcpus' }, String(vm.booted_vcpus ?? vm.vcpus), noResources, vm.booted_vcpus != null && vm.booted_vcpus !== vm.vcpus ? { value: String(vm.vcpus), undo: () => api('PATCH', base, { vcpus: vm.booted_vcpus }) } : null)}
				{@render row({ kind: 'memory' }, formatRam(vm.booted_memory_mb ?? vm.memory_mb), noResources, vm.booted_memory_mb != null && vm.booted_memory_mb !== vm.memory_mb ? { value: formatRam(vm.memory_mb), undo: () => api('PATCH', base, { memory_mb: vm.booted_memory_mb }) } : null)}
				{@render row({ kind: 'cpu' }, vm.cpu, noFixed)}
				{@render row({ kind: 'cpu_limit' }, vm.cpu_limit ? t('hw.cpuLimitValue', { percent: vm.cpu_limit }) : t('hw.noLimit'), noResources)}
				{@render row({ kind: 'balloon' }, t(vm.balloon ? 'common.yes' : 'common.no'), noFixed)}
				{@render row({ kind: 'display' }, t(`hw.display.${vm.display}`), noFixed)}
				<tr class="border-t border-slate-100"><th scope="row" class="py-2 pr-4 text-left font-medium">Firmware</th><td class="py-2">{vm.firmware.toUpperCase()}</td><td></td></tr>
				{#if vm.firmware === 'uefi'}{@render row({ kind: 'secure_boot' }, t(vm.secure_boot ? 'common.yes' : 'common.no'), noFixed)}{/if}
				{@render row({ kind: 'tpm' }, t(vm.tpm ? 'common.yes' : 'common.no'), noFixed)}
				{#each vm.cdroms as iso, slot (slot)}
					{@render row({ kind: 'cd', slot }, iso ?? t('vmd.empty'), noCd)}
				{/each}
				{#each disks as d (d.slot)}
					{@render row({ kind: 'disk', slot: d.slot }, `${d.size_gb} GB · ${t(d.slot ? 'vmd.dataDisk' : 'vmd.systemDisk')} · ${vm.disk_bus} · ${store}${diskNotes(d.options)}`, noResources, null, d.slot ? { locked: noDisks, ask: t('vmd.confirmRemoveDisk', { slot: d.slot, vm: vm.name }), run: () => api('DELETE', `${base}/disks/${d.slot}`) } : undefined, d.slot)}
				{/each}
				{#each nics as n (n.slot)}
					{@render row({ kind: 'nic', slot: n.slot }, `${n.network} · ${NIC_MODELS[n.model]} · ${n.mac} · ${n.ip}${n.rate_mbit ? ` · ${n.rate_mbit} Mbit/s` : ''}${n.link_down ? ` · ${t('hw.unplugged')}` : ''}`, noNics, null, n.slot ? { locked: noNics, ask: t('vmd.confirmRemoveNic', { slot: n.slot, vm: vm.name }), run: () => api('DELETE', `${base}/nics/${n.slot}`) } : undefined)}
				{/each}
				{#each vm.usb as ref (ref)}
					<tr class="border-t border-slate-100">
						<th scope="row" class="py-2 pr-4 text-left font-medium">USB</th>
						<td class="w-full py-2 pr-4">{usbLabel(ref)}</td>
						<td class="py-0.5 whitespace-nowrap">
							<Actions of={`USB ${ref}`} items={[{ icon: 'close', label: t('users.remove'), name: `${t('users.remove')}: USB ${ref}`, hint: noResources, disabled: busy || !!noResources, run: () => confirm(t('hw.confirmRemoveUsb', { device: usbLabel(ref), vm: vm.name })) && act(() => api('PATCH', base, { usb: vm.usb.filter((d) => d !== ref) })) }]} />
						</td>
					</tr>
				{/each}
				{#each vm.folders as f (f.name)}
					<tr class="border-t border-slate-100">
						<th scope="row" class="py-2 pr-4 text-left font-medium">{t('hw.folder')}</th>
						<td class="w-full py-2 pr-4">{f.name}{f.read_only ? ` · ${t('hw.readOnly')}` : ''}</td>
						<td class="py-0.5 whitespace-nowrap">
							<Actions of={`${t('hw.folder')} ${f.name}`} items={[{ icon: 'close', label: t('users.remove'), name: `${t('users.remove')}: ${t('hw.folder')} ${f.name}`, hint: noFixed, disabled: busy || !!noFixed, run: () => confirm(t('hw.confirmRemoveFolder', { name: f.name, vm: vm.name })) && act(() => api('PATCH', base, { folders: vm.folders.filter((o) => o.name !== f.name) })) }]} />
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
</section>

<dialog bind:this={dialog} class="m-auto w-full max-w-md rounded-lg bg-white p-4 text-inherit backdrop:bg-black/40" aria-labelledby="hw-edit" onclose={() => (target = null)}>
	{#if target}
		{@const kind = target.kind}
		<form class="grid gap-3 text-sm" onsubmit={save}>
			<h2 id="hw-edit">{title(target)}</h2>
			{#if error}<p class="text-red-800" role="alert">{error}</p>{/if}
			{#if kind === 'vcpus'}
				<label>vCPU<input type="number" class="input mt-1" min="1" max="64" required bind:value={number} /></label>
				{#if st === 'running'}<p class="text-xs text-slate-600">{t('vmd.hotplug')}</p>{/if}
			{:else if kind === 'memory'}
				<label>RAM (GB)<input type="number" class="input mt-1" min="0.25" max="256" step="any" required bind:value={number} /></label>
				{#if st === 'running'}<p class="text-xs text-slate-600">{t('vmd.hotplug')}</p>{/if}
			{:else if kind === 'cpu'}
				<label>{t('new.cpu')}<select class="input mt-1" bind:value={choice}>{#each CPU_MODELS as c (c)}<option value={c}>{c}</option>{/each}</select></label>
				<p class="text-xs text-slate-600">{t('new.cpuHelp')}</p>
			{:else if kind === 'cpu_limit'}
				<label>{t('hw.cpuLimit')} (%)<input type="number" class="input mt-1" min="10" max="6400" placeholder={t('hw.noLimit')} bind:value={rate} /></label>
				<p class="text-xs text-slate-600">{t('hw.cpuLimitHelp')}</p>
			{:else if kind === 'display'}
				<label>{t('hw.display')}<select class="input mt-1" bind:value={choice}>{#each ['std', 'virtio', 'none'] as const as d (d)}<option value={d}>{t(`hw.display.${d}`)}</option>{/each}</select></label>
				<p class="text-xs text-slate-600">{t('hw.displayHelp')}</p>
			{:else if kind === 'balloon'}
				<label class="flex items-center gap-2"><input type="checkbox" bind:checked={on} />{t('hw.balloon')}</label>
				<p class="text-xs text-slate-600">{t('hw.balloonHelp')}</p>
			{:else if kind === 'secure_boot' || kind === 'tpm'}
				<label class="flex items-center gap-2"><input type="checkbox" bind:checked={on} />{title(target)}</label>
				<p class="text-xs text-slate-600">{t(kind === 'tpm' ? 'new.tpmHelp' : 'new.secureBootHelp')}</p>
			{:else if kind === 'cd'}
				<label>ISO
					<select class="input mt-1" bind:value={choice}>
						<option value="">{t('vmd.empty')}</option>
						{#each isos as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
					</select>
				</label>
			{:else if kind === 'disk' || kind === 'add-disk'}
				<label>{t('vmd.sizeGib')}<input type="number" class="input mt-1" min={target.kind === 'disk' ? disks.find((d) => d.slot === (target as { slot: number }).slot)?.size_gb : 1} max="2048" required bind:value={number} /></label>
				<p class="text-xs text-slate-600">{t('vmd.dataDiskHelp')}</p>
				{#if target.kind === 'disk'}
					<label>{t('hw.cache')}
						<select class="input mt-1" disabled={!off} title={noFixed} bind:value={disk.cache}>
							{#each ['writeback', 'none', 'writethrough', 'directsync'] as const as c (c)}<option value={c}>{t(`hw.cache.${c}`)}</option>{/each}
						</select>
					</label>
					<label class="flex items-center gap-2"><input type="checkbox" disabled={!off} title={noFixed} bind:checked={disk.discard} />{t('hw.discard')}</label>
					{#if vm.disk_bus === 'sata'}<label class="flex items-center gap-2"><input type="checkbox" disabled={!off} title={noFixed} bind:checked={disk.ssd} />{t('hw.ssd')}</label>{/if}
					{#if !off}<p class="text-xs text-slate-600">{t('hw.diskNeedsOff')}</p>{/if}
					{#if target.slot}<label class="flex items-center gap-2"><input type="checkbox" bind:checked={disk.backup} />{t('hw.backup')}</label>{/if}
					<fieldset>
						<legend>{t('hw.limits')}</legend>
						<div class="mt-1 grid grid-cols-2 gap-2">
							{#each LIMITS as k (k)}
								<label class="text-xs">{t(`hw.${k}`)}<input type="number" class="input mt-1" min="1" max={k.endsWith('iops') ? 1000000 : 100000} placeholder={t('hw.noLimit')} bind:value={disk[k]} /></label>
							{/each}
						</div>
					</fieldset>
				{/if}
			{:else if kind === 'nic' || kind === 'add-nic'}
				<label>{t('new.network')}
					<select class="input mt-1" bind:value={choice}>{#each networks as n (n.name)}<option value={n.name}>{n.name}</option>{/each}</select>
				</label>
				{#if kind === 'add-nic'}
					<label>{t('vmd.model')}<select class="input mt-1" bind:value={model}>{#each Object.entries(NIC_MODELS) as [v, label] (v)}<option value={v}>{label}</option>{/each}</select></label>
				{:else if (target as { slot: number }).slot === 0 && bridged}
					<label>{t('vmd.fixedIp')}<input class="input mt-1 font-mono" placeholder="192.168.1.50/24" bind:value={ip} /></label>
					<label>{t('new.gateway')}<input class="input mt-1 font-mono" placeholder="192.168.1.1" bind:value={gateway} /></label>
					<p class="text-xs text-slate-600">{t('vmd.fixedIpHelp')}</p>
				{/if}
				{#if kind === 'nic'}
					<label class="flex items-center gap-2"><input type="checkbox" bind:checked={connected} />{t('hw.connected')}</label>
					<label>{t('hw.rate')}<input type="number" class="input mt-1" min="1" max="100000" placeholder={t('hw.noLimit')} bind:value={rate} /></label>
					<p class="text-xs text-slate-600">{t('hw.rateHelp')}</p>
					<label>MAC<input class="input mt-1 font-mono" required disabled={!off} title={noFixed} bind:value={mac} /></label>
					<p class="text-xs text-slate-600">{t(off ? 'hw.macHelp' : 'hw.needsOff')}</p>
					<p>{t('hw.nicWarning')}</p>
				{/if}
				<p class="text-xs text-slate-600">{t('vmd.nicsHelp')}</p>
			{:else if kind === 'give'}
				<label>{t('hw.giveTo')}
					<select class="input mt-1" bind:value={choice} required>
						<option value="" disabled>{t('hw.chooseVm')}</option>
						{#each peers as v (v.id)}
							{@const full = v.data_disks.length >= 3}
							<option value={v.id} disabled={full || v.observed_state !== 'stopped'}>{vmLabel(v)}{full ? ` (${t('hw.giveFull')})` : v.observed_state !== 'stopped' ? ` (${t('hw.giveOn')})` : ''}</option>
						{/each}
					</select>
				</label>
				<p class="text-xs text-slate-600">{t('hw.giveHelp')}</p>
			{:else if kind === 'add-usb'}
				<label>{t('hw.usbDevice')}
					<select class="input mt-1" bind:value={choice} required>
						<option value="" disabled>{t(usb.length ? 'hw.chooseUsb' : 'hw.noUsb')}</option>
						{#each usb as d (d.port)}
							{@const mine = vm.usb.includes(d.port) || vm.usb.includes(d.id)}
							<option value={d.port} disabled={d.in_use || mine}>{d.name || t('hw.usbUnnamed')} · {d.id} · {t('hw.usbPort', { port: d.port })}{d.in_use ? ` (${t('hw.usbInUse')})` : mine ? ` (${t('hw.usbMine')})` : ''}</option>
						{/each}
					</select>
				</label>
				<label class="flex items-center gap-2"><input type="checkbox" bind:checked={on} />{t('hw.usbByPort')}</label>
				<p class="text-xs text-slate-600">{t('hw.usbByPortHelp')}</p>
				<p class="text-xs text-slate-600">{t('hw.usbHelp')}</p>
			{:else if kind === 'add-folder'}
				<label>{t('hw.folder')}
					<select class="input mt-1" bind:value={choice} required>
						<option value="" disabled>{t(folders.length ? 'hw.chooseFolder' : 'hw.noFolder')}</option>
						{#each folders as f (f.name)}
							{@const mine = vm.folders.some((o) => o.name === f.name)}
							<option value={f.name} disabled={mine}>{f.name} · {f.path}{mine ? ` (${t('hw.usbMine')})` : ''}</option>
						{/each}
					</select>
				</label>
				<label class="flex items-center gap-2"><input type="checkbox" bind:checked={on} />{t('hw.readOnly')}</label>
				<p class="text-xs text-slate-600">{t('hw.folderHelp', { name: choice || t('col.name').toUpperCase() })}</p>
			{:else if kind === 'move'}
				<label>{t('vmd.moveDisks')} ({t('vmd.nowIn', { store })})
					<select class="input mt-1" bind:value={choice} required>
						<option value="" disabled>{t('vmd.chooseStore')}</option>
						{#each moveTargets as s (s)}<option value={s}>{s === 'local' ? t('new.localDisk') : s}</option>{/each}
					</select>
				</label>
				<p class="text-xs text-slate-600">{t('vmd.moveHelp')}</p>
			{/if}
			<div class="flex justify-end gap-2">
				<button type="button" class="btn" onclick={() => dialog?.close()}>{t('common.cancel')}</button>
				<button class="btn btn-primary" disabled={busy}>{t(kind === 'move' ? 'vmd.move' : kind === 'give' ? 'hw.give' : 'common.save')}</button>
			</div>
		</form>
	{/if}
</dialog>
