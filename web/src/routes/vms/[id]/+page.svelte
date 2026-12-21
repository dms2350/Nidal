<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import {
		api,
		ApiError,
		errorText,
		type ImageView,
		type Instance,
		type InstanceEvent,
		type BackupView,
		type Firewall,
		type InstanceSnapshot,
		type NetworkView,
		type NodeEntry,
		type RuntimeInfo
	} from '#lib/api/client.ts';
	import { metrics } from '#lib/stores/metrics.svelte.ts';
	import { pick } from '#lib/chart.ts';
	import { NIC_MODELS, actionLabel, formatBytes, formatIp, formatTime, formatUptime, parseTags } from '#lib/format.ts';
	import type { NicModel } from '#lib/api/client.ts';
	import Chart from '#lib/components/Chart.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import SerialConsole from '#lib/components/SerialConsole.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import VmActions from '#lib/components/VmActions.svelte';
	import VncConsole from '#lib/components/VncConsole.svelte';
	import { can } from '#lib/session.svelte.ts';

	let vm = $state<Instance>();
	let isos = $state<ImageView[]>([]);
	let networks = $state<NetworkView[]>([]);
	let network = $derived(networks.find((x) => x.name === vm?.network));
	let error = $state<string | null>(null);
	let notFound = $state(false);
	let console_ = $state<'serial' | 'vnc' | null>(null);
	let picked = $state<[string, string]>(['', '']);
	let tplName = $state('');
	let nodes = $state<NodeEntry[]>([]);
	let migrateTo = $state('');
	// Menú de la VM: cada sección en su pestaña, con `?tab=` para poder enlazarla.
	const TABS = [
		['resumen', 'Resumen'],
		['consola', 'Consola'],
		['hardware', 'Hardware'],
		['opciones', 'Opciones'],
		['cortafuegos', 'Cortafuegos'],
		['instantaneas', 'Instantáneas'],
		['copias', 'Copias'],
		['historial', 'Historial'],
		['migrar', 'Migrar']
	] as const;
	let tabs = $derived(TABS.filter(([id]) => id !== 'migrar' || (nodes.length > 1 && !!vm && can('VM.Allocate', vm.id))));
	let tab = $derived(tabs.find(([id]) => id === page.url.searchParams.get('tab'))?.[0] ?? 'resumen');
	let editing = $state<{ vcpus: number; memory_mb: number; disk_gb: number } | null>(null);
	let runtime = $state<RuntimeInfo>();
	let events = $state<InstanceEvent[]>([]);
	let now = $state(Date.now() / 1000);
	// Copia editable: no la pisa la recarga de cada 5 s.
	let settings = $state<{ notes: string; tags: string; autostart: boolean; start_order: number; protection: boolean } | null>(null);
	let savedSettings = $state(false);
	let snapshots = $state<InstanceSnapshot[]>([]);
	let snapName = $state('');
	let snapDesc = $state('');
	let snapBusy = $state(false);
	let backups = $state<BackupView[]>([]);
	let fw = $state<Firewall>({ enabled: false, rules: [] });
	let fwSaved = $state('');
	let fwErr = $state<string[]>([]);
	let fwBusy = $state(false);
	let nicNet = $state('default');
	let diskGb = $state(10);
	let nicModel = $state<NicModel>('virtio');

	let points = $derived(vm ? (metrics.vms[vm.id] ?? []) : []);
	let alive = $derived(vm?.observed_state === 'running' || vm?.observed_state === 'paused');

	async function load() {
		try {
			vm = await api<Instance>('GET', `/api/instances/${page.params.id}`);
			error = null;
			metrics.loadVm(vm.id);
			settings ??= { notes: vm.notes, tags: vm.tags.join(', '), autostart: vm.autostart, start_order: vm.start_order, protection: vm.protection };
			now = Date.now() / 1000;
			const id = vm.id;
			api<InstanceEvent[]>('GET', `/api/instances/${id}/events`).then((e) => (events = e), () => {});
			api<InstanceSnapshot[]>('GET', `/api/instances/${id}/snapshots`).then((x) => (snapshots = x), () => {});
			api<BackupView[]>('GET', `/api/backups?instance=${id}`).then((x) => (backups = x), () => {});
			if (!fwSaved) api<Firewall>('GET', `/api/instances/${id}/firewall`).then((x) => { fw = x; fwSaved = JSON.stringify(x); }, () => {});
			// Puede tardar 2 s si el invitado no tiene Guest Agent: no bloquea el resto.
			api<RuntimeInfo>('GET', `/api/instances/${id}/runtime`).then((r) => (runtime = r), () => {});
		} catch (e) {
			notFound = (e as { status?: number }).status === 404;
			error = errorText(e);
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
				notes: s.notes,
				tags: parseTags(s.tags),
				autostart: s.autostart,
				start_order: s.start_order,
				protection: s.protection
			});
			settings = { ...s, tags: vm.tags.join(', ') };
			savedSettings = true;
			load();
		} catch (err) {
			error = errorText(err);
		}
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
		if (!confirm(`¿Volver el disco de ${vm!.name} a la instantánea «${name}»? Se pierde todo lo que cambió después.`)) return;
		snapAction(() => api('POST', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}/revert`));
	}

	function deleteSnapshot(name: string) {
		if (!confirm(`¿Borrar la instantánea «${name}»? El disco actual no cambia.`)) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/snapshots/${encodeURIComponent(name)}`));
	}

	function addDisk(e: SubmitEvent) {
		e.preventDefault();
		snapAction(() => api('POST', `/api/instances/${vm!.id}/disks`, { size_gb: diskGb }));
	}

	function removeDisk(slot: number) {
		if (!confirm(`¿Quitar el disco ${slot} de ${vm!.name}? Se borran sus datos y no se pueden recuperar.`)) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/disks/${slot}`));
	}

	function addNic(e: SubmitEvent) {
		e.preventDefault();
		snapAction(() => api('POST', `/api/instances/${vm!.id}/nics`, { network: nicNet, model: nicModel }));
	}

	function removeNic(slot: number) {
		if (!confirm(`¿Quitar la tarjeta de red ${slot} de ${vm!.name}?`)) return;
		snapAction(() => api('DELETE', `/api/instances/${vm!.id}/nics/${slot}`));
	}

	function addRule() {
		fw.rules.push({ action: 'accept', proto: 'tcp', port: '', source: '', comment: '' });
	}

	function moveRule(i: number, d: number) {
		const [r] = fw.rules.splice(i, 1);
		fw.rules.splice(i + d, 0, r);
	}

	async function saveFirewall(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		fwErr = [];
		if (fw.enabled && !fw.rules.some((r) => r.action === 'accept') && !confirm('Sin reglas de «Permitir», la VM no aceptará ninguna conexión de entrada (sí podrá salir). ¿Seguir?')) return;
		fwBusy = true;
		try {
			fw = await api<Firewall>('PUT', `/api/instances/${vm!.id}/firewall`, fw);
			fwSaved = JSON.stringify(fw);
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fwErr = e.fields.map((f) => f.message);
			else fwErr = [errorText(e)];
		}
		fwBusy = false;
	}

	async function backupNow() {
		error = null;
		snapBusy = true;
		try {
			const t = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/backup`);
			await goto(`/tasks/${t.task_id}`);
		} catch (e) {
			error = errorText(e);
		}
		snapBusy = false;
	}

	async function saveImage(e: SubmitEvent) {
		e.preventDefault();
		try {
			const t = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/save-image`, { name: tplName });
			await goto(`/tasks/${t.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	async function migrate(e: SubmitEvent) {
		e.preventDefault();
		try {
			const t = await api<{ task_id: string }>('POST', `/api/instances/${vm!.id}/migrate`, { node: migrateTo });
			await goto(`/tasks/${t.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	onMount(() => {
		load();
		api<NodeEntry[]>('GET', '/api/nodes').then((n) => (nodes = n), () => {});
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
<ErrorBanner message={error} />
{#if vm}
	<div class="mt-2 mb-4 flex flex-wrap items-center gap-3">
		<h1>{vm.name}</h1>
		<StateBadge state={vm.observed_state} />
		{#each vm.tags as t (t)}<span class="rounded bg-slate-100 px-2 py-0.5 text-xs text-slate-700">{t}</span>{/each}
	</div>
	<VmActions {vm} onchange={load} ondeleted={() => goto('/vms')} onerror={(m) => (error = m)} />

	<div class="mt-4 lg:flex lg:gap-4">
		<nav aria-label="Secciones de la VM" class="mb-2 flex flex-wrap gap-1 lg:mb-0 lg:w-40 lg:shrink-0 lg:flex-col">
			{#each tabs as [id, name] (id)}
				<a href="/vms/{vm.id}?tab={id}" aria-current={tab === id ? 'page' : undefined} class="rounded px-3 py-1.5 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]">{name}</a>
			{/each}
		</nav>
		<div class="min-w-0 flex-1 [&>section:first-child]:mt-0">
	{#if tab === 'resumen'}
	<section class="card mt-4" aria-label="Datos">
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm sm:grid-cols-[auto_1fr_auto_1fr]">
			<dt class="text-slate-600">Red</dt><dd>{vm.network}</dd>
			<dt class="text-slate-600">IP</dt><dd>{formatIp(vm)}</dd>
			<dt class="text-slate-600">MAC</dt><dd class="font-mono">{vm.mac}</dd>
			<dt class="text-slate-600">Imagen</dt><dd>{vm.image} ({vm.image_format === 'iso' ? 'ISO' : 'qcow2'})</dd>
			<dt class="text-slate-600">vCPU</dt>
			<dd>{#if vm.booted_vcpus != null && vm.booted_vcpus !== vm.vcpus}{vm.booted_vcpus} <span class="text-amber-800">→ {vm.vcpus} al reiniciar</span>{:else}{vm.vcpus}{/if}</dd>
			<dt class="text-slate-600">RAM</dt>
			<dd>{#if vm.booted_memory_mb != null && vm.booted_memory_mb !== vm.memory_mb}{vm.booted_memory_mb} MiB <span class="text-amber-800">→ {vm.memory_mb} MiB al reiniciar</span>{:else}{vm.memory_mb} MiB{/if}</dd>
			<dt class="text-slate-600">Disco</dt><dd>{vm.disk_gb} GiB</dd>
			<dt class="text-slate-600">Firmware</dt><dd>{vm.firmware.toUpperCase()}</dd>
			<dt class="text-slate-600">Disco y red</dt><dd>{vm.disk_bus === 'sata' ? 'SATA' : 'virtio'} · {NIC_MODELS[vm.nic_model]}</dd>
			<dt class="text-slate-600">Estado deseado</dt><dd>{vm.desired_state === 'running' ? 'en marcha' : 'parada'}</dd>
			<dt class="text-slate-600">Encendida desde hace</dt>
			<dd>{runtime?.started_at != null ? formatUptime(now - runtime.started_at) : '—'}</dd>
			<dt class="text-slate-600">IPs del invitado</dt>
			<dd>
				{#if runtime?.guest_agent}
					{runtime.guest_ips.length ? runtime.guest_ips.join(', ') : 'sin direcciones'}
				{:else if alive}
					<span class="text-slate-600">instala <code>qemu-guest-agent</code> en la VM para verlas</span>
				{:else}—{/if}
			</dd>
		</dl>
	</section>

	{/if}
	{#if tab === 'opciones'}
	{#if settings}
		<section class="card mt-4" aria-label="Notas y arranque">
			<h2>Notas y arranque</h2>
			<form class="mt-2 grid gap-3" onsubmit={saveSettings}>
				<div>
					<label for="notes" class="mb-1 block text-sm">Notas</label>
					<textarea id="notes" class="input h-24 w-full" maxlength="4000" bind:value={settings.notes}></textarea>
				</div>
				<div>
					<label for="tags" class="mb-1 block text-sm">Etiquetas (separadas por comas)</label>
					<input id="tags" class="input w-full sm:w-96" placeholder="prod, web" bind:value={settings.tags} aria-describedby="tags-help" />
					<p id="tags-help" class="mt-1 text-xs text-slate-600">Hasta 10, con minúsculas, números y guiones.</p>
				</div>
				<div class="flex flex-wrap items-end gap-4">
					<label class="flex items-center gap-2 text-sm">
						<input type="checkbox" bind:checked={settings.autostart} /> Encender al arrancar el servidor
					</label>
					<div>
						<label for="order" class="mb-1 block text-sm">Orden de arranque</label>
						<input id="order" type="number" class="input w-24" min="0" max="9999" bind:value={settings.start_order} disabled={!settings.autostart} aria-describedby="order-help" />
					</div>
				</div>
				<p id="order-help" class="text-xs text-slate-600">Las de número menor se encienden antes.</p>
				<label class="flex items-center gap-2 text-sm">
					<input type="checkbox" bind:checked={settings.protection} aria-describedby="prot-help" /> Protegida contra borrado
				</label>
				<p id="prot-help" class="-mt-2 text-xs text-slate-600">Mientras esté marcada no se puede borrar la VM ni quitarle discos de datos.</p>
				<div class="flex items-center gap-3">
					<button class="btn btn-primary">Guardar</button>
					{#if savedSettings}<span class="text-sm text-emerald-800" role="status">Guardado</span>{/if}
				</div>
			</form>
		</section>
	{/if}

	{/if}
	{#if tab === 'hardware'}
	<section class="card mt-4" aria-label="Recursos">
		<h2>Recursos</h2>
		{#if vm.observed_state !== 'stopped' && vm.observed_state !== 'running'}
			<p class="text-sm text-slate-600">Para cambiar vCPU, RAM o disco, enciende o apaga la VM.</p>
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
					<label for="disk" class="mb-1 block text-sm">Disco (GiB, solo crece)</label>
					<input id="disk" type="number" class="input w-32" min={vm.disk_gb} max="2048" bind:value={editing.disk_gb} required />
				</div>
				<button class="btn btn-primary">Guardar</button>
				<button type="button" class="btn" onclick={() => (editing = null)}>Cancelar</button>
			</form>
			{#if live}
				<p class="mt-2 text-sm text-slate-600">Con la VM encendida, aumentar se aplica al momento, sin reiniciar (la RAM en bloques de 128 MiB); el sistema invitado debe activar la CPU y la RAM nuevas: Windows y la mayoría de Linux actuales lo hacen solos. Reducir queda pendiente y se aplica al apagar y encender la VM.</p>
			{/if}
			{#if editing.disk_gb > vm.disk_gb}
				<p class="mt-2 text-sm">Al agrandar el disco, amplía después la partición desde el sistema invitado.</p>
			{/if}
		{:else}
			<button type="button" class="btn mt-2" onclick={() => (editing = { vcpus: vm!.vcpus, memory_mb: vm!.memory_mb, disk_gb: vm!.disk_gb })}>Editar recursos</button>
		{/if}
	</section>

	{/if}
	{#if tab === 'resumen'}
	{#if vm.image_format === 'iso' && vm.ip && vm.ip_prefix != null && vm.gateway}
		<section class="card mt-4" aria-label="Red para el instalador">
			<h2>Red para el instalador</h2>
			{#if vm.ip_source === 'static'}
				<p class="text-sm">Esta VM tiene IP fija en la red local: configura la red del instalador a mano con estos datos.</p>
			{:else}
				<p class="text-sm">Deja la red del instalador en automático (DHCP): recibe estos mismos datos. Si la configuras a mano, usa:</p>
			{/if}
			<dl class="mt-2 grid grid-cols-[auto_1fr] gap-x-4 text-sm">
				<dt class="text-slate-600">Dirección</dt><dd><code>{vm.ip}/{vm.ip_prefix}</code></dd>
				<dt class="text-slate-600">Puerta de enlace</dt><dd><code>{vm.gateway}</code></dd>
				{#if network?.dns.length}<dt class="text-slate-600">DNS</dt><dd><code>{network.dns.join(', ')}</code></dd>{/if}
			</dl>
		</section>
	{/if}

	<section class="mt-4 grid gap-4 lg:grid-cols-2" aria-label="Métricas">
		<div class="card"><Chart title="CPU" unit="pct" series={[{ label: 'CPU', samples: pick(points, (p) => p.cpu_pct) }]} /></div>
		<div class="card"><Chart title="Memoria" unit="bytes" max={vm.memory_mb * 1024 * 1024} series={[{ label: 'Usada', color: 'violet', samples: pick(points, (p) => p.mem_bytes) }]} /></div>
		<div class="card">
			<Chart title="Disco" unit="rate" series={[
				{ label: 'Lectura', samples: pick(points, (p) => p.disk_rd_bps) },
				{ label: 'Escritura', color: 'amber', samples: pick(points, (p) => p.disk_wr_bps) }
			]} />
		</div>
		<div class="card">
			<Chart title="Red" unit="rate" series={[
				{ label: 'Recibido', color: 'emerald', samples: pick(points, (p) => p.net_rx_bps) },
				{ label: 'Enviado', color: 'sky', samples: pick(points, (p) => p.net_tx_bps) }
			]} />
		</div>
	</section>

	{/if}
	{#if tab === 'hardware'}
	<section class="card mt-4" aria-label="Unidades de CD">
		<h2>Unidades de CD</h2>
		{#each [0, 1] as slot (slot)}
			<div class="mt-2 flex flex-wrap items-end gap-2">
				<span class="w-24 text-sm">CD {slot}: <strong>{vm.cdroms[slot] ?? 'vacía'}</strong></span>
				<div>
					<label for="cd{slot}" class="sr-only">ISO para el CD {slot}</label>
					<select id="cd{slot}" class="input" bind:value={picked[slot]}>
						<option value="">Elige una ISO…</option>
						{#each isos as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
					</select>
				</div>
				<button type="button" class="btn" disabled={!picked[slot]} onclick={() => setCdrom(slot, picked[slot])}>Montar</button>
				<button type="button" class="btn" disabled={!vm.cdroms[slot]} onclick={() => setCdrom(slot, null)}>Expulsar</button>
			</div>
		{/each}
	</section>

	<section class="card mt-4" aria-labelledby="disk-h">
		<h2 id="disk-h">Discos</h2>
		<table class="mt-2 w-full text-sm">
			<thead><tr class="text-left text-slate-600"><th>N.º</th><th>Tamaño</th><th>Tipo</th><th><span class="sr-only">Acciones</span></th></tr></thead>
			<tbody>
				<tr><td>0</td><td>{vm.disk_gb} GiB</td><td>sistema (entra en instantáneas y copias)</td><td></td></tr>
				{#each vm.data_disks as d (d.slot)}
					<tr>
						<td>{d.slot}</td><td>{d.size_gb} GiB</td><td>datos, independiente</td>
						<td><button type="button" class="btn" disabled={alive || snapBusy} onclick={() => removeDisk(d.slot)}>Quitar</button></td>
					</tr>
				{/each}
			</tbody>
		</table>
		<p class="mt-2 text-sm text-slate-600">Los discos de datos son independientes, como en VMware: no entran en las instantáneas ni en las copias de seguridad.</p>
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={addDisk}>
			<div>
				<label for="disk-gb" class="block text-sm">Tamaño (GiB)</label>
				<input id="disk-gb" class="input w-28" type="number" min="1" max="2048" required bind:value={diskGb} />
			</div>
			<button class="btn" disabled={alive || snapBusy || vm.data_disks.length >= 3}>Añadir disco</button>
			{#if alive}<p class="text-sm text-slate-600">Apaga la VM para añadir o quitar discos.</p>{/if}
		</form>
	</section>

	<section class="card mt-4" aria-labelledby="nic-h">
		<h2 id="nic-h">Tarjetas de red</h2>
		<table class="mt-2 w-full text-sm">
			<thead><tr class="text-left text-slate-600"><th>N.º</th><th>Red</th><th>Modelo</th><th>MAC</th><th>IP</th><th><span class="sr-only">Acciones</span></th></tr></thead>
			<tbody>
				<tr><td>0</td><td>{vm.network}</td><td>{NIC_MODELS[vm.nic_model]}</td><td class="font-mono">{vm.mac}</td><td>{formatIp(vm)}</td><td class="text-slate-600">principal</td></tr>
				{#each vm.extra_nics as n (n.slot)}
					<tr>
						<td>{n.slot}</td><td>{n.network}</td><td>{NIC_MODELS[n.model]}</td><td class="font-mono">{n.mac}</td><td>{n.ip ?? 'por DHCP de la red'}</td>
						<td><button type="button" class="btn" disabled={alive || snapBusy} onclick={() => removeNic(n.slot)}>Quitar</button></td>
					</tr>
				{/each}
			</tbody>
		</table>
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={addNic}>
			<div>
				<label for="nic-net" class="block text-sm">Red</label>
				<select id="nic-net" class="input" bind:value={nicNet}>
					{#each networks as n (n.name)}<option value={n.name}>{n.name}</option>{/each}
				</select>
			</div>
			<div>
				<label for="nic-model" class="block text-sm">Modelo</label>
				<select id="nic-model" class="input" bind:value={nicModel}>
					{#each Object.entries(NIC_MODELS) as [v, label] (v)}<option value={v}>{label}</option>{/each}
				</select>
			</div>
			<button class="btn" disabled={alive || snapBusy || vm.extra_nics.length >= 7}>Añadir tarjeta</button>
			{#if alive}<p class="text-sm text-slate-600">Apaga la VM para añadir o quitar tarjetas.</p>{/if}
		</form>
	</section>

	{/if}
	{#if tab === 'instantaneas'}
	<section class="card mt-4" aria-label="Instantáneas">
		<h2>Instantáneas</h2>
		<p class="text-sm text-slate-600">
			Guardan el estado del disco para volver a él (por ejemplo, antes de actualizar). Se pueden crear con la VM encendida; para volver a una hay que apagarla.
		</p>
		{#if snapshots.length}
			<div class="mt-2 overflow-x-auto">
				<table class="w-full text-left text-sm">
					<thead class="text-slate-600">
						<tr><th class="py-1 pr-4 font-normal">Nombre</th><th class="py-1 pr-4 font-normal">Creada</th><th class="py-1 pr-4 font-normal">Descripción</th><th class="py-1 font-normal"><span class="sr-only">Acciones</span></th></tr>
					</thead>
					<tbody>
						{#each snapshots as sn (sn.name)}
							<tr class="border-t border-slate-100">
								<td class="py-1 pr-4 font-medium">{sn.name}</td>
								<td class="py-1 pr-4 whitespace-nowrap">{new Date(sn.created_at * 1000).toLocaleString()}{#if sn.vm_running}<span class="text-slate-600"> · en marcha</span>{/if}</td>
								<td class="py-1 pr-4">{sn.description}</td>
								<td class="py-1 whitespace-nowrap">
									<button type="button" class="btn" disabled={snapBusy || vm.observed_state !== 'stopped'} title={vm.observed_state !== 'stopped' ? 'Apaga la VM para volver a esta instantánea' : undefined} onclick={() => revertSnapshot(sn.name)}>Volver aquí</button>
									<button type="button" class="btn" disabled={snapBusy} onclick={() => deleteSnapshot(sn.name)}>Borrar</button>
								</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
			<p class="mt-2 text-xs text-slate-600">Con instantáneas el disco no se puede agrandar. Las hechas con la VM encendida guardan el disco como tras un corte de luz.</p>
		{/if}
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={createSnapshot}>
			<div>
				<label for="snapname" class="mb-1 block text-sm">Nombre</label>
				<input id="snapname" class="input" placeholder="antes-de-actualizar" maxlength="40" bind:value={snapName} required />
			</div>
			<div class="min-w-48 flex-1">
				<label for="snapdesc" class="mb-1 block text-sm">Descripción (opcional)</label>
				<input id="snapdesc" class="input w-full" maxlength="500" bind:value={snapDesc} />
			</div>
			<button class="btn btn-primary" disabled={snapBusy || !snapName}>Crear instantánea</button>
		</form>
	</section>

	{/if}
	{#if tab === 'cortafuegos'}
	<section class="card mt-4" aria-labelledby="fw-h">
		<h2 id="fw-h">Cortafuegos</h2>
		<p class="mb-2 text-sm text-slate-600">Filtra lo que <strong>entra</strong> a la VM; lo que ella abre hacia fuera siempre puede volver. Las reglas se miran en orden y gana la primera que coincide; lo demás se descarta.</p>
		<form onsubmit={saveFirewall}>
			<label class="mb-3 flex items-center gap-2"><input type="checkbox" bind:checked={fw.enabled} /> Activado</label>
			{#if fw.rules.length}
				<div class="table-wrap mb-2">
					<table class="w-full text-sm">
						<thead><tr class="text-left text-slate-600"><th class="py-1 pr-2 font-normal">Acción</th><th class="py-1 pr-2 font-normal">Protocolo</th><th class="py-1 pr-2 font-normal">Puerto</th><th class="py-1 pr-2 font-normal">Origen</th><th class="py-1 pr-2 font-normal">Comentario</th><th><span class="sr-only">Orden</span></th></tr></thead>
						<tbody>
							{#each fw.rules as r, i (i)}
								<tr>
									<td class="py-1 pr-2"><select class="input w-28" bind:value={r.action} aria-label="Acción de la regla {i + 1}"><option value="accept">Permitir</option><option value="drop">Bloquear</option></select></td>
									<td class="py-1 pr-2"><select class="input w-32" bind:value={r.proto} aria-label="Protocolo de la regla {i + 1}"><option value="tcp">TCP</option><option value="udp">UDP</option><option value="icmp">Ping (ICMP)</option><option value="any">Todo</option></select></td>
									<td class="py-1 pr-2"><input class="input w-28" bind:value={r.port} disabled={r.proto !== 'tcp' && r.proto !== 'udp'} placeholder="todos" aria-label="Puerto de la regla {i + 1}" /></td>
									<td class="py-1 pr-2"><input class="input w-40" bind:value={r.source} placeholder="cualquiera" aria-label="Origen de la regla {i + 1}" /></td>
									<td class="py-1 pr-2"><input class="input" bind:value={r.comment} aria-label="Comentario de la regla {i + 1}" /></td>
									<td class="py-1 whitespace-nowrap">
										<button type="button" class="btn" disabled={i === 0} onclick={() => moveRule(i, -1)} aria-label="Subir la regla {i + 1}">↑</button>
										<button type="button" class="btn" disabled={i === fw.rules.length - 1} onclick={() => moveRule(i, 1)} aria-label="Bajar la regla {i + 1}">↓</button>
										<button type="button" class="btn btn-danger" onclick={() => fw.rules.splice(i, 1)} aria-label="Quitar la regla {i + 1}">Quitar</button>
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
			{#each fwErr as m (m)}<p class="text-sm text-red-400">{m}</p>{/each}
			<div class="mt-2 flex flex-wrap items-center gap-2">
				<button type="button" class="btn" onclick={addRule}>Añadir regla</button>
				<button class="btn btn-primary" disabled={fwBusy || JSON.stringify(fw) === fwSaved}>Guardar y aplicar</button>
				{#if JSON.stringify(fw) !== fwSaved}<span class="text-sm text-amber-400">Cambios sin guardar</span>{/if}
			</div>
			<p class="mt-2 text-xs text-slate-600">Puerto: <code>22</code> o un rango <code>8000-8100</code>. Origen: una IP o red IPv4 como <code>192.168.1.0/24</code>.</p>
		</form>
	</section>

	{/if}
	{#if tab === 'copias'}
	<section class="card mt-4" aria-labelledby="bk-h">
		<h2 id="bk-h">Copias de seguridad</h2>
		<p class="mb-2 text-sm text-slate-600">Copia completa y comprimida del disco, aparte de él: sirve aunque el disco se estropee o se borre la VM. Se hace sin apagarla.</p>
		{#if backups.length}
			<table class="mb-2 w-full text-sm">
				<thead><tr class="text-left text-slate-600"><th class="py-1 pr-4 font-normal">Fecha</th><th class="py-1 pr-4 font-normal">Tamaño</th><th class="py-1 font-normal">Origen</th></tr></thead>
				<tbody>
					{#each backups.slice(0, 5) as b (b.id)}
						<tr><td class="py-1 pr-4 whitespace-nowrap">{formatTime(b.created_at)}</td><td class="py-1 pr-4">{formatBytes(b.size_bytes)}</td><td class="py-1">{b.job ?? 'a mano'}</td></tr>
					{/each}
				</tbody>
			</table>
		{/if}
		<div class="flex flex-wrap items-center gap-3">
			<button type="button" class="btn btn-primary" disabled={snapBusy} onclick={backupNow}>Hacer copia ahora</button>
			<a class="link text-sm" href="/backups">{backups.length > 1 ? `Ver las ${backups.length}, restaurar o programar` : backups.length ? 'Ver la copia, restaurar o programar' : 'Programar copias'}</a>
		</div>
	</section>

	{/if}
	{#if tab === 'opciones'}
	<section class="card mt-4" aria-label="Guardar como imagen">
		<h2>Guardar como imagen</h2>
		{#if vm.observed_state === 'stopped'}
			<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={saveImage}>
				<div>
					<label for="tpl" class="mb-1 block text-sm">Nombre de la imagen</label>
					<input id="tpl" class="input" bind:value={tplName} required />
				</div>
				<button class="btn btn-primary" disabled={!tplName}>Guardar</button>
			</form>
		{:else}
			<p class="text-sm text-slate-600">Para guardar el disco como imagen, apaga primero la VM.</p>
		{/if}
	</section>

	{/if}
	{#if tab === 'migrar'}
	{#if nodes.length > 1 && can('VM.Allocate', vm.id)}
		<section class="card mt-4" aria-label="Migrar">
			<h2>Migrar a otro nodo</h2>
			{#if vm.observed_state === 'stopped'}
				<form class="mt-2 flex flex-wrap items-end gap-2" onsubmit={migrate}>
					<div>
						<label for="migrate-node" class="mb-1 block text-sm">Nodo de destino</label>
						<select id="migrate-node" class="input" bind:value={migrateTo} required>
							<option value="" disabled>Elige un nodo</option>
							{#each nodes.filter((n) => n.id !== vm?.node) as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
						</select>
					</div>
					<button class="btn btn-primary" disabled={!migrateTo}>Migrar</button>
				</form>
				<p class="mt-2 text-sm text-slate-600">Las copias de seguridad se quedan en el nodo actual. Una VM con instantáneas no se puede migrar.</p>
			{:else}
				<p class="text-sm text-slate-600">Para migrar la VM, apágala primero.</p>
			{/if}
		</section>
	{/if}

	{/if}
	{#if tab === 'consola'}
	<section class="card mt-4" aria-label="Consolas">
		<h2>Consolas</h2>
		<div class="mt-2 flex flex-wrap gap-2">
			<button type="button" class="btn" aria-pressed={console_ === 'serial'} disabled={!alive} onclick={() => (console_ = console_ === 'serial' ? null : 'serial')}>Consola serie</button>
			<button type="button" class="btn" aria-pressed={console_ === 'vnc'} disabled={!alive} onclick={() => (console_ = console_ === 'vnc' ? null : 'vnc')}>Consola gráfica</button>
		</div>
		{#if !alive}<p class="mt-2 text-sm text-slate-600">Las consolas solo están disponibles con la VM en marcha.</p>{/if}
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
	<section class="card mt-4" aria-label="Historial">
		<h2>Historial</h2>
		{#if events.length}
			<div class="mt-2 overflow-x-auto">
				<table class="w-full text-left text-sm">
					<thead class="text-slate-600">
						<tr><th class="py-1 pr-4 font-normal">Cuándo</th><th class="py-1 pr-4 font-normal">Acción</th><th class="py-1 pr-4 font-normal">Quién</th><th class="py-1 font-normal">Resultado</th></tr>
					</thead>
					<tbody>
						{#each events as e, i (i)}
							<tr class="border-t border-slate-100">
								<td class="py-1 pr-4 whitespace-nowrap">{new Date(e.at * 1000).toLocaleString()}</td>
								<td class="py-1 pr-4">{actionLabel(e.action)}</td>
								<td class="py-1 pr-4">{e.user ?? 'Nidal'}</td>
								<td class="py-1">{#if e.error}<span class="text-red-800">{e.error}</span>{:else}correcto{/if}</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		{:else}
			<p class="mt-2 text-sm text-slate-600">Sin acciones todavía.</p>
		{/if}
	</section>
	{/if}
		</div>
	</div>
{:else if notFound}
	<p>No existe esa máquina virtual.</p>
{/if}
