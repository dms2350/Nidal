<script lang="ts">
	import type { Snippet } from 'svelte';
	import { page } from '$app/state';
	import type { BackupStore, Instance, NetworkView } from '#lib/api/client.ts';
	import { byTag, sortVms, type TreeNode, type TreeSort, type TreeView } from '#lib/tree.ts';
	import { context, type Icon as IconName } from '#lib/menu.ts';
	import { vmLabel } from '#lib/format.ts';
	import { storeHref } from '#lib/storage.ts';
	import { saveTree, toggleBranch, treePrefs } from '#lib/stores/treeprefs.svelte.ts';
	import Icon from './Icon.svelte';
	import TreeMenu, { type MenuTarget } from './TreeMenu.svelte';
	import { dot, label } from './StateBadge.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { tree, networks, stores }: { tree: TreeNode[]; networks: NetworkView[]; stores: BackupStore[] } = $props();

	let ctx = $derived(context(page.url));
	let all = $derived(sortVms(tree.flatMap((n) => n.vms), treePrefs.sort));
	let tagged = $derived(byTag(all));
	const item = 'flex min-w-0 flex-1 items-center gap-2 rounded px-2 py-1 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]';
	const branch = 'ml-3 border-l border-slate-200 pl-1';
	// En la ficha de un almacén o de una red, lo elegido es eso, no el nodo desde el que se entró.
	let onStore = $derived(/^\/(stores|network)\//.test(page.url.pathname));
	const here = (href: string) => (onStore && href === page.url.pathname + page.url.search ? 'page' : undefined);
	const sel = (kind: string, id?: string) =>
		!onStore && (kind === 'dc' ? ctx.kind === 'dc' : ctx.kind === kind && 'id' in ctx && ctx.id === id) ? 'page' : undefined;
	let menu = $state.raw<MenuTarget>();
	function openMenu(e: MouseEvent, what: { vm: Instance } | { node: { id: string; name: string } }) {
		e.preventDefault();
		const from = e.currentTarget as HTMLElement;
		// Con el teclado no hay posición del ratón: sale debajo del elemento.
		const r = from.getBoundingClientRect();
		menu = { x: e.clientX || r.left, y: e.clientY || r.bottom, from, ...what };
	}
	// Fuera de la vista por nodo, redes y almacenes no son de ninguno.
	const q = (id?: string) => (id ? `?node=${encodeURIComponent(id)}` : '');
</script>

{#snippet toggle(id: string, name: string)}
	{@const open = !treePrefs.closed.includes(id)}
	<button type="button" class="w-5 shrink-0 rounded text-xs text-slate-500 hover:bg-slate-100" aria-expanded={open} onclick={() => toggleBranch(id)}
		><span aria-hidden="true">{open ? '▾' : '▸'}</span><span class="sr-only">{t('tree.branch', { name })}</span></button
	>
{/snippet}

{#snippet nodeLink(n: TreeNode)}
	<a href="/nodes/{encodeURIComponent(n.id)}" class={item} title={t('tree.node', { name: n.name })} aria-current={sel('node', n.id)} oncontextmenu={(e) => openMenu(e, { node: n })}>
		<Icon name="server" size={14} /><span class="truncate">{n.name}</span>
	</a>
{/snippet}

{#snippet vmItems(vms: Instance[])}
	{#each vms as vm (vm.id)}
		<li class="flex">
			<a href="/vms/{vm.id}" class={item} aria-current={sel('vm', vm.id)} oncontextmenu={(e) => openMenu(e, { vm })}>
				{#if vm.container}<Icon name="box" size={14} /><span class="sr-only">{t('ct.container')}: </span>{/if}{#if vm.template}<Icon name="notes" size={14} /><span class="sr-only">{t('vmd.template')}: </span>{:else}<span class="h-2 w-2 shrink-0 rounded-full {dot[vm.observed_state]}" aria-hidden="true"></span>{/if}
				<span class="truncate" title={vmLabel(vm)}>{vmLabel(vm)}</span><span class="sr-only"> ({label(vm.observed_state)})</span>
			</a>
		</li>
	{/each}
{/snippet}

{#snippet netItems(node?: string)}
	{#each networks as net (net.name)}
		{@const href = `/network/${net.name}${q(node)}`}
		<li class="flex">
			<a {href} class="{item} text-slate-600" aria-current={here(href)} title={t('tree.network', { name: net.name })}>
				<Icon name="net" size={14} /><span class="truncate">{net.name}</span>
			</a>
		</li>
	{/each}
{/snippet}

{#snippet storeItems(node?: string)}
	{#each stores.filter((s) => !node || !s.node || s.node === node) as s (s.name)}
		{@const href = storeHref(s.name, s.node ?? node)}
		<li class="flex">
			<a {href} class="{item} text-slate-600" aria-current={here(href)} title={t('tree.store', { name: s.name })}>
				<Icon name="disk" size={14} /><span class="truncate">{s.name}</span>
			</a>
		</li>
	{/each}
{/snippet}

{#snippet folder(id: string, name: string, icon: IconName, n: number, items: Snippet)}
	{#if n}
		<li>
			<div class="flex items-center">
				{@render toggle(id, name)}
				<span class="flex min-w-0 items-center gap-2 px-2 py-1 text-sm"><Icon name={icon} size={14} /><span class="truncate">{name}</span> <span class="text-xs text-slate-500">{n}</span></span>
			</div>
			{#if !treePrefs.closed.includes(id)}<ul class={branch}>{@render items()}</ul>{/if}
		</li>
	{/if}
{/snippet}

{#snippet nodeItems()}{#each tree as n (n.id)}<li class="flex">{@render nodeLink(n)}</li>{/each}{/snippet}

<div class="flex gap-1 px-2 pt-2">
	<label class="min-w-0 flex-1">
		<span class="sr-only">{t('tree.view')}</span>
		<select class="w-full rounded border border-slate-300 bg-white px-1 py-1 text-xs" value={treePrefs.view} onchange={(e) => saveTree({ view: e.currentTarget.value as TreeView })}>
			<option value="server">{t('tree.byServer')}</option>
			<option value="folder">{t('tree.byFolder')}</option>
			<option value="tag">{t('tree.byTag')}</option>
		</select>
	</label>
	<label class="min-w-0 flex-1">
		<span class="sr-only">{t('tree.sort')}</span>
		<select class="w-full rounded border border-slate-300 bg-white px-1 py-1 text-xs" value={treePrefs.sort} onchange={(e) => saveTree({ sort: e.currentTarget.value as TreeSort })}>
			<option value="number">{t('tree.sortNumber')}</option>
			<option value="name">{t('tree.sortName')}</option>
			<option value="state">{t('tree.sortState')}</option>
		</select>
	</label>
</div>
<nav aria-label={t('tree.label')} class="px-2 py-2">
	<ul>
		<li>
			<div class="flex"><a href="/" class={item} aria-current={sel('dc')}><Icon name="home" size={14} />{t('tree.datacenter')}</a></div>
			<ul class={branch}>
				{#if treePrefs.view === 'server'}
					{#each tree as n (n.id)}
						<li>
							<div class="flex">{@render toggle(`node:${n.id}`, n.name)}{@render nodeLink(n)}</div>
							{#if !treePrefs.closed.includes(`node:${n.id}`)}
								<ul class={branch}>
									{@render vmItems(sortVms(n.vms, treePrefs.sort))}
									{@render netItems(n.id)}
									{@render storeItems(n.id)}
								</ul>
							{/if}
						</li>
					{/each}
				{:else if treePrefs.view === 'folder'}
					{#snippet vms()}{@render vmItems(all.filter((v) => !v.template))}{/snippet}
					{#snippet templates()}{@render vmItems(all.filter((v) => v.template))}{/snippet}
					{#snippet nets()}{@render netItems()}{/snippet}
					{#snippet sts()}{@render storeItems()}{/snippet}
					{@render folder('f:nodes', t('nav.nodes'), 'server', tree.length, nodeItems)}
					{@render folder('f:vms', t('vms.title'), 'vm', all.filter((v) => !v.template).length, vms)}
					{@render folder('f:templates', t('tree.templates'), 'notes', all.filter((v) => v.template).length, templates)}
					{@render folder('f:nets', t('nav.networks'), 'net', networks.length, nets)}
					{@render folder('f:stores', t('nav.storage'), 'disk', stores.length, sts)}
				{:else}
					{#each tagged.tags as g (g.tag)}
						{#snippet vms()}{@render vmItems(g.vms)}{/snippet}
						{@render folder(`t:${g.tag}`, g.tag, 'tag', g.vms.length, vms)}
					{/each}
					{@render vmItems(tagged.untagged)}
					{@render nodeItems()}
					{@render storeItems()}
				{/if}
			</ul>
		</li>
	</ul>
</nav>
{#if menu}<TreeMenu target={menu} multi={tree.length > 1} onclose={() => (menu = undefined)} />{/if}
