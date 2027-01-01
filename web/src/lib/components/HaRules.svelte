<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type HaRule, type Instance, type NodeEntry } from '#lib/api/client.ts';
	import Actions from './Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { vmLabel } from '#lib/format.ts';

	let { vms, nodes }: { vms: Instance[]; nodes: NodeEntry[] } = $props();

	const KINDS = ['nodes', 'together', 'separate'] as const;

	let rules = $state.raw<HaRule[]>([]);
	let loaded = $state(false);
	let loadError = $state<string | null>(null);
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Regla que se está editando, en el mismo formulario.
	let editing = $state<HaRule | null>(null);
	let form = $state<HTMLFormElement>();
	let name = $state('');
	let kind = $state<HaRule['kind']>('nodes');
	let inVms = $state<string[]>([]);
	let inNodes = $state<string[]>([]);
	let strict = $state(false);
	let enabled = $state(true);
	let comment = $state('');
	let fieldErr = $state<Record<string, string>>({});

	const names = (ids: string[], all: { id: string; name: string }[]) => ids.map((id) => all.find((x) => x.id === id)?.name ?? id).join(', ');

	async function load() {
		try {
			rules = await api<HaRule[]>('GET', '/api/ha-rules');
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

	function edit(x: HaRule | null) {
		editing = x;
		name = x?.name ?? '';
		kind = x?.kind ?? 'nodes';
		inVms = [...(x?.vms ?? [])];
		inNodes = [...(x?.nodes ?? [])];
		strict = x?.strict ?? false;
		enabled = x?.enabled ?? true;
		comment = x?.comment ?? '';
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
			const body = { name, kind, vms: inVms, nodes: inNodes, strict, enabled, comment };
			if (editing) await api('PUT', `/api/ha-rules/${editing.id}`, body);
			else await api('POST', '/api/ha-rules', body);
			edit(null);
		});
	}

	function remove(x: HaRule) {
		if (!confirm(t('ha.rule.confirm', { name: x.name }))) return;
		act(async () => {
			await api('DELETE', `/api/ha-rules/${x.id}`);
			if (editing?.id === x.id) edit(null);
		});
	}
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-800">{fieldErr[field]}</p>{/if}
{/snippet}

<section class="card table-wrap mt-4" aria-labelledby="ha-rules">
	<h2 id="ha-rules">{t('ha.rules')}</h2>
	<p class="mb-2 text-sm text-slate-600">{t('ha.rules.intro')}</p>
	<ErrorBanner message={error ?? loadError} />
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('bk.kind')}</th><th>{t('col.machines')}</th><th>{t('nav.nodes')}</th><th>{t('ha.rule.strict')}</th><th>{t('col.state')}</th><th>{t('nt.comment')}</th>{#if can('Sys.Modify')}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each rules as x (x.id)}
				<tr class={[!x.enabled && 'opacity-60']}>
					<td>{x.name}</td>
					<td>{t(`ha.rule.${x.kind}`)}</td>
					<td class="whitespace-normal">{names(x.vms, vms) || '–'}</td>
					<td class="whitespace-normal">{names(x.nodes, nodes) || '–'}</td>
					<td>{t(x.strict ? 'common.yes' : 'common.no')}</td>
					<td class={['whitespace-normal', x.enabled && !x.ok && 'text-amber-800']}>{t(!x.enabled ? 'ha.rule.off' : x.ok ? 'common.ok' : 'ha.rule.broken')}</td>
					<td class="text-sm whitespace-normal">{x.comment}</td>
					{#if can('Sys.Modify')}
						<td>
							<Actions
								of={x.name}
								items={[
									{ icon: 'edit', label: t('common.edit'), name: t('nt.editLabel', { name: x.name }), run: () => edit(x) },
									{ icon: 'trash', label: t('st.remove'), name: t('nt.removeLabel', { name: x.name }), danger: true, disabled: busy, run: () => remove(x) }
								]}
							/>
						</td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="8" class="text-center text-slate-600">{loadError ? '–' : t(loaded ? 'ha.rules.none' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>

{#if can('Sys.Modify')}
	<form class="card mt-4 grid gap-3 sm:grid-cols-3" bind:this={form} onsubmit={save}>
		<h2 class="sm:col-span-3">{editing ? t('nt.editLabel', { name: editing.name }) : t('ha.rule.add')}</h2>
		<div>
			<label for="rkind" class="mb-1 block text-sm font-medium">{t('bk.kind')}</label>
			<select id="rkind" class="input" bind:value={kind}>{#each KINDS as k (k)}<option value={k}>{t(`ha.rule.${k}`)}</option>{/each}</select>
		</div>
		<div>
			<label for="rname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
			<input id="rname" class="input" bind:value={name} maxlength="64" aria-invalid={!!fieldErr.name} />
			{@render problem('name')}
		</div>
		<div>
			<label for="rcomment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
			<input id="rcomment" class="input" bind:value={comment} maxlength="200" aria-invalid={!!fieldErr.comment} />
			{@render problem('comment')}
		</div>
		<fieldset class="sm:col-span-3">
			<legend class="mb-1 text-sm font-medium">{t('col.machines')}</legend>
			<div class="flex max-h-40 flex-wrap gap-3 overflow-y-auto">
				{#each vms.filter((v) => !v.template || inVms.includes(v.id)) as v (v.id)}<label class="flex items-center gap-1"><input type="checkbox" bind:group={inVms} value={v.id} /> {vmLabel(v)}</label>{/each}
			</div>
			{@render problem('vms')}
		</fieldset>
		{#if kind === 'nodes'}
			<fieldset class="sm:col-span-3">
				<legend class="mb-1 text-sm font-medium">{t('nav.nodes')}</legend>
				<div class="flex flex-wrap gap-3">
					{#each nodes as n (n.id)}<label class="flex items-center gap-1"><input type="checkbox" bind:group={inNodes} value={n.id} /> {n.name}</label>{/each}
				</div>
				{@render problem('nodes')}
			</fieldset>
		{/if}
		<div class="sm:col-span-3">
			<label class="flex items-center gap-2"><input type="checkbox" bind:checked={strict} aria-describedby="rstrict" /> {t('ha.rule.strict')}</label>
			<p id="rstrict" class="mt-1 text-xs text-slate-600">{t('ha.rule.strictHelp')}</p>
		</div>
		<label class="flex items-center gap-2 sm:col-span-3"><input type="checkbox" bind:checked={enabled} /> {t('ha.rule.enabled')}</label>
		<div class="flex gap-2 sm:col-span-3">
			<button class="btn btn-primary" disabled={busy}>{t(editing ? 'common.save' : 'ha.rule.add')}</button>
			{#if editing}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
		</div>
	</form>
{/if}
