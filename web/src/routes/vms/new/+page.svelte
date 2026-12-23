<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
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
		type NodeView
	} from '#lib/api/client.ts';
	import { CPU_MODELS } from '#lib/format.ts';
	import { can } from '#lib/session.svelte.ts';
	import { buildRequest, DEFAULT_ISO_DISK_GB, suggestExtraIso, validateForm, type CreateForm } from '#lib/create.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	const STEPS = ['new.source', 'bk.resources', 'new.access', 'new.review'] as const;
	// Paso en el que vive cada campo, para saltar al que el servidor rechace.
	const FIELD_STEP: Record<string, number> = { image: 0, name: 1, vcpus: 1, memory_mb: 1, disk_gb: 1, firmware: 1, tpm: 1, secure_boot: 1, network: 1, node: 1, store: 1, cpu: 1, ip: 1, gateway: 1, ssh_keys: 2, extra_iso: 2, user: 2 };

	let step = $state(0);
	let images = $state<ImageView[]>([]);
	let hostCpus = $state(64);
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
		vcpus: 1,
		memoryMb: 1024,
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
		guestAgent: true
	});
	let network = $derived(networks.find((n) => n.name === form.network));

	let cloud = $derived(images.filter((i) => i.format === 'qcow2'));
	let isos = $derived(images.filter((i) => i.format === 'iso'));
	let choices = $derived(form.source === 'cloud' ? cloud : isos);
	let problems = $derived(validateForm(form, hostCpus));
	const problem = (f: string) => serverFields[f] ?? problems.find((p) => p.field === f)?.message;
	let stepOk = $derived(
		step === 0 ? !!form.image : step === 1 ? !['name', 'vcpus', 'memory_mb', 'disk_gb', 'ip', 'gateway'].some((f) => problem(f)) : true
	);

	onMount(async () => {
		try {
			const [imgs, node, nets] = await Promise.all([
				api<ImageView[]>('GET', '/api/images'),
				// Sin Sys.Audit no se ve el nodo: queda el límite general de vCPU.
				can('Sys.Audit') ? api<NodeView>('GET', '/api/node') : null,
				api<NetworkView[]>('GET', '/api/networks')
			]);
			images = imgs;
			if (node) hostCpus = node.info.cpus;
			networks = nets.filter((n) => n.available);
			form.extraIso = suggestExtraIso(imgs);
			// Sin Sys.Audit no se ven los nodos: el servidor elige.
			nodes = await api<NodeEntry[]>('GET', '/api/nodes').catch(() => []);
			// Otro nodo puede tener más CPUs que el local.
			if (nodes.length > 1) hostCpus = 64;
			stores = (await api<BackupStore[]>('GET', '/api/backup-stores').catch(() => [])).filter((s) => s.name !== 'local' && !s.s3);
			pools = await api<NodeThinPool[]>('GET', '/api/thin-pools').catch(() => []);
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	});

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
		form.diskGb = source === 'iso' ? DEFAULT_ISO_DISK_GB : null;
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
				step = Math.min(...e.fields.map((f) => FIELD_STEP[f.field] ?? 3));
			}
			error = errorText(e);
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('nav.createVm')} · Nidal</title></svelte:head>

