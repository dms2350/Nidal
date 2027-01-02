<script lang="ts">
	import { api, errorText, type InstanceEvent } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { ACTIONS, actionLabel, formatMs, formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';

	let { id }: { id: string } = $props();

	let events = $state.raw<InstanceEvent[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	const NONE = { since: '', until: '', action: '', user: '', failed: '' };
	let filter = $state({ ...NONE });
	const seconds = (local: string) => String(Math.floor(new Date(local).getTime() / 1000));
	let query = $derived.by(() => {
		const q = new URLSearchParams();
		if (filter.since) q.set('since', seconds(filter.since));
		// El campo llega al minuto: ese minuto entra entero.
		if (filter.until) q.set('until', String(Number(seconds(filter.until)) + 59));
		if (filter.action) q.set('action', filter.action);
		if (filter.user.trim()) q.set('user', filter.user.trim());
		if (filter.failed) q.set('failed', filter.failed);
		return q.toString();
	});

	$effect(() => {
		const path = `/api/instances/${id}/events?${query}`;
		let stale = false;
		const load = async () => {
			try {
				const list = await api<InstanceEvent[]>('GET', path);
				if (stale) return;
				events = list;
				loaded = true;
				error = null;
			} catch (e) {
				if (!stale) error = errorText(e);
			}
		};
		// Al escribir un nombre, una petición y no una por letra.
		const first = setTimeout(load, 200);
		const timer = setInterval(load, 5000);
		return () => {
			stale = true;
			clearTimeout(first);
			clearInterval(timer);
		};
	});
</script>

<section class="card mt-4" aria-label={t('tab.history')}>
	<h2>{t('tab.history')}</h2>
	<ErrorBanner message={error} />
	<form class="mt-2 flex flex-wrap items-end gap-3" onsubmit={(e) => e.preventDefault()}>
		<div>
			<label for="h-since" class="block text-sm">{t('hist.since')}</label>
			<input id="h-since" class="input" type="datetime-local" bind:value={filter.since} />
		</div>
		<div>
			<label for="h-until" class="block text-sm">{t('hist.until')}</label>
			<input id="h-until" class="input" type="datetime-local" bind:value={filter.until} />
		</div>
		<div>
			<label for="h-action" class="block text-sm">{t('vmd.action')}</label>
			<select id="h-action" class="input" bind:value={filter.action}>
				<option value="">{t('hist.any')}</option>
				{#each ACTIONS as a (a)}<option value={a}>{actionLabel(a)}</option>{/each}
			</select>
		</div>
		<div>
			<label for="h-user" class="block text-sm">{t('vmd.who')}</label>
			<input id="h-user" class="input w-32" maxlength="32" autocomplete="off" bind:value={filter.user} />
		</div>
		<div>
			<label for="h-result" class="block text-sm">{t('vmd.result')}</label>
			<select id="h-result" class="input" bind:value={filter.failed}>
				<option value="">{t('hist.anyResult')}</option>
				<option value="false">{t('common.ok')}</option>
				<option value="true">{t('hist.failed')}</option>
			</select>
		</div>
		<button type="button" class="btn btn-sm" disabled={!query} onclick={() => (filter = { ...NONE })}>{t('hist.clear')}</button>
	</form>
	{#if events.length}
		<div class="mt-3 overflow-x-auto">
			<table class="w-full text-left text-sm">
				<thead class="text-slate-600">
					<tr><th class="py-1 pr-4 font-normal">{t('bk.when')}</th><th class="py-1 pr-4 font-normal">{t('hist.took')}</th><th class="py-1 pr-4 font-normal">{t('vmd.action')}</th><th class="py-1 pr-4 font-normal">{t('vmd.who')}</th><th class="py-1 font-normal">{t('vmd.result')}</th></tr>
				</thead>
				<tbody>
					{#each events as e, i (i)}
						<tr class="border-t border-slate-100">
							<td class="py-1 pr-4 whitespace-nowrap">{formatTime(e.at)}</td>
							<td class="py-1 pr-4 whitespace-nowrap">{formatMs(e.ms)}</td>
							<td class="py-1 pr-4">
								{#if e.task_id}<a class="link" href="/tasks/{e.task_id}" aria-label={t('hist.openTask', { action: actionLabel(e.action) })}>{actionLabel(e.action)}</a>{:else}{actionLabel(e.action)}{/if}
							</td>
							<td class="py-1 pr-4">{e.user ?? 'Nidal'}</td>
							<td class="py-1">{#if e.error}<span class="text-red-800">{tr(e.error)}</span>{:else}{t('common.ok')}{/if}</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
		{#if events.length === 100}<p class="mt-2 text-xs text-slate-600">{t('hist.limit')}</p>{/if}
	{:else if loaded}
		<p class="mt-3 text-sm text-slate-600">{t(query ? 'hist.none' : 'vmd.noEvents')}</p>
	{/if}
</section>
