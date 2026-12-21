<script lang="ts">
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, type Instance, type NodeEntry } from '#lib/api/client.ts';
	import { can } from '#lib/session.svelte.ts';
	import { buildTree } from '#lib/tree.ts';
	import { dot, label } from './StateBadge.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let nodes = $state<NodeEntry[]>([]);
	let vms = $state<Instance[]>([]);
	let tree = $derived(buildTree(nodes, vms));

	async function load() {
		// Un fallo deja el árbol como estaba: las páginas ya muestran sus propios errores.
		const [n, v] = await Promise.allSettled([
			can('Sys.Audit') ? api<NodeEntry[]>('GET', '/api/nodes') : Promise.resolve([]),
			api<Instance[]>('GET', '/api/instances')
		]);
		if (n.status === 'fulfilled') nodes = n.value;
		if (v.status === 'fulfilled') vms = v.value;
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 10000);
		return () => clearInterval(timer);
	});

	const item = 'flex items-center gap-2 truncate rounded px-2 py-1 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]';
	const here = (href: string) => (page.url.pathname === href ? 'page' : undefined);
	const inVm = (id: string) => (page.url.pathname.startsWith(`/vms/${id}`) ? 'page' : undefined);
</script>

<nav aria-label={t('tree.label')} class="border-b border-slate-200 px-2 pb-2">
	<ul>
		<li>
			<a href="/" class={item} aria-current={here('/')}>
				<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M3 21h18M5 21V7l7-4 7 4v14" /></svg>{t('tree.datacenter')}
			</a>
			<ul class="ml-3 border-l border-slate-200 pl-1">
				{#each tree as n (n.id)}
					<li>
						<a href="/nodes/{n.id}" class={item} title={t('tree.node', { name: n.name })} aria-current={here(`/nodes/${n.id}`)}>
							<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><rect x="3" y="4" width="18" height="7" rx="1" /><rect x="3" y="13" width="18" height="7" rx="1" /></svg>{n.name}
						</a>
						{#if n.vms.length}
							<ul class="ml-3 border-l border-slate-200 pl-1">
								{#each n.vms as vm (vm.id)}
									<li>
										<a href="/vms/{vm.id}" class={item} aria-current={inVm(vm.id)}>
											<span class="h-2 w-2 shrink-0 rounded-full {dot[vm.observed_state]}" aria-hidden="true"></span>
											<span class="truncate">{vm.name}</span><span class="sr-only"> ({label[vm.observed_state]})</span>
										</a>
									</li>
								{/each}
							</ul>
						{/if}
					</li>
				{/each}
			</ul>
		</li>
	</ul>
</nav>
