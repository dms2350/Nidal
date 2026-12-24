<script lang="ts">
	import { page } from '$app/state';
	import type { BackupStore, Instance, NetworkView } from '#lib/api/client.ts';
	import type { TreeNode } from '#lib/tree.ts';
	import { context } from '#lib/menu.ts';
	import Icon from './Icon.svelte';
	import TreeMenu, { type MenuTarget } from './TreeMenu.svelte';
	import { dot, label } from './StateBadge.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { tree, networks, stores }: { tree: TreeNode[]; networks: NetworkView[]; stores: BackupStore[] } = $props();

	let ctx = $derived(context(page.url));
	const item = 'flex items-center gap-2 rounded px-2 py-1 text-sm hover:bg-slate-100 aria-[current=page]:bg-teal-300 aria-[current=page]:font-medium aria-[current=page]:text-[#0f172a]';
	const sel = (kind: string, id?: string) =>
		(kind === 'dc' ? ctx.kind === 'dc' : ctx.kind === kind && 'id' in ctx && ctx.id === id) ? 'page' : undefined;
	let menu = $state.raw<MenuTarget>();
	function openMenu(e: MouseEvent, what: { vm: Instance } | { node: { id: string; name: string } }) {
		e.preventDefault();
		const from = e.currentTarget as HTMLElement;
		// Con el teclado no hay posición del ratón: sale debajo del elemento.
		const r = from.getBoundingClientRect();
		menu = { x: e.clientX || r.left, y: e.clientY || r.bottom, from, ...what };
	}
	const q = (id: string) => `?node=${encodeURIComponent(id)}`;
</script>

<nav aria-label={t('tree.label')} class="px-2 py-2">
	<ul>
		<li>
			<a href="/" class={item} aria-current={sel('dc')}><Icon name="home" size={14} />{t('tree.datacenter')}</a>
			<ul class="ml-3 border-l border-slate-200 pl-1">
				{#each tree as n (n.id)}
					<li>
						<a href="/nodes/{encodeURIComponent(n.id)}" class={item} title={t('tree.node', { name: n.name })} aria-current={sel('node', n.id)} oncontextmenu={(e) => openMenu(e, { node: n })}>
							<Icon name="server" size={14} /><span class="truncate">{n.name}</span>
						</a>
						<ul class="ml-3 border-l border-slate-200 pl-1">
							{#each n.vms as vm (vm.id)}
								<li>
									<a href="/vms/{vm.id}" class={item} aria-current={sel('vm', vm.id)} oncontextmenu={(e) => openMenu(e, { vm })}>
										{#if vm.template}<Icon name="notes" size={14} /><span class="sr-only">{t('vmd.template')}: </span>{:else}<span class="h-2 w-2 shrink-0 rounded-full {dot[vm.observed_state]}" aria-hidden="true"></span>{/if}
										<span class="truncate">{vm.name}</span><span class="sr-only"> ({label(vm.observed_state)})</span>
									</a>
								</li>
							{/each}
							{#each networks as net (net.name)}
								<li>
									<a href="/network{q(n.id)}" class="{item} text-slate-600" title={t('tree.network', { name: net.name })}>
										<Icon name="net" size={14} /><span class="truncate">{net.name}</span>
									</a>
								</li>
							{/each}
							{#each stores as s (s.name)}
								<li>
									<a href="/backups{q(n.id)}" class="{item} text-slate-600" title={t('tree.store', { name: s.name })}>
										<Icon name="disk" size={14} /><span class="truncate">{s.name}</span>
									</a>
								</li>
							{/each}
						</ul>
					</li>
				{/each}
			</ul>
		</li>
	</ul>
</nav>
{#if menu}<TreeMenu target={menu} multi={tree.length > 1} onclose={() => (menu = undefined)} />{/if}
