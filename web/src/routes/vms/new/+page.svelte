<script lang="ts">
	import { t, type Key } from '#lib/i18n/index.svelte.ts';
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import {
		api,
		ApiError,
		errorText,
		type ImageView,
		type Instance,
		type NetworkView,
		type BackupStore,
		type NodeThinPool,
		type NodeEntry,
		type StoreStatus,
		type NodeCapacity
	} from '#lib/api/client.ts';
	import { CPU_MODELS, formatBytes, formatRam, isSharedStore, NIC_MODELS, parseTags } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';
	import { buildRequest, DEFAULT_ISO_DISK_GB, DEFAULT_STOP_TIMEOUT, DEFAULT_USER, excess, guessOs, MAX_DATA_DISKS, MAX_EXTRA_NICS, MAX_VCPUS, osDefaults, sizesFor, suggestSize, validateForm, type CreateForm, type Os, type Room } from '#lib/create.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	const STEPS = ['new.source', 'bk.resources', 'new.access', 'new.review'] as const;
	// Paso en el que vive cada campo, para saltar al que el servidor rechace.
	const FIELD_STEP: Record<string, number> = { image: 0, name: 1, number: 1, vcpus: 1, memory_mb: 1, disk_gb: 1, firmware: 1, tpm: 1, secure_boot: 1, network: 1, node: 1, store: 1, cpu: 1, ip: 1, gateway: 1, ssh_keys: 2, extra_iso: 2, user: 2, tags: 1, start_order: 1, ha: 1, data_disks: 1, extra_nics: 1 };
	// Campos que solo se ven en «Avanzado»: si el servidor rechaza uno, se abre.
	const ADVANCED = ['firmware', 'secure_boot', 'tpm', 'cpu', 'start_order'];
	const OS: [Os, Key][] = [['linux', 'new.osLinux'], ['windows11', 'new.osWin11'], ['windows', 'new.osWindows'], ['other', 'new.osOther']];

	let step = $state(0);
	let advanced = $state(false);
	let images = $state<ImageView[]>([]);
	// Lo que hay en cada nodo; vacío sin Sys.Audit: el asistente funciona igual, sin estos datos.
	let capacity = $state.raw<NodeCapacity[]>([]);
	let storeFree = $state.raw<Record<string, number>>({});
	// Lo escrito a mano no se cambia por una propuesta.
	let touched = $state(false);
	/** El que se dará si no se pide otro. */
	let nextNumber = $state<number>();
	let networks = $state<NetworkView[]>([]);
	let nodes = $state<NodeEntry[]>([]);
	// NFS donde guardar los discos; sin Datastore.Audit, solo el local.
	let stores = $state<BackupStore[]>([]);
	let pools = $state<NodeThinPool[]>([]);
	// Sin nodo elegido valen los de todos: el servidor busca uno que lo tenga.
	let poolNames = $derived([...new Set(pools.filter((p) => !form.node || p.node === form.node).map((p) => p.name))]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let serverFields = $state<Record<string, string>>({});
	let busy = $state(false);
	let form = $state<CreateForm>({
		source: 'cloud',
		image: '',
		name: '',
		number: null,
		user: '',
		vcpus: 1,
		memoryGb: 1,
		diskGb: null,
		firmware: 'bios',
		sshKeys: '',
		extraIso: '',
		network: 'default',
		ip: '',
		gateway: '',
		diskBus: 'virtio',
		nicModel: 'virtio',
		node: '',
		store: '',
		cpu: 'host',
		tpm: false,
		secureBoot: false,
		guestAgent: true,
		os: 'linux',
		tags: '',
		autostart: true,
		startOrder: 0,
		stopTimeout: DEFAULT_STOP_TIMEOUT,
		ha: false,
		start: true,
		dataDisks: [],
		extraNics: []
	});
	let network = $derived(networks.find((n) => n.name === form.network));

	let cloud = $derived(images.filter((i) => i.format === 'qcow2'));
	let isos = $derived(images.filter((i) => i.format === 'iso'));
	let choices = $derived(form.source === 'cloud' ? cloud : isos);
	let problems = $derived(validateForm(form));
	let place = $derived(capacity.find((n) => (form.node ? n.node === form.node : n.auto)));
	let placeName = $derived(nodes.find((n) => n.id === place?.node)?.name ?? '');
	let room = $derived<Room>({
		cpus: place?.cpus,
		memoryMb: place?.memory_vm_mb,
		disk: !form.store ? place?.disk_free : form.store.includes('/') ? pools.find((p) => p.name === form.store && p.node === place?.node)?.free : storeFree[form.store]
	});
	// Una imagen cloud no cabe en un disco más pequeño que ella.
	let minDisk = $derived(form.source === 'cloud' ? Math.ceil((images.find((i) => i.name === form.image && i.format === 'qcow2')?.size_bytes ?? 0) / 1024 ** 3) : 0);
	let os = $derived<Os>(form.source === 'cloud' ? 'linux' : form.os);
	let sizes = $derived(sizesFor(os, room, minDisk));
	let over = $derived(excess(form, room));
	const problem = (f: string) => serverFields[f] ?? problems.find((p) => p.field === f)?.message;
	let stepOk = $derived(
		step === 0 ? !!form.image : step === 1 ? !['name', 'number', 'vcpus', 'memory_mb', 'disk_gb', 'ip', 'gateway', 'data_disks', 'tags', 'start_order', 'shutdown_timeout'].some((f) => problem(f)) : true
	);

	onMount(async () => {
		try {
			const [imgs, nets] = await Promise.all([
				api<ImageView[]>('GET', '/api/images'),
				api<NetworkView[]>('GET', '/api/networks')
			]);
			images = imgs;
			networks = nets.filter((n) => n.available);
			api<{ number: number }>('GET', '/api/next-vm-number').then((n) => (nextNumber = n.number), () => {});
			// Sin Sys.Audit no se ven los nodos: el servidor elige.
			nodes = await api<NodeEntry[]>('GET', '/api/nodes').catch(() => []);
			stores = (await api<BackupStore[]>('GET', '/api/backup-stores').catch(() => [])).filter((s) => s.name !== 'local' && !s.s3 && !s.node && s.enabled);
			pools = await api<NodeThinPool[]>('GET', '/api/thin-pools').catch(() => []);
			if (stores.length) {
				const all = await api<StoreStatus[]>('GET', '/api/stores').catch(() => []);
				storeFree = Object.fromEntries(all.filter((s) => s.free != null).map((s) => [s.name, s.free!]));
			}
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	});

	// El nodo automático depende de la imagen y del almacén.
	async function loadCapacity() {
		if (!can('Sys.Audit')) return;
		const q = new URLSearchParams({ image: form.image, extra_iso: form.source === 'iso' ? form.extraIso : '', store: form.store });
		capacity = await api<NodeCapacity[]>('GET', `/api/capacity?${q}`).catch(() => []);
	}

	function use([vcpus, memoryGb, diskGb]: [number, number, number]) {
		Object.assign(form, { vcpus, memoryGb, diskGb });
	}

	async function next() {
		if (step === 0) {
			await loadCapacity();
			const best = suggestSize(os, room, minDisk);
			if (!touched && best && place) use(best);
		}
		step += 1;
	}

	// Un pool es de un nodo: al cambiar de nodo puede dejar de valer.
	function clearPool() {
		if (form.store.includes('/') && !poolNames.includes(form.store)) form.store = '';
	}

	// La IP fija solo existe en una red puente.
	function clearStaticIp() {
		if (network?.kind !== 'bridge') {
			form.ip = '';
			form.gateway = '';
		}
	}

	function setSource(source: 'cloud' | 'iso') {
		form.source = source;
		form.image = '';
		setOs('linux');
		if (source === 'cloud') form.diskGb = null;
	}

	// Elegir el sistema pone su hardware; después se puede cambiar en «Avanzado».
	function setOs(os: Os) {
		Object.assign(form, { os }, osDefaults(os, images));
	}

	async function create() {
		busy = true;
		error = null;
		serverFields = {};
		try {
			const vm = await api<Instance>('POST', '/api/instances', buildRequest(form));
			await goto(`/vms/${vm.id}`);
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) {
				serverFields = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
				if (e.fields.some((f) => ADVANCED.includes(f.field))) advanced = true;
				step = Math.min(...e.fields.map((f) => FIELD_STEP[f.field] ?? 3));
			}
			error = errorText(e);
		} finally {
			busy = false;
		}
	}
</script>

{#snippet warnings()}
	{#if over.length}
		<ul class="text-sm text-amber-800" role="status">
			{#each over as x (x)}
				<li>{x === 'vcpus' ? t('new.overCpu', { n: room.cpus! }) : x === 'memory' ? t('new.overRam', { free: formatRam(room.memoryMb!) }) : t('new.overDisk', { free: formatBytes(room.disk!) })}</li>
			{/each}
		</ul>
	{/if}
{/snippet}

<svelte:head><title>{t('nav.createVm')} · Nidal</title></svelte:head>

<h1 class="mb-2">{t('new.title')}</h1>
<ol class="mb-4 flex flex-wrap gap-2 text-sm" aria-label={t('new.steps')}>
	{#each STEPS as s, i (s)}
		<li aria-current={i === step ? 'step' : undefined} class="rounded px-3 py-1 {i === step ? 'bg-sel font-medium text-on-sel' : 'bg-slate-200'}">{i + 1}. {t(s)}</li>
	{/each}
</ol>
<ErrorBanner message={error} />

<form
	class="card mt-3 flex max-w-xl flex-col gap-4"
	onsubmit={(e) => {
		e.preventDefault();
		if (step < 3) next();
		else create();
	}}
>
	{#if !loaded}
		<p role="status">{t('layout.loading')}</p>
	{:else if step === 0}
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-1 text-sm font-medium">{t('new.source')}</legend>
			<label class="flex items-center gap-2"><input type="radio" name="source" checked={form.source === 'cloud'} onchange={() => setSource('cloud')} /> {t('new.cloudOption')}</label>
			<label class="flex items-center gap-2"><input type="radio" name="source" checked={form.source === 'iso'} onchange={() => setSource('iso')} /> {t('new.isoOption')}</label>
		</fieldset>
		<div>
			<label for="image" class="mb-1 block text-sm font-medium">{form.source === 'cloud' ? t('col.image') : 'ISO'}</label>
			<select id="image" class="input" bind:value={form.image} onchange={() => form.source === 'iso' && setOs(guessOs(form.image))} aria-invalid={!!serverFields.image}>
				<option value="">{t('new.choose')}</option>
				{#each choices as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
			</select>
			{#if choices.length === 0}
				<p class="mt-1 text-sm text-slate-600">
					{form.source === 'cloud' ? t('new.noImages') : t('new.noIsos')} <a class="underline" href="/images">{form.source === 'iso' ? t('new.uploadOne') : t('new.importOne')}</a>.
				</p>
			{/if}
			{#if serverFields.image}<p class="mt-1 text-sm text-red-800">{serverFields.image}</p>{/if}
		</div>
		{#if form.source === 'iso' && form.image}
			<div>
				<label for="os" class="mb-1 block text-sm font-medium">{t('new.os')}</label>
				<select id="os" class="input" value={form.os} onchange={(e) => setOs(e.currentTarget.value as Os)} aria-describedby="os-help">
					{#each OS as [id, name] (id)}<option value={id}>{t(name)}</option>{/each}
				</select>
				<p id="os-help" class="mt-1 text-sm text-slate-600">
					{form.os === 'windows11' ? t('new.osWin11Help') : form.os === 'windows' ? t('new.osWindowsHelp') : t('new.osHelp')}
					{#if form.os.startsWith('windows')}{form.extraIso ? t('new.driversYes', { name: form.extraIso }) : t('new.driversNo')}{/if}
				</p>
			</div>
		{/if}
	{:else if step === 1}
		<div>
			<label for="name" class="mb-1 block text-sm font-medium">{t('new.nameOpt')}</label>
			<input id="name" class="input" bind:value={form.name} placeholder={t('new.namePh')} aria-invalid={!!problem('name')} aria-describedby="name-err" />
			<p id="name-err" class="mt-1 text-sm text-red-800">{problem('name') ?? ''}</p>
		</div>
		<div>
			<label for="number" class="mb-1 block text-sm font-medium">{t('new.number')}</label>
			<input id="number" type="number" class="input w-40" bind:value={form.number} min="100" max="999999999" placeholder={nextNumber ? String(nextNumber) : ''} aria-invalid={!!problem('number')} aria-describedby="number-help" />
			<p id="number-help" class="mt-1 text-sm {problem('number') ? 'text-red-800' : 'text-slate-600'}">{problem('number') ?? (nextNumber ? t('new.numberHelp', { n: nextNumber }) : t('new.numberAuto'))}</p>
		</div>
		{#if place}
			<div class="rounded border border-sky-200 bg-sky-50 p-3 text-sm" role="status">
				<p class="font-medium">{t(form.node || nodes.length < 2 ? 'new.room' : 'new.roomAuto', { name: placeName })}</p>
				<ul>
					<li>{place.sockets > 0 ? t(place.sockets === 1 ? 'new.roomCpu1' : 'new.roomCpu', { sockets: place.sockets, each: place.cpus / place.sockets, total: place.cpus }) : t('new.roomCpuTotal', { total: place.cpus })}</li>
					<li>{t('new.roomRam', { total: formatRam(place.memory_mb), free: formatRam(place.memory_free_mb), vm: formatRam(place.memory_vm_mb) })}</li>
					{#if room.disk != null}<li>{t('new.roomDisk', { store: form.store || t('new.localDisk'), free: formatBytes(room.disk) })}</li>{/if}
				</ul>
			</div>
		{/if}
		<div role="group" aria-label={t('new.sizes')} class="flex flex-wrap gap-2">
			{#each sizes as [size, x] (size)}
				{@const on = form.vcpus === x[0] && form.memoryGb === x[1] && form.diskGb === x[2]}
				<button type="button" class={['btn btn-sm', on && 'btn-primary']} aria-pressed={on} onclick={() => ((touched = true), use(x))}>
					<span class="font-medium">{t(`new.size.${size}`)}</span>
					<span class="text-xs font-normal">{x[0]} vCPU · {x[1]} GB · {t('new.diskLower')} {x[2]} GB</span>
				</button>
			{:else}
				<p class="text-sm text-amber-800">{t('new.noSize')}</p>
			{/each}
		</div>
		<div class="grid grid-cols-2 gap-3">
			<div>
				<label for="vcpus" class="mb-1 block text-sm font-medium">vCPU</label>
				<input id="vcpus" type="number" class="input" bind:value={form.vcpus} min="1" max={MAX_VCPUS} oninput={() => (touched = true)} aria-invalid={!!problem('vcpus')} aria-describedby="vcpus-err" />
				<p id="vcpus-err" class="mt-1 text-sm text-red-800">{problem('vcpus') ?? ''}</p>
			</div>
			<div>
				<label for="mem" class="mb-1 block text-sm font-medium">RAM (GB)</label>
				<input id="mem" type="number" class="input" bind:value={form.memoryGb} min="0.25" max="256" step="any" oninput={() => (touched = true)} aria-invalid={!!problem('memory_mb')} aria-describedby="mem-err" />
				<p id="mem-err" class="mt-1 text-sm text-red-800">{problem('memory_mb') ?? ''}</p>
			</div>
		</div>
		<div>
			<label for="disk" class="mb-1 block text-sm font-medium">{t('new.diskGib')}{form.source === 'cloud' ? t('new.diskDefault') : ''}</label>
			<input id="disk" type="number" class="input" bind:value={form.diskGb} min="1" max="2048" oninput={() => (touched = true)} aria-invalid={!!problem('disk_gb')} aria-describedby="disk-err" />
			<p id="disk-err" class="mt-1 text-sm text-red-800">{problem('disk_gb') ?? ''}</p>
		</div>
		{@render warnings()}
		<div>
			<label for="net" class="mb-1 block text-sm font-medium">{t('new.network')}</label>
			<select id="net" class="input" bind:value={form.network} aria-describedby="net-help" onchange={clearStaticIp}>
				{#each networks as n (n.name)}
					<option value={n.name}>{n.kind === 'bridge' ? t('new.netBridge', { name: n.name, bridge: n.bridge }) : t('new.netNat', { name: n.name, cidr: n.cidr })}</option>
				{/each}
			</select>
			<p id="net-help" class="mt-1 text-sm text-slate-600">
				{#if network?.kind === 'bridge'}{t('new.bridgeHelp')}{:else}{t('new.natHelp')}{/if}
			</p>
			{#if serverFields.network}<p class="mt-1 text-sm text-red-800">{serverFields.network}</p>{/if}
		</div>
		{#if nodes.length > 1}
			<div>
				<label for="node" class="mb-1 block text-sm font-medium">{t('col.node')}</label>
				<select id="node" class="input" bind:value={form.node} aria-describedby="node-help" onchange={clearPool}>
					<option value="">{t('new.auto')}</option>
					{#each nodes as n (n.id)}<option value={n.id}>{n.name} ({n.instances} VMs)</option>{/each}
				</select>
				<p id="node-help" class="mt-1 text-sm text-slate-600">{t('new.nodeHelp')}</p>
				{#if serverFields.node}<p class="mt-1 text-sm text-red-800">{serverFields.node}</p>{/if}
			</div>
		{/if}
		{#if stores.length || poolNames.length}
			<div>
				<label for="store" class="mb-1 block text-sm font-medium">{t('bk.store')}</label>
				<select id="store" class="input" bind:value={form.store} aria-describedby="store-help" onchange={loadCapacity}>
					<option value="">{t('new.localDisk')}</option>
					{#each stores as s (s.name)}<option value={s.name}>{s.name} ({s.server}:{s.export})</option>{/each}
					{#each poolNames as p (p)}<option value={p}>{p} (LVM-thin)</option>{/each}
				</select>
				<p id="store-help" class="mt-1 text-sm text-slate-600">{t('new.storeHelp')}</p>
				{#if serverFields.store}<p class="mt-1 text-sm text-red-800">{serverFields.store}</p>{/if}
			</div>
		{/if}
		{#if network?.kind === 'bridge'}
			<fieldset class="grid gap-2 sm:grid-cols-2">
				<legend class="mb-1 text-sm font-medium">{t('new.staticIp')}</legend>
				<div>
					<label for="ip" class="mb-1 block text-sm">{t('new.ipPrefix')}</label>
					<input id="ip" class="input font-mono" placeholder="192.168.1.50/24" bind:value={form.ip} aria-invalid={!!problem('ip')} aria-describedby="ip-err" />
					<p id="ip-err" class="mt-1 text-sm text-red-800">{problem('ip') ?? ''}</p>
				</div>
				<div>
					<label for="gw" class="mb-1 block text-sm">{t('new.gateway')}</label>
					<input id="gw" class="input font-mono" placeholder="192.168.1.1" bind:value={form.gateway} aria-invalid={!!problem('gateway')} aria-describedby="gw-err" />
					<p id="gw-err" class="mt-1 text-sm text-red-800">{problem('gateway') ?? ''}</p>
				</div>
				<p class="text-sm text-slate-600 sm:col-span-2">{t('new.staticHelp')}</p>
			</fieldset>
		{/if}
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-1 text-sm font-medium">{t('new.moreDisks')}</legend>
			{#each form.dataDisks as _, i (i)}
				<div class="flex items-center gap-2">
					<input type="number" class="input" bind:value={form.dataDisks[i]} min="1" max="2048" aria-label={t('new.dataDisk', { n: i + 1 })} />
					<Actions items={[{ icon: 'close', label: t('users.remove'), name: t('new.removeDisk', { n: i + 1 }), run: () => form.dataDisks.splice(i, 1) }]} />
				</div>
			{/each}
			{#if problem('data_disks')}<p class="text-sm text-red-800">{problem('data_disks')}</p>{/if}
			{#if form.dataDisks.length < MAX_DATA_DISKS}
				<button type="button" class="btn btn-sm self-start" onclick={() => form.dataDisks.push(20)}>{t('new.addDisk')}</button>
			{/if}
		</fieldset>
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-1 text-sm font-medium">{t('new.moreNics')}</legend>
			{#each form.extraNics as nic, i (i)}
				<div class="flex items-center gap-2">
					<select class="input" bind:value={nic.network} aria-label={t('new.extraNic', { n: i + 2 })}>
						{#each networks as n (n.name)}<option value={n.name}>{n.name}</option>{/each}
					</select>
					<select class="input" bind:value={nic.model} aria-label={t('new.extraNicModel', { n: i + 2 })}>
						{#each Object.entries(NIC_MODELS) as [id, name] (id)}<option value={id}>{name}</option>{/each}
					</select>
					<Actions items={[{ icon: 'close', label: t('users.remove'), name: t('new.removeNic', { n: i + 2 }), run: () => form.extraNics.splice(i, 1) }]} />
				</div>
			{/each}
			{#if serverFields.extra_nics}<p class="text-sm text-red-800">{serverFields.extra_nics}</p>{/if}
			{#if form.extraNics.length < MAX_EXTRA_NICS && networks.length}
				<button type="button" class="btn btn-sm self-start" onclick={() => form.extraNics.push({ network: networks[0].name, model: form.nicModel })}>{t('new.addNic')}</button>
			{/if}
		</fieldset>
		<div>
			<label for="tags" class="mb-1 block text-sm font-medium">{t('new.tags')}</label>
			<input id="tags" class="input" bind:value={form.tags} placeholder={t('new.tagsPh')} aria-invalid={!!problem('tags')} aria-describedby="tags-err" />
			<p id="tags-err" class="mt-1 text-sm text-red-800">{problem('tags') ?? ''}</p>
		</div>
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={form.autostart} /> {t('new.autostart')}</label>
		{#if form.store && isSharedStore(form.store)}
			<div>
				<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={form.ha} aria-describedby="ha-help" /> {t('vmd.ha')}</label>
				<p id="ha-help" class="mt-1 text-sm text-slate-600">{t('new.haHelp')}</p>
			</div>
		{/if}
		<label class="flex items-center gap-2 border-t border-slate-200 pt-3 text-sm font-medium"><input type="checkbox" bind:checked={advanced} /> {t('new.advanced')}</label>
		{#if advanced || problem('start_order') || problem('shutdown_timeout')}
			<div>
				<label for="fw" class="mb-1 block text-sm font-medium">Firmware</label>
				<select id="fw" class="input" bind:value={form.firmware}>
					<option value="bios">BIOS</option>
					<option value="uefi">UEFI</option>
				</select>
			</div>
			<div>
				<label class="flex items-center gap-2 text-sm font-medium">
					<input type="checkbox" bind:checked={form.secureBoot} disabled={form.firmware !== 'uefi'} aria-describedby="sb-help" /> {t('new.secureBoot')}
				</label>
				<p id="sb-help" class="mt-1 text-sm text-slate-600">{t('new.secureBootHelp')}</p>
			</div>
			<div>
				<label class="flex items-center gap-2 text-sm font-medium">
					<input type="checkbox" bind:checked={form.tpm} aria-describedby="tpm-help" /> {t('new.tpm')}
				</label>
				<p id="tpm-help" class="mt-1 text-sm text-slate-600">{t('new.tpmHelp')}</p>
			</div>
			<div class="grid gap-2 sm:grid-cols-2">
				<div>
					<label for="bus" class="mb-1 block text-sm font-medium">{t('new.diskBus')}</label>
					<select id="bus" class="input" bind:value={form.diskBus} aria-describedby="hw-help">
						<option value="virtio">virtio ({t('new.recommended')})</option>
						<option value="sata">SATA</option>
					</select>
				</div>
				<div>
					<label for="nic" class="mb-1 block text-sm font-medium">{t('new.nic')}</label>
					<select id="nic" class="input" bind:value={form.nicModel} aria-describedby="hw-help">
						<option value="virtio">virtio ({t('new.recommended')})</option>
						<option value="e1000">Intel e1000</option>
						<option value="e1000e">Intel e1000e</option>
						<option value="vmxnet3">VMware vmxnet3</option>
					</select>
				</div>
				<p id="hw-help" class="text-sm text-slate-600 sm:col-span-2">{t('new.hwHelp')}</p>
			</div>
			<div>
				<label for="cpu" class="mb-1 block text-sm font-medium">{t('new.cpu')}</label>
				<select id="cpu" class="input" bind:value={form.cpu} aria-describedby="cpu-help">
					{#each CPU_MODELS as c (c)}<option value={c}>{c}</option>{/each}
				</select>
				<p id="cpu-help" class="mt-1 text-sm text-slate-600">{t('new.cpuHelp')}</p>
				{#if serverFields.cpu}<p class="mt-1 text-sm text-red-800">{serverFields.cpu}</p>{/if}
			</div>
			<div>
				<label for="order" class="mb-1 block text-sm font-medium">{t('new.startOrder')}</label>
				<input id="order" type="number" class="input" bind:value={form.startOrder} min="0" max="9999" aria-invalid={!!problem('start_order')} aria-describedby="order-help" />
				<p id="order-help" class="mt-1 text-sm {problem('start_order') ? 'text-red-800' : 'text-slate-600'}">{problem('start_order') ?? t('new.startOrderHelp')}</p>
			</div>
			<div>
				<label for="stop-timeout" class="mb-1 block text-sm font-medium">{t('vmd.stopTimeout')}</label>
				<input id="stop-timeout" type="number" class="input" bind:value={form.stopTimeout} min="10" max="300" aria-invalid={!!problem('shutdown_timeout')} aria-describedby="stop-help" />
				<p id="stop-help" class="mt-1 text-sm {problem('shutdown_timeout') ? 'text-red-800' : 'text-slate-600'}">{problem('shutdown_timeout') ?? t('vmd.stopHelp')}</p>
			</div>
		{/if}
	{:else if step === 2}
		{#if form.source === 'cloud'}
			<div>
				<label for="keys" class="mb-1 block text-sm font-medium">{t('new.keys')}</label>
				<p class="mb-1 text-sm text-slate-600">{t('new.keysHelp')}</p>
				<textarea id="keys" rows="4" class="input font-mono text-xs" bind:value={form.sshKeys} aria-invalid={!!problem('ssh_keys')} aria-describedby="keys-err"></textarea>
				<p id="keys-err" class="mt-1 text-sm text-red-800">{problem('ssh_keys') ?? ''}</p>
			</div>
			{#if form.sshKeys.trim()}
				<div>
					<label for="user" class="mb-1 block text-sm font-medium">{t('ci.user')}</label>
					<input id="user" class="input max-w-xs" bind:value={form.user} placeholder={DEFAULT_USER} autocapitalize="off" spellcheck="false" aria-invalid={!!serverFields.user} aria-describedby="user-help" />
					<p id="user-help" class="mt-1 text-sm text-slate-600">{t('new.enterWith')} <code>ssh {form.user.trim() || DEFAULT_USER}@{form.ip.split('/')[0].trim() || t('new.ipPh')}</code></p>
					{#if serverFields.user}<p class="text-sm text-red-800">{serverFields.user}</p>{/if}
				</div>
			{/if}
			<div>
				<label class="flex items-center gap-2 text-sm font-medium">
					<input type="checkbox" bind:checked={form.guestAgent} disabled={!form.sshKeys.trim()} aria-describedby="agent-help" /> {t('new.agent')}
				</label>
				<p id="agent-help" class="mt-1 text-sm text-slate-600">{t('new.agentHelp')}</p>
			</div>
		{:else}
			<div>
				<label for="extra" class="mb-1 block text-sm font-medium">{t('new.secondCd')}</label>
				<select id="extra" class="input" bind:value={form.extraIso}>
					<option value="">{t('new.none')}</option>
					{#each isos as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
				</select>
				{#if serverFields.extra_iso}<p class="mt-1 text-sm text-red-800">{serverFields.extra_iso}</p>{/if}
			</div>
			<div class="rounded border border-sky-200 bg-sky-50 p-3 text-sm">
				<p class="font-medium">{t('new.installerNet')}</p>
				<p>
					{#if network?.kind === 'bridge'}
						{#if form.ip.trim()}
							{t('new.manualNet')} <code>{form.ip.trim()}</code>, {t('new.gatewayLower')} <code>{form.gateway.trim()}</code>{#if network.dns.length}, DNS <code>{network.dns.join(', ')}</code>{/if}. {t('new.seenInDetail')}
						{:else}
							{t('new.dhcpRouter')}
						{/if}
					{:else}
						{t('new.dhcpNidal')}
						{#if network}{t('new.manualNat')} <code>{network.cidr}</code>, {t('new.gatewayLower')} <code>{network.gateway}</code>, DNS <code>{network.dns.join(', ')}</code>.{/if}
					{/if}
				</p>
			</div>
		{/if}
	{:else}
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			<dt class="text-slate-600">{t('new.source')}</dt><dd>{form.source === 'cloud' ? t('new.diskImage') : 'ISO'} · {form.image}</dd>
			<dt class="text-slate-600">{t('new.number')}</dt><dd>{form.number ?? nextNumber ?? `(${t('new.autoLower')})`}</dd>
			<dt class="text-slate-600">{t('col.name')}</dt><dd>{form.name.trim() || `(${t('new.autoLower')})`}</dd>
			<dt class="text-slate-600">{t('bk.resources')}</dt><dd>{form.vcpus} vCPU · {formatRam(form.memoryGb * 1024)} · {form.diskGb ?? (form.source === 'iso' ? DEFAULT_ISO_DISK_GB : 10)} GB · {form.firmware.toUpperCase()}{form.secureBoot && form.firmware === 'uefi' ? ' + Secure Boot' : ''}{form.tpm ? ' · TPM' : ''} · CPU {form.cpu} · {t('new.diskLower')} {form.diskBus === 'sata' ? 'SATA' : 'virtio'} · {t('new.netLower')} {form.nicModel}</dd>
			<dt class="text-slate-600">{t('new.network')}</dt><dd>{form.network}{#if form.ip.trim()} · {t('new.staticIpLower')} {form.ip.trim()}, {t('new.gatewayLower')} {form.gateway.trim()}{/if}</dd>
			{#if nodes.length > 1}<dt class="text-slate-600">{t('col.node')}</dt><dd>{nodes.find((n) => n.id === form.node)?.name ?? t('new.autoLower')}</dd>{/if}
			{#if stores.length || poolNames.length}<dt class="text-slate-600">{t('bk.store')}</dt><dd>{form.store || t('new.localDisk')}</dd>{/if}
			{#if form.source === 'cloud'}
				<dt class="text-slate-600">{t('new.sshKeys')}</dt><dd>{form.sshKeys.split('\n').filter((k) => k.trim()).length}{form.guestAgent && form.sshKeys.trim() ? ' · qemu-guest-agent' : ''}</dd>
				{#if form.sshKeys.trim()}<dt class="text-slate-600">{t('ci.user')}</dt><dd>{form.user.trim() || DEFAULT_USER}</dd>{/if}
			{:else}
				<dt class="text-slate-600">{t('new.secondCdShort')}</dt><dd>{form.extraIso || t('new.noneLower')}</dd>
			{/if}
			{#if form.dataDisks.length}<dt class="text-slate-600">{t('new.moreDisks')}</dt><dd>{form.dataDisks.map((d) => `${d} GB`).join(', ')}</dd>{/if}
			{#if form.extraNics.length}<dt class="text-slate-600">{t('new.moreNics')}</dt><dd>{form.extraNics.map((n) => `${n.network} (${NIC_MODELS[n.model]})`).join(', ')}</dd>{/if}
			{#if form.tags.trim()}<dt class="text-slate-600">{t('new.tags')}</dt><dd>{parseTags(form.tags).join(', ')}</dd>{/if}
			<dt class="text-slate-600">{t('new.autostart')}</dt><dd>{form.autostart ? t('common.yes') : t('common.no')}{form.ha && form.store && isSharedStore(form.store) ? ' · HA' : ''}</dd>
		</dl>
		{@render warnings()}
		<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={form.start} /> {t('new.startNow')}</label>
		{#if problems.length}<p class="text-sm text-red-800">{t('new.fix')}: {problems.map((p) => p.message).join('; ')}</p>{/if}
	{/if}

	<div class="flex justify-between gap-2">
		<button type="button" class="btn" disabled={step === 0} onclick={() => (step -= 1)}>{t('new.back')}</button>
		{#if step < 3}
			<button class="btn btn-primary" disabled={!stepOk}>{t('new.next')}</button>
		{:else}
			<button class="btn btn-primary" disabled={busy || problems.length > 0}>{busy ? t('new.creating') : t('nav.createVm')}</button>
		{/if}
	</div>
</form>
