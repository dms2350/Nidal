<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, errorText, type TaskView } from '#lib/api/client.ts';
	import { formatTime, taskLabel, taskStatus } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let tasks = $state<TaskView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let timer: ReturnType<typeof setTimeout> | undefined;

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

<svelte:head><title>{t('nav.tasks')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.tasks')}</h1>
<ErrorBanner message={error} />
<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('task.kind')}</th><th>{t('task.target')}</th><th>{t('col.state')}</th><th>{t('task.progress')}</th><th>{t('task.start')}</th><th>{t('task.end')}</th><th>{t('task.user')}</th></tr></thead>
		<tbody>
			{#each tasks as task (task.id)}
				<tr>
					<td><a class="link" href="/tasks/{task.id}">{taskLabel(task.kind)}</a></td>
					<td>{task.target_name ?? task.target_id ?? '–'}</td>
					<td>{taskStatus(task.status)}{task.error ? ` (${task.error})` : ''}</td>
					<td>{task.progress != null ? `${task.progress} %` : '–'}</td>
					<td>{formatTime(task.started_at ?? task.created_at)}</td>
					<td>{formatTime(task.finished_at)}</td>
					<td>{task.user ?? '–'}</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{#if loaded}{t('tasks.none')} <a class="link" href="/images">{t('task.downloadIso')}</a> {t('task.or')} <a class="link" href="/vms/new">{t('task.createVm')}</a>.{:else}{t('layout.loading')}{/if}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
