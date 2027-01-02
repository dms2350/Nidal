<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type Instance, type NodeEntry, type NodeView, type TaskView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import HaRules from '#lib/components/HaRules.svelte';
	import Actions from '#lib/components/Actions.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import { formatTime, vmLabel, taskStatus, taskTarget } from '#lib/format.ts';
	import { canProtect, haStatus } from '#lib/ha.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';

	let nodes = $state.raw<NodeEntry[]>([]);
	let vms = $state.raw<Instance[]>([]);
	let recoveries = $state.raw<TaskView[]>([]);
	let watchdogs = $state.raw<Record<string, NodeView['info']['watchdog']>>({});
	let loaded = $state(false);
	let loadError = $state<string | null>(null);
	let error = $state<string | null>(null);
	let busy = $state(false);
	let chosen = $state('');

	let guarded = $derived(vms.filter((v) => v.ha));
	let free = $derived(vms.filter((v) => canProtect(v) && can('VM.Config', v.id)));

	async function load() {
		try {
			const [n, v, tasks] = await Promise.all([api<NodeEntry[]>('GET', '/api/nodes'), api<Instance[]>('GET', '/api/instances'), api<TaskView[]>('GET', '/api/tasks')]);
			[nodes, vms, recoveries] = [n, v, tasks.filter((x) => x.kind === 'vm_ha_recover')];
			loadError = null;
			loaded = true;
		} catch (e) {
			loadError = errorText(e);
			return;
		}
		// Uno que no contesta no retrasa la página: su watchdog se queda sin saber.
		for (const n of nodes.filter((n) => n.online && n.id !== 'local'))
			api<NodeView>('GET', `/api/nodes/${encodeURIComponent(n.id)}`).then(
				(v) => (watchdogs = { ...watchdogs, [n.id]: v.info.watchdog }),
				() => {}
			);
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});

	async function set(id: string, ha: boolean) {
		busy = true;
		error = null;
		try {
			await api('PATCH', `/api/instances/${id}`, { ha });
			chosen = '';
			await load();
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('nav.ha')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.ha')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('ha.intro')}</p>
<ErrorBanner message={error ?? loadError} />
{#if loaded && nodes.length < 2}<p class="card mt-3 text-sm text-amber-800">{t('ha.oneNode')}</p>{/if}

<section class="card table-wrap mt-3" aria-labelledby="ha-nodes">
	<h2 id="ha-nodes">{t('nav.nodes')}</h2>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('col.state')}</th><th>Watchdog</th><th>{t('ha.guarded')}</th></tr></thead>
		<tbody>
			{#each nodes as n (n.id)}
				{@const w = watchdogs[n.id]}
				<tr>
					<td><StateDot state={n.online ? 'running' : 'error'} text={t(n.online ? 'nodes.online' : 'nodes.offline')} /> <a class="link" href="/nodes/{encodeURIComponent(n.id)}">{n.name}</a></td>
					<td class={['whitespace-normal', !n.online && 'text-red-700']}>{n.id === 'local' ? t('ha.control') : n.online ? '–' : `${t('nodes.downSince')} ${formatTime(n.down_since)}`}</td>
					<td class={['whitespace-normal', w === 'failed' && 'text-red-700']}>{n.online && w ? t(`node.watchdog.${w}`) : '–'}</td>
					<td>{guarded.filter((v) => v.node === n.id).length}</td>
				</tr>
			{:else}
				<tr><td colspan="4" class="text-center text-slate-600">{loadError ? '–' : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

<section class="card table-wrap mt-4" aria-labelledby="ha-vms">
	<h2 id="ha-vms">{t('ha.guarded')}</h2>
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('col.node')}</th><th>{t('ha.ifDown')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
		<tbody>
			{#each guarded as v (v.id)}
				{@const s = haStatus(v, nodes)}
				<tr>
					<td><StateDot state={v.observed_state} /> <a class="link" href="/vms/{v.id}">{vmLabel(v)}</a></td>
					<td>{v.node_name}</td>
					<td class={['text-sm whitespace-normal', s === 'control' && 'text-amber-800', s === 'down' && 'text-red-700']}>{t(`ha.status.${s}`)}</td>
					<td><Actions of={vmLabel(v)} items={[can('VM.Config', v.id) && { icon: 'close', label: t('st.remove'), name: t('nt.removeLabel', { name: v.name }), hint: v.observed_state === 'stopped' ? undefined : t('ha.off'), disabled: busy || v.observed_state !== 'stopped', run: () => set(v.id, false) }]} /></td>
				</tr>
			{:else}
				<tr><td colspan="4" class="text-center text-slate-600">{loadError ? '–' : t(loaded ? 'ha.none' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
	{#if free.length}
		<form
			class="mt-3 flex flex-wrap items-end gap-3"
			onsubmit={(e) => {
				e.preventDefault();
				set(chosen, true);
			}}
		>
			<div>
				<label for="ha-vm" class="block text-sm">{t('ha.add')}</label>
				<select id="ha-vm" class="input" bind:value={chosen} aria-describedby="ha-off">
					<option value=""></option>
					{#each free as v (v.id)}<option value={v.id} disabled={v.observed_state !== 'stopped'}>{vmLabel(v)}</option>{/each}
				</select>
			</div>
			<button class="btn" disabled={busy || !chosen}>{t('ha.protect')}</button>
		</form>
	{/if}
	{#if loaded}<p id="ha-off" class="mt-2 text-xs text-slate-600">{t('ha.needs')}</p>{/if}
</section>

{#if loaded}<HaRules {vms} {nodes} />{/if}

{#if recoveries.length}
	<section class="card table-wrap mt-4" aria-labelledby="ha-rec">
		<h2 id="ha-rec">{t('ha.recoveries')}</h2>
		<table>
			<thead><tr><th>{t('task.start')}</th><th>{t('col.machine')}</th><th>{t('col.state')}</th></tr></thead>
			<tbody>
				{#each recoveries as r (r.id)}
					<tr><td><a class="link" href="/tasks/{r.id}">{formatTime(r.created_at)}</a></td><td>{r.target_name ? taskTarget(r) : r.target_id}</td><td class={['whitespace-normal', r.status === 'failed' && 'text-red-700']}>{r.error ? tr(r.error) : taskStatus(r.status)}</td></tr>
				{/each}
			</tbody>
		</table>
	</section>
{/if}
