<script lang="ts">
	import { afterNavigate } from '$app/navigation';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, type AboutView, type BackupStore, type Instance, type NetworkView, type NodeEntry } from '#lib/api/client.ts';
	import logo from '#lib/assets/favicon.svg';
	import { can } from '#lib/session.svelte.ts';
	import { buildTree } from '#lib/tree.ts';
	import { context, DC_MENU, isCurrent, nodeMenu, visible, vmTabs, type Item } from '#lib/menu.ts';
	import Icon from './Icon.svelte';
	import ResourceTree from './ResourceTree.svelte';
	import SearchBox from './SearchBox.svelte';
	import { searchRows } from '#lib/search.ts';
	import UserMenu from './UserMenu.svelte';
	import { helpHref } from '#lib/help.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { named, vmList } from '#lib/stores/vms.svelte.ts';

	let { username, onlogout }: { username: string; onlogout: () => void } = $props();

	let nodes = $state<NodeEntry[]>([]);
	let vms = $state<Instance[]>([]);
	let networks = $state<NetworkView[]>([]);
	let stores = $state<BackupStore[]>([]);
	let tree = $derived(buildTree(nodes, vms));
	let update = $state(false);
	// Solo por debajo de lg: en pantallas anchas las dos columnas están siempre a la vista.
	let open = $state(false);

	async function load() {
		// Un fallo deja el árbol como estaba: las páginas ya muestran sus propios errores.
		const [n, v, net, st] = await Promise.allSettled([
			can('Sys.Audit') ? api<NodeEntry[]>('GET', '/api/nodes') : Promise.resolve([]),
			api<Instance[]>('GET', '/api/instances'),
			api<NetworkView[]>('GET', '/api/networks'),
			can('Datastore.Audit') ? api<BackupStore[]>('GET', '/api/backup-stores') : Promise.resolve([])
		]);
		if (n.status === 'fulfilled') nodes = n.value;
		if (v.status === 'fulfilled') vms = vmList.all = v.value;
		if (net.status === 'fulfilled') networks = net.value;
		if (st.status === 'fulfilled') stores = st.value;
	}

	onMount(() => {
		api<AboutView>('GET', '/api/about').then((a) => (update = a.update_available), () => {});
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});
	afterNavigate(() => {
		open = false;
		load();
	});

	let ctx = $derived(context(page.url));
	let title = $derived(
		ctx.kind === 'dc'
			? t('tree.datacenter')
			: ctx.kind === 'node'
				? t('tree.node', { name: tree.find((n) => n.id === ctx.id)?.name ?? ctx.id })
				: named(ctx.id, '')
	);
	let items = $derived.by((): Item[] => {
		if (ctx.kind === 'dc') return visible(DC_MENU, (p) => can(p));
		if (ctx.kind === 'node') return visible(nodeMenu(ctx.id), (p) => can(p));
		const id = ctx.id;
		return vmTabs(nodes.length > 1 && can('VM.Allocate', id), can('User.Modify'), !!vms.find((v) => v.id === id)?.container).map(([tab, label, icon]) => ({ href: `/vms/${id}?tab=${tab}`, label, icon }));
	});

	const link = 'flex items-center gap-2 rounded px-3 py-1.5 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]';
	/** Grupos que el usuario ha abierto o cerrado; los demás se abren si se está dentro. */
	let toggled = $state<Record<string, boolean>>({});
	const isOpen = (i: Item) => toggled[i.href] ?? [i, ...(i.children ?? [])].some((c) => isCurrent(c.href, page.url));
	const cur = (href: string) => (isCurrent(href, page.url) ? 'page' : undefined);
</script>

