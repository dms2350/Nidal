<script lang="ts">
	import { page } from '$app/state';

	let { username, onlogout }: { username: string; onlogout: () => void } = $props();
	const links = [
		{ href: '/', label: 'Panel' },
		{ href: '/vms', label: 'VMs' },
		{ href: '/images', label: 'Imágenes' },
		{ href: '/storage', label: 'Discos' },
		{ href: '/network', label: 'Redes' },
		{ href: '/tasks', label: 'Tareas' }
	];
	const current = (href: string) =>
		href === '/' ? page.url.pathname === '/' : page.url.pathname.startsWith(href);
</script>

<header class="border-b border-slate-200 bg-white">
	<div class="mx-auto flex max-w-6xl flex-wrap items-center gap-x-6 gap-y-1 px-4 py-2">
		<a href="/" class="text-lg font-semibold">Nidal</a>
		<nav aria-label="Principal" class="flex flex-1 flex-wrap gap-1">
			{#each links as l (l.href)}
				<a
					href={l.href}
					aria-current={current(l.href) ? 'page' : undefined}
					class="rounded px-3 py-2 text-sm hover:bg-slate-100 aria-[current=page]:bg-slate-900 aria-[current=page]:text-white"
					>{l.label}</a
				>
			{/each}
		</nav>
		<div class="flex items-center gap-3 text-sm">
			<span class="text-slate-600">{username}</span>
			<button type="button" onclick={onlogout} class="btn">Salir</button>
		</div>
	</div>
</header>
