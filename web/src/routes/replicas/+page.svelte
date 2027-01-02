<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type Instance, type NodeEntry, type Replica } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatBytes, formatMs, formatTime, vmLabel } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { tr } from '#lib/i18n/messages.ts';
	import { can } from '#lib/session.svelte.ts';
	import { named } from '#lib/stores/vms.svelte.ts';
	import { page } from '$app/state';

	let replicas = $state.raw<Replica[]>([]);
	let nodes = $state.raw<NodeEntry[]>([]);
	let vms = $state.raw<Instance[]>([]);
	let loaded = $state(false);
	let loadError = $state<string | null>(null);
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Réplica que se está editando, en el mismo formulario.
	let editing = $state<Replica | null>(null);
	let form = $state<HTMLFormElement>();
	let vm = $state('');
	let node = $state('');
	let every = $state(15);
	let enabled = $state(true);
	let comment = $state('');
	let limit = $state<number | null>(null);
	let fieldErr = $state<Record<string, string>>({});

	// Desde el menú de un nodo, las que salen de él o llegan a él.
	let onNode = $derived(page.url.searchParams.get('node'));
	let listed = $derived(onNode ? replicas.filter((r) => r.source === onNode || r.node_id === onNode) : replicas);
	let free = $derived(vms.filter((v) => v.store === 'local' && (!onNode || v.node === onNode) && !v.template && !replicas.some((r) => r.instance_id === v.id)));
	let targets = $derived(nodes.filter((n) => n.id !== vms.find((v) => v.id === vm)?.node));

	async function load() {
		try {
			[replicas, nodes, vms] = await Promise.all([api<Replica[]>('GET', '/api/replicas'), api<NodeEntry[]>('GET', '/api/nodes'), api<Instance[]>('GET', '/api/instances')]);
			loadError = null;
			loaded = true;
		} catch (e) {
			loadError = errorText(e);
		}
	}
	onMount(() => {
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});

	function edit(x: Replica | null) {
		editing = x;
		vm = node = '';
		every = x?.every_min ?? 15;
		enabled = x?.enabled ?? true;
		comment = x?.comment ?? '';
		limit = x?.limit_mib ?? null;
		fieldErr = {};
		if (x) form?.scrollIntoView({ block: 'nearest' });
	}

	async function act(f: () => Promise<unknown>) {
		error = null;
		fieldErr = {};
		busy = true;
		try {
			await f();
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	function save(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			const body = { every_min: every, enabled, comment, limit_mib: limit };
			if (editing) await api('PUT', `/api/replicas/${editing.instance_id}`, body);
			else await api('POST', '/api/replicas', { ...body, instance_id: vm, node_id: node });
			edit(null);
		});
	}

	function remove(x: Replica) {
		if (!confirm(t('rep.confirm', { name: named(x.instance_id, x.instance_name), node: x.node_name }))) return;
		act(async () => {
			await api('DELETE', `/api/replicas/${x.instance_id}`);
			if (editing?.instance_id === x.instance_id) edit(null);
		});
	}

	function start(x: Replica) {
		if (!confirm(t('rep.startConfirm', { name: named(x.instance_id, x.instance_name), node: x.node_name, source: x.source_name, at: formatTime(x.last_ok_at) }))) return;
		act(() => api('POST', `/api/replicas/${x.instance_id}/start`));
	}
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-800">{fieldErr[field]}</p>{/if}
{/snippet}

