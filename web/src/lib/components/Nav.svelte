<script lang="ts">
	import { afterNavigate } from '$app/navigation';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, type AboutView } from '#lib/api/client.ts';
	import logo from '#lib/assets/favicon.svg';
	import { can } from '#lib/session.svelte.ts';
	import ResourceTree from './ResourceTree.svelte';
	import LangSelect from './LangSelect.svelte';
	import ThemeToggle from './ThemeToggle.svelte';
	import { t, type Key } from '#lib/i18n/index.svelte.ts';
	import type { Priv } from '#lib/api/client.ts';

	let { username, onlogout }: { username: string; onlogout: () => void } = $props();
	const all: { href: string; label: Key; need?: Priv }[] = [
		{ href: '/', label: 'nav.dashboard' },
		{ href: '/search', label: 'nav.search' },
		{ href: '/notes', label: 'nav.notes', need: 'Sys.Audit' },
		{ href: '/vms', label: 'nav.vms' },
		{ href: '/images', label: 'nav.images', need: 'Datastore.Audit' },
		{ href: '/storage', label: 'nav.disks', need: 'Datastore.Audit' },
		{ href: '/backups', label: 'nav.backups' },
		{ href: '/network', label: 'nav.networks' },
		{ href: '/firewall', label: 'nav.firewall', need: 'Sys.Audit' },
		{ href: '/quota', label: 'nav.quota', need: 'Sys.Audit' },
		{ href: '/nodes', label: 'nav.nodes', need: 'Sys.Audit' },
		{ href: '/tasks', label: 'nav.tasks' },
		{ href: '/users', label: 'nav.users', need: 'User.Modify' },
		{ href: '/about', label: 'nav.about' }
	];
	let links = $derived(all.filter((l) => !l.need || can(l.need)));
	let update = $state(false);
	// Solo en móvil: en pantallas anchas el menú está siempre a la vista.
	let open = $state(false);
	onMount(() => {
		api<AboutView>('GET', '/api/about').then((a) => (update = a.update_available), () => {});
	});
	afterNavigate(() => (open = false));
	const current = (href: string) =>
		href === '/' ? page.url.pathname === '/' : page.url.pathname.startsWith(href);
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (open = false)} />

<!-- Barra superior solo en móvil -->
<header class="sticky top-0 z-20 flex items-center gap-3 border-b border-slate-200 bg-white px-3 py-2 md:hidden">
	<button
		type="button"
		class="rounded p-2 hover:bg-slate-100"
		aria-expanded={open}
		aria-controls="sidebar"
		onclick={() => (open = !open)}
	>
		<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
			{#if open}<path d="M6 6l12 12M18 6L6 18" />{:else}<path d="M3 6h18M3 12h18M3 18h18" />{/if}
		</svg>
		<span class="sr-only">{open ? t('nav.closeMenu') : t('nav.openMenu')}</span>
	</button>
	<a href="/" class="flex items-center gap-2 text-lg font-semibold">
		<img src={logo} alt="" width="26" height="26" />Nidal
	</a>
	{#if update}<span class="ml-auto h-2 w-2 rounded-full bg-red-600" aria-hidden="true"></span>{/if}
</header>

{#if open}
	<button
		type="button"
		class="fixed inset-0 z-30 bg-slate-900/40 md:hidden"
		aria-label={t('nav.closeMenu')}
		tabindex="-1"
		onclick={() => (open = false)}
	></button>
{/if}

<aside
	id="sidebar"
	class="fixed inset-y-0 left-0 z-40 flex w-56 flex-col border-r border-slate-200 bg-white transition-transform md:translate-x-0 {open
		? 'translate-x-0'
		: '-translate-x-full max-md:invisible'}"
>
	<a href="/" class="flex items-center gap-2 px-4 py-4 text-lg font-semibold">
		<img src={logo} alt="" width="28" height="28" />Nidal
	</a>
	{#if can('VM.Allocate')}<a href="/vms/new" class="btn btn-primary mx-3 mb-3 text-center">{t('nav.createVm')}</a>{/if}
	<div class="flex-1 overflow-y-auto">
		<ResourceTree />
		<nav aria-label={t('nav.main')} class="flex flex-col gap-1 px-2 pt-2">
			{#each links as l (l.href)}
				<a
					href={l.href}
					aria-current={current(l.href) ? 'page' : undefined}
					class="rounded px-3 py-2 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]"
					>{t(l.label)}{#if l.href === '/about' && update}<span class="ml-1 inline-block h-2 w-2 rounded-full bg-red-600 align-middle" aria-hidden="true"></span><span class="sr-only">{t('nav.newVersion')}</span>{/if}</a
				>
			{/each}
		</nav>
	</div>
	<div class="flex flex-col gap-2 border-t border-slate-200 px-4 py-3 text-sm">
		<div class="flex items-center justify-between gap-2">
			<a href="/account" class="truncate text-slate-600 underline-offset-2 hover:underline" title={t('nav.account')}>{username}</a>
			<button type="button" onclick={onlogout} class="btn whitespace-nowrap">{t('nav.logout')}</button>
		</div>
		<div class="flex items-center gap-2"><LangSelect /><ThemeToggle /></div>
	</div>
</aside>
