<script lang="ts">
	import { onMount } from 'svelte';
	import { api, type TaskView } from '#lib/api/client.ts';
	import { formatTime, taskLabel, taskStatus } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let tasks = $state<TaskView[]>([]);
	let open = $state(true);
	let timer: ReturnType<typeof setTimeout> | undefined;

	async function load() {
		try {
			tasks = (await api<TaskView[]>('GET', '/api/tasks')).slice(0, 5);
		} catch {
			// Sin tareas a la vista: la página de tareas ya muestra el error.
		}
		// Mientras haya alguna en curso se consulta cada 2 s; si no, cada 10.
		timer = setTimeout(load, tasks.some((t) => t.status === 'running' || t.status === 'queued') ? 2000 : 10000);
	}

	onMount(() => {
		load();
		return () => clearTimeout(timer);
	});
</script>

<!-- Solo en pantallas anchas: en el móvil quitaría demasiado sitio. -->
<section aria-label={t('tasks.recent')} class="fixed inset-x-0 bottom-0 z-[5] hidden border-t border-slate-200 bg-white text-sm lg:left-[26rem] md:block">
	<div class="flex items-center justify-between px-4 py-1">
		<button type="button" class="font-medium" aria-expanded={open} onclick={() => (open = !open)}>{open ? '▾' : '▸'} {t('tasks.recent')}</button>
		<a href="/tasks" class="link">{t('tasks.seeAll')}</a>
	</div>
	{#if open}
		<div class="max-h-36 overflow-y-auto">
			<table class="w-full">
				<tbody>
					{#each tasks as task (task.id)}
						<tr class="border-t border-slate-100">
							<td class="px-4 py-1"><a class="link" href="/tasks/{task.id}">{taskLabel(task.kind)}</a></td>
							<td class="px-2 py-1">{task.target_name ?? task.target_id ?? '–'}</td>
							<td class="px-2 py-1 {task.status === 'failed' ? 'text-red-700' : ''}">{taskStatus(task.status)}{task.progress != null && task.status === 'running' ? ` (${task.progress} %)` : ''}</td>
							<td class="px-2 py-1 text-slate-600">{formatTime(task.started_at ?? task.created_at)}</td>
							<td class="px-4 py-1 text-slate-600">{task.user ?? '–'}</td>
						</tr>
					{:else}
						<tr><td class="px-4 py-1 text-slate-600">{t('tasks.none')}</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/if}
</section>
