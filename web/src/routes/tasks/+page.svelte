<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { page } from '$app/state';
	import { api, errorText, type TaskView } from '#lib/api/client.ts';
	import { untrack } from 'svelte';
	import { formatTime, TASK_KINDS, taskLabel, taskStatus, taskTarget } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let tasks = $state<TaskView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let timer: ReturnType<typeof setTimeout> | undefined;

	let since = $state('');
	let until = $state('');
	let kind = $state('');
	let status = $state('');
	let user = $state('');
	let vm = $state('');
	const LIMIT = 200;
	const seconds = (local: string) => Math.floor(new Date(local).getTime() / 1000);
	let query = $derived.by(() => {
		const q = new URLSearchParams({ limit: String(LIMIT) });
		const node = page.url.searchParams.get('node');
		if (node) q.set('node', node);
		if (since) q.set('since', String(seconds(since)));
		// El campo llega al minuto: ese minuto entra entero.
		if (until) q.set('until', String(seconds(until) + 59));
		for (const [k, v] of Object.entries({ kind, status, user: user.trim(), vm: vm.trim() })) if (v) q.set(k, v);
		return q.toString();
	});
	let filtered = $derived(!!(since || until || kind || status || user.trim() || vm.trim()));

	$effect(() => {
		const path = `/api/tasks?${query}`;
		let stale = false;
		const load = async () => {
			try {
				const list = await api<TaskView[]>('GET', path);
				if (stale) return;
				tasks = list;
				error = null;
			} catch (e) {
				if (stale) return;
				tasks = [];
				error = errorText(e);
			}
			loaded = true;
			// Mientras haya alguna en curso se consulta cada 2 s; si no, cada 10.
			timer = setTimeout(load, tasks.some((t) => t.status === 'running' || t.status === 'queued') ? 2000 : 10000);
		};
		// Se espera a que se deje de escribir.
		timer = setTimeout(load, untrack(() => loaded) ? 300 : 0);
		return () => {
			stale = true;
			clearTimeout(timer);
		};
	});
</script>

<svelte:head><title>{t('nav.tasks')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.tasks')}</h1>
<ErrorBanner message={error} />
<form class="card flex flex-wrap items-end gap-3" aria-label={t('tasks.filter')} onsubmit={(e) => e.preventDefault()}>
	<div><label for="t-since" class="block text-sm">{t('hist.since')}</label><input id="t-since" class="input" type="datetime-local" bind:value={since} /></div>
	<div><label for="t-until" class="block text-sm">{t('hist.until')}</label><input id="t-until" class="input" type="datetime-local" bind:value={until} /></div>
	<div>
		<label for="t-kind" class="block text-sm">{t('task.kind')}</label>
		<select id="t-kind" class="input" bind:value={kind}><option value="">{t('tasks.any')}</option>{#each TASK_KINDS as k (k)}<option value={k}>{taskLabel(k)}</option>{/each}</select>
	</div>
	<div>
		<label for="t-status" class="block text-sm">{t('col.state')}</label>
		<select id="t-status" class="input" bind:value={status}><option value="">{t('tasks.any')}</option>{#each ['running', 'succeeded', 'failed', 'queued'] as s (s)}<option value={s}>{taskStatus(s)}</option>{/each}</select>
	</div>
	<div><label for="t-user" class="block text-sm">{t('task.user')}</label><input id="t-user" class="input w-32" bind:value={user} autocomplete="off" /></div>
	<div><label for="t-vm" class="block text-sm">{t('col.machine')}</label><input id="t-vm" class="input w-32" bind:value={vm} placeholder={t('tasks.vmPh')} autocomplete="off" /></div>
	{#if filtered}<button type="button" class="btn btn-sm" onclick={() => (since = until = kind = status = user = vm = '')}>{t('tasks.clear')}</button>{/if}
</form>
<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('task.kind')}</th><th>{t('task.target')}</th><th>{t('col.state')}</th><th>{t('task.progress')}</th><th>{t('task.start')}</th><th>{t('task.end')}</th><th>{t('task.user')}</th></tr></thead>
		<tbody>
			{#each tasks as task (task.id)}
				<tr>
					<td><a class="link" href="/tasks/{task.id}">{taskLabel(task.kind)}</a></td>
					<td>{taskTarget(task)}</td>
					<td class={['whitespace-normal', task.status === 'failed' && 'text-red-700']}>{taskStatus(task.status)}{task.error ? ` (${tr(task.error)})` : ''}</td>
					<td>{task.progress != null ? `${task.progress} %` : '–'}</td>
					<td>{formatTime(task.started_at ?? task.created_at)}</td>
					<td>{formatTime(task.finished_at)}</td>
					<td>{task.user ?? '–'}</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{#if loaded && filtered}{t('tasks.noMatch')}{:else if loaded}{t('tasks.none')} <a class="link" href="/images">{t('task.downloadIso')}</a> {t('task.or')} <a class="link" href="/vms/new">{t('task.createVm')}</a>.{:else}{t('layout.loading')}{/if}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
{#if tasks.length === LIMIT}<p class="mt-2 text-xs text-slate-600">{t('tasks.limit', { n: LIMIT })}</p>{/if}
