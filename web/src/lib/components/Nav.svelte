<script lang="ts">
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, type AboutView } from '#lib/api/client.ts';

	let { username, onlogout }: { username: string; onlogout: () => void } = $props();
	import logo from '#lib/assets/favicon.svg';
	const links = [
		{ href: '/', label: 'Panel' },
		{ href: '/vms', label: 'VMs' },
		{ href: '/images', label: 'Imágenes' },
		{ href: '/storage', label: 'Discos' },
		{ href: '/network', label: 'Redes' },
		{ href: '/tasks', label: 'Tareas' },
		{ href: '/about', label: 'Acerca de' }
	];
	let update = $state(false);
	onMount(() => {
		api<AboutView>('GET', '/api/about').then((a) => (update = a.update_available), () => {});
	});
	const current = (href: string) =>
		href === '/' ? page.url.pathname === '/' : page.url.pathname.startsWith(href);
</script>

<header class="border-b border-slate-200 bg-white">
	<div class="mx-auto flex max-w-6xl flex-wrap items-center gap-x-6 gap-y-1 px-4 py-2">
		<a href="/" class="flex items-center gap-2 text-lg font-semibold">
			<img src={logo} alt="" width="28" height="28" />Nidal
		</a>
		<nav aria-label="Principal" class="flex flex-1 flex-wrap gap-1">
			{#each links as l (l.href)}
				<a
					href={l.href}
					aria-current={current(l.href) ? 'page' : undefined}
					class="rounded px-3 py-2 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]"
					>{l.label}{#if l.href === '/about' && update}<span class="ml-1 inline-block h-2 w-2 rounded-full bg-red-600 align-middle" aria-hidden="true"></span><span class="sr-only"> (hay una versión nueva)</span>{/if}</a
				>
			{/each}
		</nav>
		<div class="flex items-center gap-3 text-sm">
			<span class="text-slate-600">{username}</span>
			<button type="button" onclick={onlogout} class="btn">Salir</button>
		</div>
	</div>
</header>
