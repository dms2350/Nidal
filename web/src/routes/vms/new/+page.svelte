<script lang="ts">
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import {
		api,
		ApiError,
		errorText,
		type ImageView,
		type Instance,
		type NetworkView,
		type NodeEntry,
		type NodeView
	} from '#lib/api/client.ts';
	import { buildRequest, DEFAULT_ISO_DISK_GB, suggestExtraIso, validateForm, type CreateForm } from '#lib/create.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	const STEPS = ['Origen', 'Recursos', 'Acceso', 'Revisión'];
	// Paso en el que vive cada campo, para saltar al que el servidor rechace.
	const FIELD_STEP: Record<string, number> = { image: 0, name: 1, vcpus: 1, memory_mb: 1, disk_gb: 1, firmware: 1, network: 1, node: 1, ip: 1, gateway: 1, ssh_keys: 2, extra_iso: 2, user: 2 };

	let step = $state(0);
	let images = $state<ImageView[]>([]);
	let hostCpus = $state(64);
	let networks = $state<NetworkView[]>([]);
	let nodes = $state<NodeEntry[]>([]);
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
		node: ''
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
				api<NodeView>('GET', '/api/node'),
				api<NetworkView[]>('GET', '/api/networks')
			]);
			images = imgs;
			hostCpus = node.info.cpus;
			networks = nets.filter((n) => n.available);
			form.extraIso = suggestExtraIso(imgs);
			// Sin Sys.Audit no se ven los nodos: el servidor elige.
			nodes = await api<NodeEntry[]>('GET', '/api/nodes').catch(() => []);
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	});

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

<svelte:head><title>Crear VM · Nidal</title></svelte:head>

