<script lang="ts">
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type ImageView, type NodeEntry } from '#lib/api/client.ts';
	import { formatBytes } from '#lib/format.ts';
	import { diskNameFromFile, isDiskImageName, isIsoName, isoNameFromUrl } from '#lib/upload.ts';
	import { upload } from '#lib/stores/upload.svelte.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let images = $state<ImageView[]>([]);
	let nodes = $state<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	let file = $state<File>();
	let uploadName = $state('');

	let disk = $state<File>();
	let diskName = $state('');

	let url = $state('');
	let dlName = $state('');
	let nameEdited = $state(false);
	let sha256 = $state('');

	async function load() {
		try {
			images = await api<ImageView[]>('GET', '/api/images');
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	}
	onMount(() => {
		load();
		api<NodeEntry[]>('GET', '/api/nodes').then((n) => (nodes = n), () => {});
	});
	// La subida pudo terminar mientras se estaba en otra página.
	$effect(() => {
		if (upload.finished) load();
	});

	function pick(e: Event) {
		file = (e.currentTarget as HTMLInputElement).files?.[0];
		uploadName = file?.name ?? '';
	}

	async function send(e: SubmitEvent) {
		e.preventDefault();
		if (!file) return;
		error = null;
		if (await upload.start(uploadName, file)) {
			file = undefined;
			uploadName = '';
		}
	}

	function pickDisk(e: Event) {
		disk = (e.currentTarget as HTMLInputElement).files?.[0];
		diskName = disk ? diskNameFromFile(disk.name) : '';
	}

	async function importDisk(e: SubmitEvent) {
		e.preventDefault();
		if (!disk) return;
		error = null;
		const url = `/api/images/import/${encodeURIComponent(diskName)}`;
		const t = (await upload.start(diskName, disk, url)) as { task_id?: string } | null;
		if (t?.task_id) await goto(`/tasks/${t.task_id}`);
	}

	function urlChanged() {
		if (!nameEdited) dlName = isoNameFromUrl(url);
	}

	async function download(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		try {
			const t = await api<{ task_id: string }>('POST', '/api/isos/download', {
				url,
				name: dlName || null,
				sha256: sha256.trim() || null
			});
			await goto(`/tasks/${t.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	const nodeName = (id: string) => nodes.find((n) => n.id === id)?.name ?? id;

	async function copyTo(img: ImageView, node: string) {
		error = null;
		try {
			const t = await api<{ task_id: string }>('POST', `/api/images/${encodeURIComponent(img.name)}/copy`, { node });
			await goto(`/tasks/${t.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	async function remove(img: ImageView) {
		if (!confirm(`¿Borrar la imagen ${img.name}?`)) return;
		try {
			await api('DELETE', `/api/images/${encodeURIComponent(img.name)}`);
			await load();
		} catch (err) {
			error =
				err instanceof ApiError && err.status === 409
					? `${img.name} está en uso por una VM (como disco base o como CD); desmóntala o borra la VM primero.`
					: errorText(err);
		}
	}
</script>

<svelte:head><title>Imágenes · Nidal</title></svelte:head>

<h1 class="mb-4">Imágenes e ISOs</h1>
<ErrorBanner message={error ?? upload.error} />

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>Nombre</th><th>Formato</th><th>Tamaño</th><th>En uso</th>{#if nodes.length > 1}<th>Nodos</th>{/if}<th></th></tr></thead>
		<tbody>
			{#each images as img (img.id)}
				<tr>
					<td>{img.name}</td>
					<td>{img.format === 'iso' ? 'ISO' : 'qcow2'}</td>
					<td>{formatBytes(img.size_bytes)}</td>
					<td>{img.in_use ? 'Sí' : 'No'}</td>
					{#if nodes.length > 1}<td>{img.nodes.map(nodeName).join(', ')}</td>{/if}
					<td><div class="flex gap-2">
						{#if nodes.some((n) => !img.nodes.includes(n.id))}
							<select class="input" aria-label="Copiar {img.name} a otro nodo" onchange={(e) => copyTo(img, e.currentTarget.value)}>
								<option value="" selected disabled>Copiar a…</option>
								{#each nodes.filter((n) => !img.nodes.includes(n.id)) as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
							</select>
						{/if}
						<button type="button" class="btn btn-danger" onclick={() => remove(img)} aria-label="Borrar {img.name}">Borrar</button>
					</div></td>
				</tr>
			{:else}
				<tr><td colspan={nodes.length > 1 ? 6 : 5} class="text-center text-slate-600">{loaded ? 'No hay imágenes. Sube una ISO o descarga una por URL aquí abajo.' : 'Cargando…'}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

<div class="mt-4 grid gap-4 lg:grid-cols-2">
	<form class="card flex flex-col gap-3" onsubmit={send}>
		<h2>Subir una ISO</h2>
		<div>
			<label for="file" class="mb-1 block text-sm font-medium">Archivo</label>
			<input id="file" type="file" accept=".iso" class="input" onchange={pick} />
		</div>
		<div>
			<label for="upname" class="mb-1 block text-sm font-medium">Nombre en Nidal</label>
			<input id="upname" class="input" bind:value={uploadName} aria-invalid={!!uploadName && !isIsoName(uploadName)} />
			{#if uploadName && !isIsoName(uploadName)}
				<p class="mt-1 text-sm text-red-800">Debe acabar en .iso y usar solo letras, números, punto, guion y guion bajo.</p>
			{/if}
		</div>
		{#if upload.active}
			<p class="text-sm">Subiendo {upload.name}</p>
			<progress class="w-full" max="100" value={upload.progress} aria-label="Progreso de la subida"></progress>
			<p class="text-sm" role="status">{upload.progress.toFixed(0)} %</p>
			<button type="button" class="btn" onclick={() => upload.abort()}>Cancelar subida</button>
		{:else}
			<button class="btn btn-primary" disabled={!file || !isIsoName(uploadName)}>Subir</button>
		{/if}
	</form>

	<form class="card flex flex-col gap-3 lg:col-span-2" onsubmit={importDisk}>
		<h2>Importar un disco de VMware u otro hipervisor</h2>
		<p class="text-sm text-slate-600">
			Sube el disco de una VM (<strong>OVA</strong> o <strong>VMDK</strong> de VMware, VHDX o VHD de Hyper-V, qcow2 o raw).
			Se convierte a qcow2 y queda como imagen para crear la VM. Si el sistema no tiene drivers virtio (Windows), al crearla elige disco SATA y tarjeta e1000.
		</p>
		<div class="grid gap-3 sm:grid-cols-2">
			<div>
				<label for="disk" class="mb-1 block text-sm font-medium">Disco</label>
				<input id="disk" type="file" accept=".ova,.vmdk,.vhdx,.vhd,.qcow2,.img,.raw" class="input w-full" onchange={pickDisk} />
			</div>
			<div>
				<label for="diskname" class="mb-1 block text-sm font-medium">Nombre de la imagen</label>
				<input id="diskname" class="input w-full" bind:value={diskName} aria-invalid={!!diskName && !isDiskImageName(diskName)} />
				{#if diskName && !isDiskImageName(diskName)}
					<p class="mt-1 text-sm text-red-800">Solo letras, números, punto, guion y guion bajo (sin acabar en .iso).</p>
				{/if}
			</div>
		</div>
		{#if upload.active}
			<p class="text-sm">Subida en curso: {upload.name} ({upload.progress.toFixed(0)} %)</p>
		{:else}
			<button class="btn btn-primary self-start" disabled={!disk || !isDiskImageName(diskName)}>Subir e importar</button>
		{/if}
	</form>

	<form class="card flex flex-col gap-3" onsubmit={download}>
		<h2>Descargar por URL</h2>
		<div>
			<label for="url" class="mb-1 block text-sm font-medium">URL (http o https)</label>
			<input id="url" type="url" class="input" bind:value={url} oninput={urlChanged} required />
		</div>
		<div>
			<label for="dlname" class="mb-1 block text-sm font-medium">Nombre</label>
			<input id="dlname" class="input" bind:value={dlName} oninput={() => (nameEdited = true)} aria-invalid={!!dlName && !isIsoName(dlName)} />
		</div>
		<div>
			<label for="sha" class="mb-1 block text-sm font-medium">SHA-256 (opcional)</label>
			<input id="sha" class="input font-mono text-xs" bind:value={sha256} pattern={'[0-9a-fA-F]{64}'} />
		</div>
		<button class="btn btn-primary" disabled={!url || !isIsoName(dlName)}>Descargar</button>
	</form>
</div>
