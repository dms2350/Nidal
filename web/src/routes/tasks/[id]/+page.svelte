<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, errorText, type TaskView } from '#lib/api/client.ts';
	import { formatTime, taskLabel, taskStatus, taskTarget } from '#lib/format.ts';
	import Actions from '#lib/components/Actions.svelte';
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

	function download() {
		if (!task) return;
		const head = [taskLabel(task.kind), taskTarget(task), taskStatus(task.status), `${formatTime(task.started_at ?? task.created_at)} – ${formatTime(task.finished_at)}`, task.user ?? 'Nidal', tr(task.error ?? '')];
		const a = document.createElement('a');
		a.href = URL.createObjectURL(new Blob([`${head.filter(Boolean).join('\n')}\n\n${tr(task.log ?? '') || t('task.emptyLog')}\n`], { type: 'text/plain' }));
		a.download = `${task.kind}-${task.id.slice(0, 8)}.txt`;
		a.click();
		URL.revokeObjectURL(a.href);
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

<svelte:head><title>{t('task.title')} · Nidal</title></svelte:head>

<p class="mb-2"><a class="link" href="/tasks">← {t('nav.tasks')}</a></p>
<ErrorBanner message={error} />
{#if task}
	<h1 class="mb-3">{taskLabel(task.kind)}{taskTarget(task) !== '–' ? `: ${taskTarget(task)}` : ''}</h1>
	<div class="card flex flex-col gap-3">
		<p>
			{t('col.state')}: <strong>{taskStatus(task.status)}</strong>
			· {t('task.start')} {formatTime(task.started_at ?? task.created_at)} · {t('task.end')} {formatTime(task.finished_at)}
		</p>
		{#if active}<progress class="w-full" max="100" value={task.progress ?? undefined} aria-label={t('task.progressLabel')}></progress>{/if}
		{#if task.error}<p role="alert" class="text-red-800">{t('common.error')}: {tr(task.error)}</p>{/if}
		{#if active}<div><button type="button" class="btn btn-danger" onclick={cancel}>{t('common.cancel')}</button></div>{/if}
		<div class="flex items-center justify-between gap-2">
			<h2>{t('task.log')}</h2>
			<Actions items={[{ icon: 'download', label: t('task.download'), run: download }]} />
		</div>
		<pre class="max-h-96 overflow-auto rounded bg-slate-100 p-3 text-xs">{tr(task.log ?? '') || t('task.emptyLog')}</pre>
	</div>
{/if}