<h1 class="mb-2">Crear máquina virtual</h1>
<ol class="mb-4 flex flex-wrap gap-2 text-sm" aria-label="Pasos">
	{#each STEPS as s, i (s)}
		<li aria-current={i === step ? 'step' : undefined} class="rounded px-3 py-1 {i === step ? 'bg-teal-300 font-medium text-[#0f172a]' : 'bg-slate-200'}">{i + 1}. {s}</li>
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
		<p role="status">Cargando…</p>
	{:else if step === 0}
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-1 text-sm font-medium">Origen</legend>
			<label class="flex items-center gap-2"><input type="radio" name="source" checked={form.source === 'cloud'} onchange={() => setSource('cloud')} /> Imagen de disco: cloud (arranca con SSH ya configurado) o importada de VMware</label>
			<label class="flex items-center gap-2"><input type="radio" name="source" checked={form.source === 'iso'} onchange={() => setSource('iso')} /> ISO de instalación (disco vacío)</label>
		</fieldset>
		<div>
			<label for="image" class="mb-1 block text-sm font-medium">{form.source === 'cloud' ? 'Imagen' : 'ISO'}</label>
			<select id="image" class="input" bind:value={form.image} aria-invalid={!!serverFields.image}>
				<option value="">Elige…</option>
				{#each choices as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
			</select>
			{#if choices.length === 0}
				<p class="mt-1 text-sm text-slate-600">
					No hay {form.source === 'cloud' ? 'imágenes de disco' : 'ISOs'}. <a class="underline" href="/images">{form.source === 'iso' ? 'Sube o descarga una' : 'Importa un disco'}</a>.
				</p>
			{/if}
			{#if serverFields.image}<p class="mt-1 text-sm text-red-800">{serverFields.image}</p>{/if}
		</div>
	{:else if step === 1}
		<div>
			<label for="name" class="mb-1 block text-sm font-medium">Nombre (opcional)</label>
			<input id="name" class="input" bind:value={form.name} placeholder="se genera uno" aria-invalid={!!problem('name')} aria-describedby="name-err" />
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
			<label for="disk" class="mb-1 block text-sm font-medium">Disco (GiB){form.source === 'cloud' ? ' — vacío: 10' : ''}</label>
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
		<div class="grid gap-2 sm:grid-cols-2">
			<div>
				<label for="bus" class="mb-1 block text-sm font-medium">Bus del disco</label>
				<select id="bus" class="input" bind:value={form.diskBus} aria-describedby="hw-help">
					<option value="virtio">virtio (recomendado)</option>
					<option value="sata">SATA</option>
				</select>
			</div>
			<div>
				<label for="nic" class="mb-1 block text-sm font-medium">Tarjeta de red</label>
				<select id="nic" class="input" bind:value={form.nicModel} aria-describedby="hw-help">
					<option value="virtio">virtio (recomendada)</option>
					<option value="e1000">Intel e1000</option>
					<option value="e1000e">Intel e1000e</option>
					<option value="vmxnet3">VMware vmxnet3</option>
				</select>
			</div>
			<p id="hw-help" class="text-sm text-slate-600 sm:col-span-2">SATA y e1000 funcionan sin drivers extra: úsalos para un Windows instalado sin virtio-win. Una VM importada de VMware con VMware Tools ya trae el driver de vmxnet3.</p>
		</div>
		<div>
			<label for="net" class="mb-1 block text-sm font-medium">Red</label>
			<select id="net" class="input" bind:value={form.network} aria-describedby="net-help" onchange={clearStaticIp}>
				{#each networks as n (n.name)}
					<option value={n.name}>{n.kind === 'bridge' ? `${n.name}: red local (puente ${n.bridge})` : `${n.name}: interna con NAT (${n.cidr})`}</option>
				{/each}
			</select>
			<p id="net-help" class="mt-1 text-sm text-slate-600">
				{#if network?.kind === 'bridge'}La VM toma la IP del router de tu red y se ve como un equipo más.{:else}Nidal da la IP por DHCP y la VM sale a Internet por el host.{/if}
			</p>
			{#if serverFields.network}<p class="mt-1 text-sm text-red-800">{serverFields.network}</p>{/if}
		</div>
		{#if nodes.length > 1}
			<div>
				<label for="node" class="mb-1 block text-sm font-medium">Nodo</label>
				<select id="node" class="input" bind:value={form.node} aria-describedby="node-help">
					<option value="">Automático</option>
					{#each nodes as n (n.id)}<option value={n.id}>{n.name} ({n.instances} VMs)</option>{/each}
				</select>
				<p id="node-help" class="mt-1 text-sm text-slate-600">En automático va al nodo con más memoria libre que tenga la imagen. Un nodo remoto necesita tener la imagen.</p>
				{#if serverFields.node}<p class="mt-1 text-sm text-red-800">{serverFields.node}</p>{/if}
			</div>
		{/if}
		{#if network?.kind === 'bridge'}
			<fieldset class="grid gap-2 sm:grid-cols-2">
				<legend class="mb-1 text-sm font-medium">IP fija (opcional)</legend>
				<div>
					<label for="ip" class="mb-1 block text-sm">IP con prefijo</label>
					<input id="ip" class="input font-mono" placeholder="192.168.1.50/24" bind:value={form.ip} aria-invalid={!!problem('ip')} aria-describedby="ip-err" />
					<p id="ip-err" class="mt-1 text-sm text-red-800">{problem('ip') ?? ''}</p>
				</div>
				<div>
					<label for="gw" class="mb-1 block text-sm">Puerta de enlace</label>
					<input id="gw" class="input font-mono" placeholder="192.168.1.1" bind:value={form.gateway} aria-invalid={!!problem('gateway')} aria-describedby="gw-err" />
					<p id="gw-err" class="mt-1 text-sm text-red-800">{problem('gateway') ?? ''}</p>
				</div>
				<p class="text-sm text-slate-600 sm:col-span-2">Vacía, la VM pide la IP por DHCP al router y puede cambiar. Si pones una, elige una libre y fuera del rango DHCP del router.</p>
			</fieldset>
		{/if}
	{:else if step === 2}
		{#if form.source === 'cloud'}
			<div>
				<label for="keys" class="mb-1 block text-sm font-medium">Claves SSH públicas (una por línea)</label>
				<p class="mb-1 text-sm text-slate-600">Con claves, Nidal configura la VM con cloud-init. Déjalo vacío para un disco importado (VMware…): arranca tal cual.</p>
				<textarea id="keys" rows="4" class="input font-mono text-xs" bind:value={form.sshKeys} aria-invalid={!!problem('ssh_keys')} aria-describedby="keys-err"></textarea>
				<p id="keys-err" class="mt-1 text-sm text-red-800">{problem('ssh_keys') ?? ''}</p>
			</div>
		{:else}
			<div>
				<label for="extra" class="mb-1 block text-sm font-medium">Segundo CD (opcional, p. ej. virtio-win)</label>
				<select id="extra" class="input" bind:value={form.extraIso}>
					<option value="">Ninguno</option>
					{#each isos as i (i.id)}<option value={i.name}>{i.name}</option>{/each}
				</select>
				{#if serverFields.extra_iso}<p class="mt-1 text-sm text-red-800">{serverFields.extra_iso}</p>{/if}
			</div>
			<div class="rounded border border-sky-200 bg-sky-50 p-3 text-sm">
				<p class="font-medium">Red del instalador</p>
				<p>
					{#if network?.kind === 'bridge'}
						{#if form.ip.trim()}
							Configura la red a mano en el instalador: dirección <code>{form.ip.trim()}</code>, puerta de enlace <code>{form.gateway.trim()}</code>{#if network.dns.length}, DNS <code>{network.dns.join(', ')}</code>{/if}. Estos datos se ven también en el detalle de la VM.
						{:else}
							Deja la red en automático (DHCP): la IP la da el router de tu red local.
						{/if}
					{:else}
						Deja la red en automático (DHCP): Nidal le da siempre la misma IP, que se ve en el detalle de la VM.
						{#if network}Si prefieres configurarla a mano: red <code>{network.cidr}</code>, puerta de enlace <code>{network.gateway}</code>, DNS <code>{network.dns.join(', ')}</code>.{/if}
					{/if}
				</p>
			</div>
		{/if}
	{:else}
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			<dt class="text-slate-600">Origen</dt><dd>{form.source === 'cloud' ? 'Imagen de disco' : 'ISO'} · {form.image}</dd>
			<dt class="text-slate-600">Nombre</dt><dd>{form.name.trim() || '(automático)'}</dd>
			<dt class="text-slate-600">Recursos</dt><dd>{form.vcpus} vCPU · {form.memoryMb} MiB · {form.diskGb ?? (form.source === 'iso' ? DEFAULT_ISO_DISK_GB : 10)} GiB · {form.firmware.toUpperCase()} · disco {form.diskBus === 'sata' ? 'SATA' : 'virtio'} · red {form.nicModel}</dd>
			<dt class="text-slate-600">Red</dt><dd>{form.network}{#if form.ip.trim()} · IP fija {form.ip.trim()}, puerta de enlace {form.gateway.trim()}{/if}</dd>
			{#if nodes.length > 1}<dt class="text-slate-600">Nodo</dt><dd>{nodes.find((n) => n.id === form.node)?.name ?? 'automático'}</dd>{/if}
			{#if form.source === 'cloud'}
				<dt class="text-slate-600">Claves SSH</dt><dd>{form.sshKeys.split('\n').filter((k) => k.trim()).length}</dd>
			{:else}
				<dt class="text-slate-600">Segundo CD</dt><dd>{form.extraIso || 'ninguno'}</dd>
			{/if}
		</dl>
		{#if problems.length}<p class="text-sm text-red-800">Corrige: {problems.map((p) => p.message).join('; ')}</p>{/if}
	{/if}

	<div class="flex justify-between gap-2">
		<button type="button" class="btn" disabled={step === 0} onclick={() => (step -= 1)}>Atrás</button>
		{#if step < 3}
			<button class="btn btn-primary" disabled={!stepOk}>Siguiente</button>
		{:else}
			<button class="btn btn-primary" disabled={busy || problems.length > 0}>{busy ? 'Creando…' : 'Crear VM'}</button>
		{/if}
	</div>
</form>