<h1 class="mb-2">{t('new.title')}</h1>
<ol class="mb-4 flex flex-wrap gap-2 text-sm" aria-label={t('new.steps')}>
	{#each STEPS as s, i (s)}
		<li aria-current={i === step ? 'step' : undefined} class="rounded px-3 py-1 {i === step ? 'bg-teal-300 font-medium text-[#0f172a]' : 'bg-slate-200'}">{i + 1}. {t(s)}</li>
	{/each}
</ol>
<ErrorBanner message={error} />

<form
	class="card mt-3 flex max-w-xl flex-col gap-4"
	onsubmit={(e) => {
		e.preventDefault();
		if (step < 3) step += 1;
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
			<select id="image" class="input" bind:value={form.image} aria-invalid={!!serverFields.image}>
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
	{:else if step === 1}
		<div>
			<label for="name" class="mb-1 block text-sm font-medium">{t('new.nameOpt')}</label>
			<input id="name" class="input" bind:value={form.name} placeholder={t('new.namePh')} aria-invalid={!!problem('name')} aria-describedby="name-err" />
			<p id="name-err" class="mt-1 text-sm text-red-800">{problem('name') ?? ''}</p>
		</div>
		<div class="grid grid-cols-2 gap-3">
			<div>
				<label for="vcpus" class="mb-1 block text-sm font-medium">vCPU</label>
				<input id="vcpus" type="number" class="input" bind:value={form.vcpus} min="1" max={hostCpus} aria-invalid={!!problem('vcpus')} aria-describedby="vcpus-err" />
				<p id="vcpus-err" class="mt-1 text-sm text-red-800">{problem('vcpus') ?? ''}</p>
			</div>
			<div>
				<label for="mem" class="mb-1 block text-sm font-medium">RAM (MiB)</label>
				<input id="mem" type="number" class="input" bind:value={form.memoryMb} min="256" step="256" aria-invalid={!!problem('memory_mb')} aria-describedby="mem-err" />
				<p id="mem-err" class="mt-1 text-sm text-red-800">{problem('memory_mb') ?? ''}</p>
			</div>
		</div>
		<div>
			<label for="disk" class="mb-1 block text-sm font-medium">{t('new.diskGib')}{form.source === 'cloud' ? t('new.diskDefault') : ''}</label>
			<input id="disk" type="number" class="input" bind:value={form.diskGb} min="1" max="2048" aria-invalid={!!problem('disk_gb')} aria-describedby="disk-err" />
			<p id="disk-err" class="mt-1 text-sm text-red-800">{problem('disk_gb') ?? ''}</p>
		</div>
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
				<select id="store" class="input" bind:value={form.store} aria-describedby="store-help">
					<option value="">{t('new.localDisk')}</option>
					{#each stores as s (s.name)}<option value={s.name}>{s.name} ({s.server}:{s.export})</option>{/each}
					{#each poolNames as p (p)}<option value={p}>{p} (LVM-thin)</option>{/each}
				</select>
				<p id="store-help" class="mt-1 text-sm text-slate-600">{t('new.storeHelp')}</p>
				{#if serverFields.store}<p class="mt-1 text-sm text-red-800">{serverFields.store}</p>{/if}
			</div>
		{/if}
		<div>
			<label for="cpu" class="mb-1 block text-sm font-medium">{t('new.cpu')}</label>
			<select id="cpu" class="input" bind:value={form.cpu} aria-describedby="cpu-help">
				{#each CPU_MODELS as c (c)}<option value={c}>{c}</option>{/each}
			</select>
			<p id="cpu-help" class="mt-1 text-sm text-slate-600">{t('new.cpuHelp')}</p>
			{#if serverFields.cpu}<p class="mt-1 text-sm text-red-800">{serverFields.cpu}</p>{/if}
		</div>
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
	{:else if step === 2}
		{#if form.source === 'cloud'}
			<div>
				<label for="keys" class="mb-1 block text-sm font-medium">{t('new.keys')}</label>
				<p class="mb-1 text-sm text-slate-600">{t('new.keysHelp')}</p>
				<textarea id="keys" rows="4" class="input font-mono text-xs" bind:value={form.sshKeys} aria-invalid={!!problem('ssh_keys')} aria-describedby="keys-err"></textarea>
				<p id="keys-err" class="mt-1 text-sm text-red-800">{problem('ssh_keys') ?? ''}</p>
			</div>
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
			<dt class="text-slate-600">{t('col.name')}</dt><dd>{form.name.trim() || `(${t('new.autoLower')})`}</dd>
			<dt class="text-slate-600">{t('bk.resources')}</dt><dd>{form.vcpus} vCPU · {form.memoryMb} MiB · {form.diskGb ?? (form.source === 'iso' ? DEFAULT_ISO_DISK_GB : 10)} GiB · {form.firmware.toUpperCase()}{form.secureBoot && form.firmware === 'uefi' ? ' + Secure Boot' : ''}{form.tpm ? ' · TPM' : ''} · CPU {form.cpu} · {t('new.diskLower')} {form.diskBus === 'sata' ? 'SATA' : 'virtio'} · {t('new.netLower')} {form.nicModel}</dd>
			<dt class="text-slate-600">{t('new.network')}</dt><dd>{form.network}{#if form.ip.trim()} · {t('new.staticIpLower')} {form.ip.trim()}, {t('new.gatewayLower')} {form.gateway.trim()}{/if}</dd>
			{#if nodes.length > 1}<dt class="text-slate-600">{t('col.node')}</dt><dd>{nodes.find((n) => n.id === form.node)?.name ?? t('new.autoLower')}</dd>{/if}
			{#if stores.length || poolNames.length}<dt class="text-slate-600">{t('bk.store')}</dt><dd>{form.store || t('new.localDisk')}</dd>{/if}
			{#if form.source === 'cloud'}
				<dt class="text-slate-600">{t('new.sshKeys')}</dt><dd>{form.sshKeys.split('\n').filter((k) => k.trim()).length}{form.guestAgent && form.sshKeys.trim() ? ' · qemu-guest-agent' : ''}</dd>
			{:else}
				<dt class="text-slate-600">{t('new.secondCdShort')}</dt><dd>{form.extraIso || t('new.noneLower')}</dd>
			{/if}
		</dl>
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
