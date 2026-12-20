<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type TaskView } from '#lib/api/client.ts';
	import { formatTime } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let tasks = $state<TaskView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let timer: ReturnType<typeof setTimeout> | undefined;

	const KINDS: Record<string, string> = { iso_download: 'Descarga de ISO', disk_clone: 'Guardar disco', disk_import: 'Importar disco' };
	const STATUS: Record<string, string> = { queued: 'En cola', running: 'En curso', succeeded: 'Completada', failed: 'Fallida' };

	async function load() {
		try {
			tasks = await api<TaskView[]>('GET', '/api/tasks');
			error = null;
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
		// Mientras haya alguna en curso se consulta cada 2 s; si no, cada 10.
		timer = setTimeout(load, tasks.some((t) => t.status === 'running' || t.status === 'queued') ? 2000 : 10000);
	}

	onMount(() => {
		load();
		return () => clearTimeout(timer);
	});
</script>

<svelte:head><title>Tareas · Nidal</title></svelte:head>

<h1 class="mb-4">Tareas</h1>
<ErrorBanner message={error} />
<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>Tipo</th><th>Objetivo</th><th>Estado</th><th>Progreso</th><th>Inicio</th><th>Fin</th><th>Usuario</th></tr></thead>
		<tbody>
			{#each tasks as t (t.id)}
				<tr>
					<td><a class="link" href="/tasks/{t.id}">{KINDS[t.kind] ?? t.kind}</a></td>
					<td>{t.target_id ?? '–'}</td>
					<td>{STATUS[t.status] ?? t.status}{t.error ? ` (${t.error})` : ''}</td>
					<td>{t.progress != null ? `${t.progress} %` : '–'}</td>
					<td>{formatTime(t.started_at ?? t.created_at)}</td>
					<td>{formatTime(t.finished_at)}</td>
					<td>{t.user ?? '–'}</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{#if loaded}Todavía no hay tareas. <a class="link" href="/images">Descarga una ISO</a> o <a class="link" href="/vms/new">crea una VM</a>.{:else}Cargando…{/if}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
