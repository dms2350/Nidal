<script lang="ts">
	import { goto } from '$app/navigation';
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type BackupJob, type BackupView, type Instance } from '#lib/api/client.ts';
	import { formatBytes, formatTime } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	const DAYS = ['Dom', 'Lun', 'Mar', 'Mié', 'Jue', 'Vie', 'Sáb'];

	let backups = $state<BackupView[]>([]);
	let jobs = $state<BackupJob[]>([]);
	let vms = $state<Instance[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Formulario de tarea programada (nueva o editando `editId`).
	let editId = $state<string | null>(null);
	let name = $state('');
	let days = $state<number[]>([1, 2, 3, 4, 5]);
	let time = $state('03:00');
	let picked = $state<string[]>([]);
	let keep = $state(7);
	let enabled = $state(true);
	let fieldErr = $state<Record<string, string>>({});

	async function load() {
		try {
			[backups, jobs, vms] = await Promise.all([
				api<BackupView[]>('GET', '/api/backups'),
				api<BackupJob[]>('GET', '/api/backup-jobs'),
				api<Instance[]>('GET', '/api/instances')
			]);
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	}
	onMount(load);

	const vmName = (id: string) => vms.find((v) => v.id === id)?.name ?? id.slice(0, 8);

	async function task(method: string, path: string, body?: unknown) {
		error = null;
		busy = true;
		try {
			const t = await api<{ task_id: string }>(method, path, body);
			await goto(`/tasks/${t.task_id}`);
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	function restore(b: BackupView) {
		if (confirm(`¿Restaurar ${b.instance_name} a la copia del ${formatTime(b.created_at)}? Se pierde lo que haya cambiado en su disco desde entonces (y sus instantáneas).`))
			task('POST', `/api/backups/${b.id}/restore`);
	}

	function toImage(b: BackupView) {
		const n = prompt('Nombre de la imagen (para crear otra VM con este disco):', `${b.instance_name}-copia`);
		if (n) task('POST', `/api/backups/${b.id}/image`, { name: n });
	}

	async function removeBackup(b: BackupView) {
		if (!confirm(`¿Borrar la copia de ${b.instance_name} del ${formatTime(b.created_at)}? No se puede deshacer.`)) return;
		try {
			await api('DELETE', `/api/backups/${b.id}`);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	function edit(j: BackupJob | null) {
		editId = j?.id ?? null;
		name = j?.name ?? '';
		days = j ? [...j.days] : [1, 2, 3, 4, 5];
		time = j?.time ?? '03:00';
		picked = j ? [...j.instances] : [];
		keep = j?.keep_last ?? 7;
		enabled = j?.enabled ?? true;
		fieldErr = {};
	}

	async function saveJob(e: SubmitEvent) {
		e.preventDefault();
		error = null;
		fieldErr = {};
		const body = { name, days: [...days].sort(), time, instances: picked, keep_last: keep, enabled };
		try {
			if (editId) await api('PUT', `/api/backup-jobs/${editId}`, body);
			else await api('POST', '/api/backup-jobs', body);
			edit(null);
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
	}

	async function removeJob(j: BackupJob) {
		if (!confirm(`¿Borrar la tarea programada «${j.name}»? Sus copias se conservan.`)) return;
		try {
			await api('DELETE', `/api/backup-jobs/${j.id}`);
			if (editId === j.id) edit(null);
			await load();
		} catch (e) {
			error = errorText(e);
		}
	}

	function toggle(list: number[], d: number) {
		return list.includes(d) ? list.filter((x) => x !== d) : [...list, d];
	}
</script>

<svelte:head><title>Copias de seguridad · Nidal</title></svelte:head>

<h1 class="mb-1">Copias de seguridad</h1>
<p class="mb-4 text-sm text-slate-600">Copias completas y comprimidas del disco de cada VM, guardadas en <code>/var/lib/nidal/backups</code>. Se hacen sin parar la VM. Para copiar ahora una VM concreta, usa el botón de su ficha.</p>
<ErrorBanner message={error} />

<section class="card table-wrap mt-3" aria-labelledby="bk-h">
	<h2 id="bk-h" class="mb-2">Copias</h2>
	<table>
		<thead><tr><th>VM</th><th>Fecha</th><th>Tamaño</th><th>Recursos</th><th>Origen</th><th><span class="sr-only">Acciones</span></th></tr></thead>
		<tbody>
			{#each backups as b (b.id)}
				<tr>
					<td>{#if b.instance_id}<a class="link" href="/vms/{b.instance_id}">{b.instance_name}</a>{:else}{b.instance_name} <span class="text-xs text-slate-600">(borrada)</span>{/if}</td>
					<td>{formatTime(b.created_at)}</td>
					<td>{formatBytes(b.size_bytes)}</td>
					<td class="text-sm">{b.vcpus} vCPU · {b.memory_mb} MiB · {b.disk_gb} GB</td>
					<td class="text-sm">{b.job ?? 'a mano'}</td>
					<td class="whitespace-nowrap">
						<button type="button" class="btn" disabled={busy || !b.instance_id} title={b.instance_id ? undefined : 'La VM ya no existe: conviértela en imagen'} onclick={() => restore(b)}>Restaurar</button>
						<button type="button" class="btn" disabled={busy} onclick={() => toImage(b)}>A imagen</button>
						<button type="button" class="btn btn-danger" onclick={() => removeBackup(b)} aria-label="Borrar la copia de {b.instance_name} del {formatTime(b.created_at)}">Borrar</button>
					</td>
				</tr>
			{:else}
				<tr><td colspan="6" class="text-center text-slate-600">{loaded ? 'Todavía no hay copias.' : 'Cargando…'}</td></tr>
			{/each}
		</tbody>
	</table>
	<p class="mt-2 text-xs text-slate-600">Restaurar exige la VM apagada. «A imagen» crea una imagen con ese disco para levantar otra VM, por ejemplo si la original se borró.</p>
</section>

<section class="card table-wrap mt-4" aria-labelledby="jobs-h">
	<h2 id="jobs-h" class="mb-2">Copias programadas</h2>
	<table>
		<thead><tr><th>Nombre</th><th>Cuándo</th><th>VMs</th><th>Guarda</th><th>Última</th><th><span class="sr-only">Acciones</span></th></tr></thead>
		<tbody>
			{#each jobs as j (j.id)}
				<tr class:opacity-60={!j.enabled}>
					<td>{j.name}{#if !j.enabled} <span class="text-xs">(pausada)</span>{/if}</td>
					<td>{j.days.map((d) => DAYS[d]).join(' ')} a las {j.time}</td>
					<td class="text-sm">{j.instances.length ? j.instances.map(vmName).join(', ') : 'todas'}</td>
					<td>{j.keep_last} por VM</td>
					<td>{j.last_run_at ? formatTime(j.last_run_at) : '–'}</td>
					<td class="whitespace-nowrap">
						<button type="button" class="btn" disabled={busy} onclick={() => task('POST', `/api/backup-jobs/${j.id}/run`)}>Ejecutar ahora</button>
						<button type="button" class="btn" onclick={() => edit(j)}>Editar</button>
						<button type="button" class="btn btn-danger" onclick={() => removeJob(j)} aria-label="Borrar la tarea {j.name}">Borrar</button>
					</td>
				</tr>
			{:else}
				<tr><td colspan="6" class="text-center text-slate-600">{loaded ? 'No hay copias programadas.' : 'Cargando…'}</td></tr>
			{/each}
		</tbody>
	</table>

	<form class="mt-4 flex flex-col gap-3 border-t border-slate-700 pt-4" onsubmit={saveJob}>
		<h3 class="font-medium">{editId ? `Editar «${name}»` : 'Nueva copia programada'}</h3>
		<div class="grid gap-3 sm:grid-cols-3">
			<div>
				<label for="jname" class="mb-1 block text-sm font-medium">Nombre</label>
				<input id="jname" class="input" bind:value={name} placeholder="cada-noche" aria-invalid={!!fieldErr.name} />
				{#if fieldErr.name}<p class="mt-1 text-sm text-red-400">{fieldErr.name}</p>{/if}
			</div>
			<div>
				<label for="jtime" class="mb-1 block text-sm font-medium">Hora (del servidor)</label>
				<input id="jtime" type="time" class="input" bind:value={time} aria-invalid={!!fieldErr.time} />
				{#if fieldErr.time}<p class="mt-1 text-sm text-red-400">{fieldErr.time}</p>{/if}
			</div>
			<div>
				<label for="jkeep" class="mb-1 block text-sm font-medium">Copias que guardar por VM</label>
				<input id="jkeep" type="number" min="1" max="365" class="input" bind:value={keep} aria-invalid={!!fieldErr.keep_last} />
				{#if fieldErr.keep_last}<p class="mt-1 text-sm text-red-400">{fieldErr.keep_last}</p>{/if}
			</div>
		</div>
		<fieldset>
			<legend class="mb-1 text-sm font-medium">Días</legend>
			<div class="flex flex-wrap gap-3">
				{#each DAYS as d, i (i)}
					<label class="flex items-center gap-1"><input type="checkbox" checked={days.includes(i)} onchange={() => (days = toggle(days, i))} /> {d}</label>
				{/each}
			</div>
			{#if fieldErr.days}<p class="mt-1 text-sm text-red-400">{fieldErr.days}</p>{/if}
		</fieldset>
		<fieldset>
			<legend class="mb-1 text-sm font-medium">VMs <span class="font-normal text-slate-600">(sin marcar ninguna: todas, también las que crees después)</span></legend>
			<div class="flex flex-wrap gap-3">
				{#each vms as v (v.id)}
					<label class="flex items-center gap-1"><input type="checkbox" bind:group={picked} value={v.id} /> {v.name}</label>
				{:else}
					<span class="text-sm text-slate-600">No hay VMs.</span>
				{/each}
			</div>
			{#if fieldErr.instances}<p class="mt-1 text-sm text-red-400">{fieldErr.instances}</p>{/if}
		</fieldset>
		<label class="flex items-center gap-2"><input type="checkbox" bind:checked={enabled} /> Activa</label>
		<div class="flex gap-2">
			<button class="btn btn-primary">{editId ? 'Guardar' : 'Crear'}</button>
			{#if editId}<button type="button" class="btn" onclick={() => edit(null)}>Cancelar</button>{/if}
		</div>
	</form>
</section>
