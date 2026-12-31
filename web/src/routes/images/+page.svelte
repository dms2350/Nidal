<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { api, ApiError, errorText, type CloudImage, type ContainerTemplate, type ImageView, type NodeEntry } from '#lib/api/client.ts';
	import { formatBytes } from '#lib/format.ts';
	import { diskNameFromFile, isDiskFile, isDiskImageName, isIsoName, nameFromUrl } from '#lib/upload.ts';
	import { upload } from '#lib/stores/upload.svelte.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { can } from '#lib/session.svelte.ts';

	let all = $state<ImageView[]>([]);
	// Desde el menú de un nodo (`?node=`) solo las imágenes que tiene.
	let onNode = $derived(page.url.searchParams.get('node'));
	let images = $derived(onNode ? all.filter((i) => i.nodes.includes(onNode)) : all);
	let nodes = $state<NodeEntry[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	let file = $state<File>();
	let uploadName = $state('');

	let disk = $state<File>();
	let diskName = $state('');

	let cloud = $state.raw<CloudImage[]>([]);
	let official = $state.raw<ContainerTemplate[]>([]);
	let tpl = $state<File>();
	let tplName = $state('');
	const isTemplateName = (n: string) => /^[A-Za-z0-9][A-Za-z0-9._-]*\.ct$/.test(n);

	async function getTemplate(o: ContainerTemplate) {
		error = null;
		try {
			const res = await api<{ task_id: string }>('POST', `/api/container-templates/${encodeURIComponent(o.name)}`);
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	function pickTemplate(e: Event) {
		tpl = (e.currentTarget as HTMLInputElement).files?.[0];
		tplName = tpl ? `${tpl.name.replace(/\.tar\.(xz|gz)$|\.tgz$|\.txz$/, '').replace(/[^A-Za-z0-9._-]/g, '-')}.ct` : '';
	}

	async function sendTemplate(e: SubmitEvent) {
		e.preventDefault();
		if (!tpl) return;
		error = null;
		const res = (await upload.start(tplName, tpl, `/api/container-templates/${encodeURIComponent(tplName)}`)) as { task_id?: string } | null;
		if (res?.task_id) await goto(`/tasks/${res.task_id}`);
	}

	let mayAdd = $derived(can('Datastore.Allocate'));

	async function getCloud(img: CloudImage) {
		error = null;
		try {
			const res = await api<{ task_id: string }>('POST', `/api/cloud-images/${encodeURIComponent(img.name)}`);
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	/** Un disco no se sube como ISO: pasa al otro formulario, ya elegido. */
	function moveToImport() {
		disk = file;
		diskName = file ? diskNameFromFile(file.name) : '';
		file = undefined;
		uploadName = '';
		document.getElementById('diskname')?.focus();
	}

	let url = $state('');
	let dlName = $state('');
	let nameEdited = $state(false);
	let sha256 = $state('');

	async function load() {
		try {
			[all, cloud, official] = await Promise.all([
				api<ImageView[]>('GET', '/api/images'),
				api<CloudImage[]>('GET', '/api/cloud-images'),
				api<ContainerTemplate[]>('GET', '/api/container-templates')
			]);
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
		const res = (await upload.start(diskName, disk, url)) as { task_id?: string } | null;
		if (res?.task_id) await goto(`/tasks/${res.task_id}`);
	}

	function urlChanged() {
		if (!nameEdited) dlName = nameFromUrl(url);
	}

	async function download(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		try {
			const res = await api<{ task_id: string }>('POST', '/api/isos/download', {
				url,
				name: dlName || null,
				sha256: sha256.trim() || null
			});
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	const nodeName = (id: string) => nodes.find((n) => n.id === id)?.name ?? id;

	async function copyTo(img: ImageView, node: string) {
		error = null;
		try {
			const res = await api<{ task_id: string }>('POST', `/api/images/${encodeURIComponent(img.name)}/copy`, { node });
			await goto(`/tasks/${res.task_id}`);
		} catch (err) {
			error = errorText(err);
		}
	}

	async function remove(img: ImageView) {
		if (!confirm(t('img.confirmDelete', { name: img.name }))) return;
		try {
			await api('DELETE', `/api/images/${encodeURIComponent(img.name)}`);
			await load();
		} catch (err) {
			error =
				err instanceof ApiError && err.status === 409
					? t('img.inUseError', { name: img.name })
					: errorText(err);
		}
	}
</script>

<svelte:head><title>{t('nav.images')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('img.title')}</h1>
<ErrorBanner message={error ?? upload.error} />

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('col.format')}</th><th>{t('col.size')}</th><th>{t('img.inUse')}</th>{#if nodes.length > 1}<th>{t('nav.nodes')}</th>{/if}<th></th></tr></thead>
		<tbody>
			{#each images as img (img.id)}
				<tr>
					<td>{img.name}</td>
					<td>{img.format === 'iso' ? 'ISO' : img.format === 'container' ? t('ct.template') : 'qcow2'}</td>
					<td>{formatBytes(img.size_bytes)}</td>
					<td>{img.in_use ? t('common.yes') : t('common.no')}</td>
					{#if nodes.length > 1}<td>{img.nodes.map(nodeName).join(', ')}</td>{/if}
					<td><div class="flex gap-2">
						{#if nodes.some((n) => !img.nodes.includes(n.id))}
							<select class="input" aria-label={t('img.copyLabel', { name: img.name })} onchange={(e) => copyTo(img, e.currentTarget.value)}>
								<option value="" selected disabled>{t('img.copyTo')}</option>
								{#each nodes.filter((n) => !img.nodes.includes(n.id)) as n (n.id)}<option value={n.id}>{n.name}</option>{/each}
							</select>
						{/if}
						<button type="button" class="btn btn-danger" onclick={() => remove(img)} aria-label={t('vm.deleteTitle', { name: img.name })}>{t('common.delete')}</button>
					</div></td>
				</tr>
			{:else}
				<tr><td colspan={nodes.length > 1 ? 6 : 5} class="text-center text-slate-600">{loaded ? t('img.none') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

{#if mayAdd && cloud.length}
	<section class="card mt-4" aria-labelledby="cloud-h">
		<h2 id="cloud-h">{t('img.cloudTitle')}</h2>
		<p class="text-sm text-slate-600">{t('img.cloudText')}</p>
		<ul class="mt-2 flex flex-wrap gap-2">
			{#each cloud as c (c.name)}<li><button type="button" class="btn" disabled={c.present} title={c.url} onclick={() => getCloud(c)}>{c.title}{c.present ? ` · ${t('img.cloudHave')}` : ''}</button></li>{/each}
		</ul>
	</section>
{/if}

{#if mayAdd && official.length}
	<section class="card mt-4" aria-labelledby="ct-h">
		<h2 id="ct-h">{t('ct.uploadTitle')} <span class="text-sm font-normal text-slate-600">({t('ct.testing')})</span></h2>
		<p class="text-sm text-slate-600">{t('ct.uploadText')}</p>
		<ul class="mt-2 flex flex-wrap gap-2">
			{#each official as o (o.name)}<li><button type="button" class="btn" disabled={o.present} onclick={() => getTemplate(o)}>{o.title}{o.present ? ` · ${t('img.cloudHave')}` : ''}</button></li>{/each}
		</ul>
		<form class="mt-3 flex flex-wrap items-end gap-2" onsubmit={sendTemplate}>
			<label class="text-sm">{t('img.file')}<input type="file" accept=".xz,.gz,.tgz,.txz" class="input mt-1" onchange={pickTemplate} /></label>
			<label class="text-sm">{t('col.name')}<input class="input mt-1" bind:value={tplName} title={t('ct.uploadName')} aria-invalid={!!tplName && !isTemplateName(tplName)} /></label>
			<button class="btn btn-primary" disabled={!tpl || !isTemplateName(tplName) || upload.active}>{t('ct.uploadBtn')}</button>
			{#if tplName && !isTemplateName(tplName)}<p class="w-full text-sm text-red-800">{t('ct.uploadName')}</p>{/if}
		</form>
	</section>
{/if}

<div class="mt-4 grid gap-4 lg:grid-cols-2">
	<form class="card flex flex-col gap-3" onsubmit={send}>
		<h2>{t('img.uploadIso')}</h2>
		<div>
			<label for="file" class="mb-1 block text-sm font-medium">{t('img.file')}</label>
			<input id="file" type="file" accept=".iso,.qcow2,.img,.raw,.vmdk,.ova,.vhdx,.vhd" class="input" onchange={pick} />
		</div>
		<div>
			<label for="upname" class="mb-1 block text-sm font-medium">{t('img.nameInNidal')}</label>
			<input id="upname" class="input" bind:value={uploadName} aria-invalid={!!uploadName && !isIsoName(uploadName)} />
			{#if file && isDiskFile(file.name)}
				<p class="mt-1 text-sm text-amber-800" role="status">{t('img.isDisk')} <button type="button" class="underline" onclick={moveToImport}>{t('img.toImport')}</button></p>
			{:else if uploadName && !isIsoName(uploadName)}
				<p class="mt-1 text-sm text-red-800">{t('img.isoNameHelp')}</p>
			{/if}
		</div>
		{#if upload.active}
			<p class="text-sm">{t('upload.uploading', { name: upload.name })}</p>
			<progress class="w-full" max="100" value={upload.progress} aria-label={t('upload.progress')}></progress>
			<p class="text-sm" role="status">{upload.progress.toFixed(0)} %</p>
			<button type="button" class="btn" onclick={() => upload.abort()}>{t('img.cancelUpload')}</button>
		{:else}
			<button class="btn btn-primary" disabled={!file || !isIsoName(uploadName)}>{t('img.upload')}</button>
		{/if}
	</form>

	<form class="card flex flex-col gap-3 lg:col-span-2" onsubmit={importDisk}>
		<h2>{t('img.importTitle')}</h2>
		<p class="text-sm text-slate-600">
			{t('img.importText1')} (<strong>OVA</strong> {t('task.or')} <strong>VMDK</strong> {t('img.importText2')}
			{t('img.importText3')}
		</p>
		<div class="grid gap-3 sm:grid-cols-2">
			<div>
				<label for="disk" class="mb-1 block text-sm font-medium">{t('col.disk')}</label>
				{#if disk}<p class="mb-1 text-sm">{t('img.chosen', { name: disk.name })}</p>{/if}
				<input id="disk" type="file" accept=".ova,.vmdk,.vhdx,.vhd,.qcow2,.img,.raw" class="input w-full" onchange={pickDisk} />
			</div>
			<div>
				<label for="diskname" class="mb-1 block text-sm font-medium">{t('img.imageName')}</label>
				<input id="diskname" class="input w-full" bind:value={diskName} aria-invalid={!!diskName && !isDiskImageName(diskName)} />
				{#if diskName && !isDiskImageName(diskName)}
					<p class="mt-1 text-sm text-red-800">{t('img.diskNameHelp')}</p>
				{/if}
			</div>
		</div>
		{#if upload.active}
			<p class="text-sm">{t('img.uploadBusy', { name: upload.name, pct: upload.progress.toFixed(0) })}</p>
		{:else}
			<button class="btn btn-primary self-start" disabled={!disk || !isDiskImageName(diskName)}>{t('img.uploadImport')}</button>
		{/if}
	</form>

	<form class="card flex flex-col gap-3" onsubmit={download}>
		<h2>{t('img.byUrl')}</h2>
		<div>
			<label for="url" class="mb-1 block text-sm font-medium">{t('img.url')}</label>
			<input id="url" type="url" class="input" bind:value={url} oninput={urlChanged} required />
		</div>
		<div>
			<label for="dlname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
			<input id="dlname" class="input" bind:value={dlName} oninput={() => (nameEdited = true)} aria-describedby="dl-help" aria-invalid={!!dlName && !isIsoName(dlName) && !isDiskImageName(dlName)} />
			<p id="dl-help" class="mt-1 text-xs text-slate-600">{t('img.dlNameHelp')}</p>
		</div>
		<div>
			<label for="sha" class="mb-1 block text-sm font-medium">{t('img.sha')}</label>
			<input id="sha" class="input font-mono text-xs" bind:value={sha256} pattern={'[0-9a-fA-F]{64}'} />
		</div>
		<button class="btn btn-primary" disabled={!url || !(isIsoName(dlName) || isDiskImageName(dlName))}>{t('img.download')}</button>
	</form>
</div>
