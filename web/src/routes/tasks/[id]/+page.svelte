<script lang="ts">
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, errorText, type TaskView } from '#lib/api/client.ts';
	import { formatTime } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let task = $state<TaskView>();
	let error = $state<string | null>(null);
	let timer: ReturnType<typeof setTimeout> | undefined;
	let active = $derived(task?.status === 'running' || task?.status === 'queued');

	async function load() {
		try {
			task = await api<TaskView>('GET', `/api/tasks/${page.params.id}`);
			error = null;
		} catch (e) {
			error = errorText(e);
		}
		if (!task || active) timer = setTimeout(load, 2000);
	}

	async function cancel() {
		try {
			task = await api<TaskView>('POST', `/api/tasks/${page.params.id}/cancel`);
		} catch (e) {
			error = errorText(e);
		}
	}

	onMount(() => {
		load();
		return () => clearTimeout(timer);
	});
</script>

<svelte:head><title>Tarea · Nidal</title></svelte:head>

<p class="mb-2"><a class="link" href="/tasks">← Tareas</a></p>
<ErrorBanner message={error} />
{#if task}
	<h1 class="mb-3">{({ iso_download: 'Descarga de ISO', disk_clone: 'Guardar disco', disk_import: 'Importar disco' } as Record<string, string>)[task.kind] ?? task.kind}</h1>
	<div class="card flex flex-col gap-3">
		<p>
			Estado: <strong>{task.status === 'running' ? 'en curso' : task.status === 'succeeded' ? 'completada' : task.status === 'failed' ? 'fallida' : 'en cola'}</strong>
			· inicio {formatTime(task.started_at ?? task.created_at)} · fin {formatTime(task.finished_at)}
		</p>
		<progress class="w-full" max="100" value={task.progress ?? undefined} aria-label="Progreso de la tarea"></progress>
		{#if task.error}<p role="alert" class="text-red-800">Error: {task.error}</p>{/if}
		{#if active}<div><button type="button" class="btn btn-danger" onclick={cancel}>Cancelar</button></div>{/if}
		<h2>Registro</h2>
		<pre class="max-h-96 overflow-auto rounded bg-slate-900 p-3 text-xs text-slate-100">{task.log || '(vacío)'}</pre>
	</div>
{/if}
