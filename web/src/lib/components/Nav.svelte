<script lang="ts">
	import { afterNavigate, goto } from '$app/navigation';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, type AboutView, type BackupStore, type Instance, type NetworkView, type NodeEntry } from '#lib/api/client.ts';
	import logo from '#lib/assets/favicon.svg';
	import { can } from '#lib/session.svelte.ts';
	import { buildTree } from '#lib/tree.ts';
	import { context, DC_MENU, isCurrent, nodeMenu, visible, vmTabs, type Item } from '#lib/menu.ts';
	import Icon from './Icon.svelte';
	import ResourceTree from './ResourceTree.svelte';
	import LangSelect from './LangSelect.svelte';
	import ThemeToggle from './ThemeToggle.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { username, onlogout }: { username: string; onlogout: () => void } = $props();

	let nodes = $state<NodeEntry[]>([]);
	let vms = $state<Instance[]>([]);
	let networks = $state<NetworkView[]>([]);
	let stores = $state<BackupStore[]>([]);
	let tree = $derived(buildTree(nodes, vms));
	let update = $state(false);
	let query = $state('');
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
		if (v.status === 'fulfilled') vms = v.value;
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
				: (vms.find((v) => v.id === ctx.id)?.name ?? '')
	);
	let items = $derived.by((): Item[] => {
		if (ctx.kind === 'dc') return visible(DC_MENU, (p) => can(p));
		if (ctx.kind === 'node') return visible(nodeMenu(ctx.id), (p) => can(p));
		const id = ctx.id;
		return vmTabs(nodes.length > 1 && can('VM.Allocate', id)).map(([tab, label, icon]) => ({ href: `/vms/${id}?tab=${tab}`, label, icon }));
	});

	function search(e: SubmitEvent) {
		e.preventDefault();
		goto(`/search?q=${encodeURIComponent(query)}`);
	}

	const link = 'flex items-center gap-2 rounded px-3 py-1.5 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]';
	const cur = (href: string) => (isCurrent(href, page.url) ? 'page' : undefined);
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (open = false)} />

<header class="fixed inset-x-0 top-0 z-40 flex h-12 items-center gap-2 border-b border-slate-200 bg-white px-3">
	<button type="button" class="rounded p-2 hover:bg-slate-100 lg:hidden" aria-expanded={open} aria-controls="sidebar" onclick={() => (open = !open)}>
		<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
			{#if open}<path d="M6 6l12 12M18 6L6 18" />{:else}<path d="M3 6h18M3 12h18M3 18h18" />{/if}
		</svg>
		<span class="sr-only">{open ? t('nav.closeMenu') : t('nav.openMenu')}</span>
	</button>
	<a href="/" class="flex shrink-0 items-center gap-2 pr-2 text-lg font-semibold"><img src={logo} alt="" width="26" height="26" /><span class="max-sm:sr-only">Nidal</span></a>
	<form role="search" class="hidden items-center sm:flex" onsubmit={search}>
		<label class="relative">
			<span class="sr-only">{t('nav.search')}</span>
			<span class="pointer-events-none absolute top-1/2 left-2 -translate-y-1/2 text-slate-500"><Icon name="search" size={14} /></span>
			<input type="search" bind:value={query} placeholder={t('nav.search')} class="w-48 rounded border border-slate-300 bg-white py-1 pr-2 pl-7 text-sm md:w-64" />
		</label>
	</form>
	<a href="/search" class="rounded p-2 hover:bg-slate-100 sm:hidden" title={t('nav.search')}><Icon name="search" /><span class="sr-only">{t('nav.search')}</span></a>
	{#if can('VM.Allocate')}<a href="/vms/new" class="btn btn-primary whitespace-nowrap">{t('nav.createVm')}</a>{/if}
	<div class="ml-auto flex items-center gap-2 text-sm">
		{#if update}<a href="/about" class="h-2 w-2 rounded-full bg-red-600" title={t('nav.about')}><span class="sr-only">{t('nav.newVersion')}</span></a>{/if}
		<a href="/account" class="hidden max-w-40 truncate text-slate-600 underline-offset-2 hover:underline md:inline" title={t('nav.account')}>{username}</a>
		<span class="hidden sm:contents"><LangSelect /></span>
		<ThemeToggle />
		<button type="button" onclick={onlogout} class="btn whitespace-nowrap">{t('nav.logout')}</button>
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
					{#if i.children}
						<details open={i.children.some((c) => cur(c.href))}>
							<summary class="{link} cursor-pointer list-none"><Icon name={i.icon} />{t(i.label)}<span class="ml-auto text-xs text-slate-500" aria-hidden="true">▾</span></summary>
							<ul class="ml-4 flex flex-col gap-0.5 border-l border-slate-200 pl-1">
								{#each i.children as c (c.href)}
									<li><a href={c.href} class={link} aria-current={cur(c.href)}><Icon name={c.icon} />{t(c.label)}</a></li>
								{/each}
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