{#snippet children(list: Item[])}
	{#each list as c (c.href)}
		<li><a href={c.href} class={link} aria-current={cur(c.href)}><Icon name={c.icon} />{t(c.label)}</a></li>
	{/each}
{/snippet}

<svelte:window onkeydown={(e) => e.key === 'Escape' && (open = false)} />

<header class="fixed inset-x-0 top-0 z-40 flex h-12 items-center gap-2 border-b border-slate-200 bg-white px-3">
	<button type="button" class="rounded p-2 hover:bg-slate-100 lg:hidden" aria-expanded={open} aria-controls="sidebar" onclick={() => (open = !open)}>
		<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
			{#if open}<path d="M6 6l12 12M18 6L6 18" />{:else}<path d="M3 6h18M3 12h18M3 18h18" />{/if}
		</svg>
		<span class="sr-only">{open ? t('nav.closeMenu') : t('nav.openMenu')}</span>
	</button>
	<a href="/" class="flex shrink-0 items-center gap-2 pr-2 text-lg font-semibold"><img src={logo} alt="" width="26" height="26" /><span class="max-sm:sr-only">Nidal</span></a>
	<SearchBox find={(q) => searchRows(nodes, vms, q, networks, stores)} />
	<a href="/search" class="rounded p-2 hover:bg-slate-100 sm:hidden" title={t('nav.search')}><Icon name="search" /><span class="sr-only">{t('nav.search')}</span></a>
	{#if can('VM.Allocate')}<a href="/vms/new" class="btn btn-primary whitespace-nowrap">{t('nav.createVm')}</a><a href="/containers/new" class="btn hidden whitespace-nowrap md:inline-flex">{t('ct.create')}</a>{/if}
	<div class="ml-auto flex items-center gap-2 text-sm">
		{#if update}<a href="/about" class="h-2 w-2 rounded-full bg-red-600" title={t('nav.about')}><span class="sr-only">{t('nav.newVersion')}</span></a>{/if}
		<a href={helpHref(page.url.pathname)} class="btn px-2" title={t('nav.help')}><span aria-hidden="true">?</span><span class="sr-only">{t('nav.help')}</span></a>
		<UserMenu {username} {onlogout} />
	</div>
</header>

{#if open}
	<button type="button" class="fixed inset-0 top-12 z-20 bg-slate-900/40 lg:hidden" aria-label={t('nav.closeMenu')} tabindex="-1" onclick={() => (open = false)}></button>
{/if}

<div
	id="sidebar"
	class="fixed top-12 bottom-0 left-0 z-30 flex max-w-full bg-white transition-transform lg:translate-x-0 {open ? 'translate-x-0' : '-translate-x-full max-lg:invisible'}"
>
	<div class="thin-scroll w-44 shrink-0 overflow-y-auto border-r sm:w-56 border-slate-200">
		<ResourceTree {tree} {networks} {stores} />
	</div>
	<nav aria-label={title} class="thin-scroll w-44 shrink-0 overflow-y-auto border-r sm:w-48 border-slate-200 px-2 py-2">
		<p class="truncate px-3 pb-2 text-xs font-semibold tracking-wide text-slate-500 uppercase" title={title}>{title}</p>
		<ul class="flex flex-col gap-0.5">
			{#each items as i (i.label + i.href)}
				<li>
					{#if i.children && i.href}
						{@const id = `m${i.href.replace(/\W/g, '-')}`}
						<div class="flex">
							<a href={i.href} class="{link} min-w-0 flex-1" aria-current={cur(i.href)}><Icon name={i.icon} />{t(i.label)}</a>
							<button type="button" class="w-6 shrink-0 rounded text-xs text-slate-500 hover:bg-slate-100" aria-expanded={isOpen(i)} aria-controls={id} onclick={() => (toggled[i.href] = !isOpen(i))}
								><span aria-hidden="true">{isOpen(i) ? '▾' : '▸'}</span><span class="sr-only">{t('tree.branch', { name: t(i.label) })}</span></button
							>
						</div>
						<ul {id} hidden={!isOpen(i)} class={['ml-4 flex-col gap-0.5 border-l border-slate-200 pl-1', isOpen(i) && 'flex']}>{@render children(i.children)}</ul>
					{:else if i.children}
						<details open={i.children.some((c) => cur(c.href))}>
							<summary class="{link} cursor-pointer list-none"><Icon name={i.icon} />{t(i.label)}<span class="ml-auto text-xs text-slate-500" aria-hidden="true">▾</span></summary>
							<ul class="ml-4 flex flex-col gap-0.5 border-l border-slate-200 pl-1">
								{@render children(i.children)}
							</ul>
						</details>
					{:else}
						<a href={i.href} class={link} aria-current={cur(i.href)}><Icon name={i.icon} />{t(i.label)}{#if i.href === '/about' && update}<span class="ml-1 inline-block h-2 w-2 rounded-full bg-red-600" aria-hidden="true"></span><span class="sr-only">{t('nav.newVersion')}</span>{/if}</a>
					{/if}
				</li>
			{/each}
		</ul>
	</nav>
</div>
