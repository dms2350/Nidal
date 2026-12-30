<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type FirewallGroup, type FirewallList, type FirewallRule } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import RulesTable from '#lib/components/RulesTable.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let groups = $state.raw<FirewallGroup[]>([]);
	let lists = $state.raw<FirewallList[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	/** Lo que se edita; `isNew` si aún no existe. */
	type Edit = { isNew: boolean; name: string; comment: string };
	let group = $state<(Edit & { rules: FirewallRule[] }) | null>(null);
	let list = $state<(Edit & { addresses: string }) | null>(null);
	let formErr = $state<string | null>(null);

	let editable = $derived(can('Sys.Modify'));

	async function load() {
		try {
			[groups, lists] = await Promise.all([
				api<FirewallGroup[]>('GET', '/api/firewall/groups'),
				api<FirewallList[]>('GET', '/api/firewall/lists')
			]);
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	function editGroup(g?: FirewallGroup) {
		list = null;
		formErr = null;
		group = { isNew: !g, name: g?.name ?? '', comment: g?.comment ?? '', rules: structuredClone(g?.rules ?? []) };
	}

	function editList(l?: FirewallList) {
		group = null;
		formErr = null;
		list = { isNew: !l, name: l?.name ?? '', comment: l?.comment ?? '', addresses: l?.addresses.join('\n') ?? '' };
	}

	async function save(e: SubmitEvent, path: string, what: Edit, taken: { name: string }[], body: object) {
		e.preventDefault();
		const name = what.name.trim();
		// Guardar con un nombre que ya existe lo cambiaría.
		if (what.isNew && taken.some((x) => x.name === name)) {
			formErr = t('fwg.taken', { name });
			return;
		}
		busy = true;
		formErr = null;
		try {
			await api('PUT', `/api/firewall/${path}/${encodeURIComponent(name)}`, { comment: what.comment, ...body });
			group = list = null;
			await load();
		} catch (e) {
			formErr = e instanceof ApiError && e.fields.length ? e.fields.map((f) => f.message).join('. ') : errorText(e);
		}
		busy = false;
	}

	async function remove(path: string, name: string) {
		if (!confirm(t('fwg.confirmDelete', { name }))) return;
		busy = true;
		error = null;
		try {
			await api('DELETE', `/api/firewall/${path}/${encodeURIComponent(name)}`);
			await load();
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	/** Regla en una línea: «Permitir TCP 22 de @oficina». */
	function brief(r: FirewallRule): string {
		const addr = r.direction === 'out' ? r.dest : r.source;
		return [
			t(r.direction === 'out' ? 'vmd.dirOut' : 'vmd.dirIn') + ':',
			t(r.action === 'accept' ? 'vmd.allow' : 'vmd.block'),
			r.proto === 'any' ? t('vmd.anyProto') : r.proto.toUpperCase(),
			r.port,
			addr && `(${addr})`,
			!r.enabled && `· ${t('nt.off')}`
		].filter(Boolean).join(' ');
	}
</script>

{#snippet nameAndComment(what: Edit)}
	<div>
		<label for="fg-name" class="mb-1 block text-sm font-medium">{t('users.fullName')}</label>
		<input id="fg-name" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" disabled={!what.isNew} bind:value={what.name} aria-describedby="fg-name-help" />
		<p id="fg-name-help" class="mt-1 text-xs text-slate-600">{t('fwg.nameHelp')}</p>
	</div>
	<div>
		<label for="fg-comment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
		<input id="fg-comment" class="input" maxlength="200" bind:value={what.comment} />
	</div>
{/snippet}

{#snippet buttons(cancel: () => void)}
	{#if formErr}<p role="alert" class="text-sm text-red-400">{formErr}</p>{/if}
	<div class="flex gap-2">
		<button class="btn btn-primary" disabled={busy}>{t('vmd.saveApply')}</button>
		<button type="button" class="btn" onclick={cancel}>{t('common.cancel')}</button>
	</div>
{/snippet}

{#snippet actions(name: string, edit: () => void, path: string)}
	{#if editable}
		<div class="flex justify-end gap-1">
			<button type="button" class="btn btn-sm" aria-label={t('nt.editLabel', { name })} onclick={edit}>{t('common.edit')}</button>
			<button type="button" class="btn btn-sm btn-danger" disabled={busy} aria-label={t('fwg.deleteLabel', { name })} onclick={() => remove(path, name)}>{t('common.delete')}</button>
		</div>
	{/if}
{/snippet}

<svelte:head><title>{t('nav.fwGroups')} · Nidal</title></svelte:head>

<h1 class="mb-3">{t('nav.fwGroups')}</h1>
<ErrorBanner message={error} />

<section class="card mt-3" aria-labelledby="fg-h">
	<h2 id="fg-h">{t('fwg.title')}</h2>
	<p class="text-sm text-slate-600">{t('fwg.intro')}</p>
	<div class="table-wrap mt-2">
		<table>
			<thead><tr><th>{t('users.fullName')}</th><th>{t('fwg.rules')}</th><th>{t('fwg.uses')}</th><th>{t('nt.comment')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				{#each groups as g (g.name)}
					<tr>
						<td class="align-top">{g.name}</td>
						<td class="text-sm whitespace-normal">{#each g.rules as r, i (i)}<div>{brief(r)}</div>{:else}–{/each}</td>
						<td class="align-top">{g.uses}</td>
						<td class="align-top text-sm whitespace-normal">{g.comment}</td>
						<td class="align-top">{@render actions(g.name, () => editGroup(g), 'groups')}</td>
					</tr>
				{:else}
					<tr><td colspan="5" class="text-center text-slate-600">{error || loaded ? '–' : t('layout.loading')}</td></tr>
				{/each}
			</tbody>
		</table>
	</div>
	{#if group}
		<form class="mt-4 grid gap-3" onsubmit={(e) => group && save(e, 'groups', group, groups, { rules: group.rules })}>
			<h3 class="font-medium">{group.isNew ? t('fwg.newGroup') : t('nt.editLabel', { name: group.name })}</h3>
			<div class="grid gap-3 sm:grid-cols-2">{@render nameAndComment(group)}</div>
			<div><RulesTable bind:rules={group.rules} {lists} /></div>
			{@render buttons(() => (group = null))}
		</form>
	{:else if editable}
		<button type="button" class="btn mt-3" disabled={!loaded} onclick={() => editGroup()}>{t('fwg.newGroup')}</button>
	{/if}
</section>

<section class="card mt-3" aria-labelledby="fl-h">
	<h2 id="fl-h">{t('fwl.title')}</h2>
	<p class="text-sm text-slate-600">{t('fwl.intro')} <code>@oficina</code>.</p>
	<div class="table-wrap mt-2">
		<table>
			<thead><tr><th>{t('users.fullName')}</th><th>{t('fwl.addresses')}</th><th>{t('fwg.uses')}</th><th>{t('nt.comment')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				{#each lists as l (l.name)}
					<tr>
						<td class="align-top">@{l.name}</td>
						<td class="text-sm whitespace-normal">{l.addresses.join(', ')}</td>
						<td class="align-top">{l.uses}</td>
						<td class="align-top text-sm whitespace-normal">{l.comment}</td>
						<td class="align-top">{@render actions(l.name, () => editList(l), 'lists')}</td>
					</tr>
				{:else}
					<tr><td colspan="5" class="text-center text-slate-600">{error || loaded ? '–' : t('layout.loading')}</td></tr>
				{/each}
			</tbody>
		</table>
	</div>
	{#if list}
		<form class="mt-4 grid gap-3" onsubmit={(e) => list && save(e, 'lists', list, lists, { addresses: list.addresses.split(/[\s,]+/).filter(Boolean) })}>
			<h3 class="font-medium">{list.isNew ? t('fwl.new') : t('nt.editLabel', { name: list.name })}</h3>
			<div class="grid gap-3 sm:grid-cols-2">{@render nameAndComment(list)}</div>
			<div>
				<label for="fl-addr" class="mb-1 block text-sm font-medium">{t('fwl.addresses')}</label>
				<textarea id="fl-addr" class="input h-28 w-full font-mono text-sm" required bind:value={list.addresses} aria-describedby="fl-addr-help"></textarea>
				<p id="fl-addr-help" class="mt-1 text-xs text-slate-600">{t('fwl.addressesHelp')}</p>
			</div>
			{@render buttons(() => (list = null))}
		</form>
	{:else if editable}
		<button type="button" class="btn mt-3" disabled={!loaded} onclick={() => editList()}>{t('fwl.new')}</button>
	{/if}
</section>