<svelte:head><title>{t('nav.replicas')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.replicas')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('rep.intro')}</p>
<ErrorBanner message={error ?? loadError} />
{#if loaded && nodes.length < 2}<p class="card mt-3 text-sm text-amber-800">{t('rep.oneNode')}</p>{/if}

<section class="card table-wrap mt-3" aria-label={t('nav.replicas')}>
	<table>
		<thead><tr><th>{t('col.machine')}</th><th>{t('rep.from')}</th><th>{t('rep.to')}</th><th>{t('rep.every')}</th><th>{t('rep.last')}</th><th>{t('rep.sent')}</th><th>{t('col.state')}</th>{#if can('Sys.Modify')}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each listed as x (x.instance_id)}
				<tr class={[!x.enabled && 'opacity-60']}>
					<td><a class="link" href="/vms/{x.instance_id}">{named(x.instance_id, x.instance_name)}</a>{#if x.comment}<div class="text-xs whitespace-normal text-slate-600">{x.comment}</div>{/if}</td>
					<td>{x.source_name}</td>
					<td>{x.node_name}</td>
					<td>{t('rep.minutes', { n: x.every_min })}</td>
					<td>{x.last_ok_at ? formatTime(x.last_ok_at) : t('rep.never')}</td>
					<td>{x.bytes == null ? '–' : x.bytes === 0 ? t('rep.same') : `${formatBytes(x.bytes)} · ${formatMs(x.took_ms)}`}</td>
					<td class={['whitespace-normal', x.error && !x.running && 'text-red-700']}>{x.running ? t('rep.running') : x.can_start ? t('rep.down') : x.error ? tr(x.error) : t(!x.enabled ? 'ha.rule.off' : x.last_ok_at ? 'common.ok' : 'rep.waiting')}</td>
					{#if can('Sys.Modify')}
						<td>
							<Actions
								of={named(x.instance_id, x.instance_name)}
								items={[
									x.can_start && { icon: 'play', label: t('rep.start'), name: t('rep.startLabel', { name: named(x.instance_id, x.instance_name) }), disabled: busy || x.running, run: () => start(x) },
									{ icon: 'copy', label: t('rep.run'), name: t('rep.runLabel', { name: named(x.instance_id, x.instance_name) }), disabled: busy || x.running, run: () => act(() => api('POST', `/api/replicas/${x.instance_id}/run`)) },
									{ icon: 'edit', label: t('common.edit'), name: t('nt.editLabel', { name: named(x.instance_id, x.instance_name) }), run: () => edit(x) },
									{ icon: 'trash', label: t('st.remove'), name: t('nt.removeLabel', { name: named(x.instance_id, x.instance_name) }), danger: true, disabled: busy, run: () => remove(x) }
								]}
							/>
						</td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="8" class="text-center text-slate-600">{loadError ? '–' : t(loaded ? 'rep.none' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

{#if can('Sys.Modify') && (editing || nodes.length > 1)}
	<form class="card mt-4 grid gap-3 sm:grid-cols-3" bind:this={form} onsubmit={save}>
		<h2 class="sm:col-span-3">{editing ? t('nt.editLabel', { name: named(editing.instance_id, editing.instance_name) }) : t('rep.add')}</h2>
		{#if !editing}
			<div>
				<label for="rvm" class="mb-1 block text-sm font-medium">{t('col.machine')}</label>
				<select id="rvm" class="input" bind:value={vm} required aria-describedby="rvm-help">{#each free as v (v.id)}<option value={v.id}>{vmLabel(v)} · {v.node_name}</option>{/each}</select>
				<p id="rvm-help" class="mt-1 text-xs text-slate-600">{t('rep.vmHelp')}</p>
			</div>
			<div>
				<label for="rnode" class="mb-1 block text-sm font-medium">{t('rep.to')}</label>
				<select id="rnode" class="input" bind:value={node} required>{#each targets as n (n.id)}<option value={n.id}>{n.name}</option>{/each}</select>
			</div>
		{/if}
		<div>
			<label for="revery" class="mb-1 block text-sm font-medium">{t('rep.everyMin')}</label>
			<input id="revery" class="input" type="number" min="5" max="10080" required bind:value={every} aria-invalid={!!fieldErr.every_min} />
			{@render problem('every_min')}
		</div>
		<div>
			<label for="rlimit" class="mb-1 block text-sm font-medium">{t('limit.task')}</label>
			<input id="rlimit" type="number" min="0" max="100000" class="input" placeholder={t('limit.asCenter')} bind:value={limit} aria-describedby="rlimit-help" aria-invalid={!!fieldErr.limit_mib} />
			<p id="rlimit-help" class="mt-1 text-xs text-slate-600">{t('limit.help')}</p>
			{@render problem('limit_mib')}
		</div>
		<div class="sm:col-span-3">
			<label for="rcomment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
			<input id="rcomment" class="input" bind:value={comment} maxlength="200" aria-invalid={!!fieldErr.comment} />
			{@render problem('comment')}
		</div>
		<label class="flex items-center gap-2 sm:col-span-3"><input type="checkbox" bind:checked={enabled} /> {t('ha.rule.enabled')}</label>
		<div class="flex gap-2 sm:col-span-3">
			<button class="btn btn-primary" disabled={busy}>{t(editing ? 'common.save' : 'rep.add')}</button>
			{#if editing}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
		</div>
	</form>
{/if}
