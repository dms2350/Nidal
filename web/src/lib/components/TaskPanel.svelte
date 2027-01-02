<script lang="ts">
	import { api, type EventEntry, type TaskView } from '#lib/api/client.ts';
	import { actionLabel, formatTime, taskLabel, taskStatus, taskTarget } from '#lib/format.ts';
	import { clampHeight, MAX, MIN, panel, savePanel } from '#lib/stores/panel.svelte.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { named } from '#lib/stores/vms.svelte.ts';

	let tasks = $state<TaskView[]>([]);
	let events = $state<EventEntry[]>([]);

	async function load() {
		try {
			if (panel.tab === 'events') events = await api<EventEntry[]>('GET', '/api/events');
			else tasks = (await api<TaskView[]>('GET', '/api/tasks')).slice(0, 50);
		} catch {
			// Se queda lo que había: las páginas ya muestran sus propios errores.
		}
	}

	$effect(() => {
		if (!panel.open) return;
		const tab = panel.tab;
		let timer: ReturnType<typeof setTimeout>;
		let gone = false;
		const round = async () => {
			await load();
			if (gone) return;
			// Mientras haya alguna tarea en curso se consulta cada 2 s; si no, cada 10.
			const busy = tab === 'tasks' && tasks.some((t) => t.status === 'running' || t.status === 'queued');
			timer = setTimeout(round, busy ? 2000 : 10000);
		};
		round();
		return () => {
			gone = true;
			clearTimeout(timer);
		};
	});

	function drag(e: PointerEvent) {
		const bar = e.currentTarget as HTMLElement;
		const [y, h] = [e.clientY, panel.height];
		bar.setPointerCapture(e.pointerId);
		const move = (m: PointerEvent) => (panel.height = clampHeight(h + y - m.clientY));
		bar.addEventListener('pointermove', move);
		bar.addEventListener(
			'lostpointercapture',
			() => {
				bar.removeEventListener('pointermove', move);
				savePanel();
			},
			{ once: true }
		);
	}
	function keys(e: KeyboardEvent) {
		const step = { ArrowUp: 24, ArrowDown: -24 }[e.key];
		if (!step) return;
		e.preventDefault();
		savePanel({ height: clampHeight(panel.height + step) });
	}
	const TABS = [
		['tasks', 'tasks.recent'],
		['events', 'panel.events']
	] as const;
</script>

<!-- Solo en pantallas anchas: en el móvil quitaría demasiado sitio. -->
<section aria-label={t('panel.label')} class="fixed inset-x-0 bottom-0 z-[5] hidden border-t border-slate-200 bg-white text-sm lg:left-[26rem] md:block">
	{#if panel.open}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (un separador que se puede mover sí es interactivo) -->
		<div
			role="separator"
			aria-orientation="horizontal"
			aria-label={t('panel.resize')}
			aria-valuenow={panel.height}
			aria-valuemin={MIN}
			aria-valuemax={MAX}
			tabindex="0"
			class="absolute inset-x-0 -top-1 h-2 cursor-row-resize touch-none hover:bg-sel"
			onpointerdown={drag}
			onkeydown={keys}
		></div>
	{/if}
	<div class="flex h-[33px] items-center gap-1 px-4">
		<button type="button" class="rounded px-1" aria-expanded={panel.open} onclick={() => savePanel({ open: !panel.open })}
			><span aria-hidden="true">{panel.open ? '▾' : '▸'}</span><span class="sr-only">{t('panel.label')}</span></button
		>
		{#each TABS as [id, name] (id)}
			<button
				type="button"
				class="rounded px-2 py-0.5 hover:bg-slate-100 aria-pressed:bg-slate-100 aria-pressed:font-medium"
				aria-pressed={panel.tab === id}
				onclick={() => savePanel({ tab: id, open: true })}>{t(name)}</button
			>
		{/each}
		{#if panel.tab === 'tasks'}<a href="/tasks" class="link ml-auto">{t('tasks.seeAll')}</a>{/if}
	</div>
	{#if panel.open}
		<div class="thin-scroll table-wrap overflow-y-auto" style:height="{panel.height}px">
			<table>
				{#if panel.tab === 'tasks'}
					<thead class="sticky top-0 bg-white"><tr><th>{t('task.start')}</th><th>{t('task.end')}</th><th>{t('task.kind')}</th><th>{t('task.target')}</th><th>{t('col.state')}</th><th>{t('task.user')}</th></tr></thead>
					<tbody>
						{#each tasks as task (task.id)}
							<tr>
								<td>{formatTime(task.started_at ?? task.created_at)}</td>
								<td>{formatTime(task.finished_at)}</td>
								<td><a class="link" href="/tasks/{task.id}">{taskLabel(task.kind)}</a></td>
								<td>{taskTarget(task)}</td>
								<td class={task.status === 'failed' ? 'text-red-700' : ''}>{taskStatus(task.status)}{task.progress != null && task.status === 'running' ? ` (${task.progress} %)` : ''}</td>
								<td>{task.user ?? '–'}</td>
							</tr>
						{:else}
							<tr><td colspan="6" class="text-slate-600">{t('tasks.none')}</td></tr>
						{/each}
					</tbody>
				{:else}
					<thead class="sticky top-0 bg-white"><tr><th>{t('panel.time')}</th><th>{t('col.node')}</th><th>{t('col.machine')}</th><th>{t('panel.action')}</th><th>{t('task.user')}</th><th>{t('panel.result')}</th></tr></thead>
					<tbody>
						{#each events as e (e.id)}
							<tr>
								<td>{formatTime(e.at)}</td>
								<td>{e.node}</td>
								<td><a class="link" href="/vms/{e.instance_id}?tab=historial">{named(e.instance_id, e.instance_name)}</a></td>
								<td>{actionLabel(e.action)}</td>
								<td>{e.user ?? 'Nidal'}</td>
								<td class={e.error ? 'text-red-700' : 'text-slate-600'}>{e.error ? tr(e.error) : t('common.ok')}</td>
							</tr>
						{:else}
							<tr><td colspan="6" class="text-slate-600">{t('panel.noEvents')}</td></tr>
						{/each}
					</tbody>
				{/if}
			</table>
		</div>
	{/if}
</section>
