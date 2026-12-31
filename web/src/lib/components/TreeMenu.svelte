<script lang="ts" module>
	import type { Instance } from '#lib/api/client.ts';

	export type MenuTarget = { x: number; y: number; from: HTMLElement } & ({ vm: Instance } | { node: { id: string; name: string } });
</script>

<script lang="ts">
	import { applies } from '#lib/bulk.ts';
	import { vmLabel } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { bulk } from '#lib/stores/bulk.svelte.ts';

	let { target, multi, onclose }: { target: MenuTarget; multi: boolean; onclose: () => void } = $props();

	let el = $state<HTMLElement>();
	let h = $state(0);
	const ACTIONS = ['start', 'resume', 'pause', 'stop', 'reboot', 'hibernate', 'reset'] as const;
	const item = 'block w-full rounded px-3 py-1.5 text-left text-sm hover:bg-slate-100 focus:bg-slate-100';
	let title = $derived('vm' in target ? vmLabel(target.vm) : t('tree.node', { name: target.node.name }));
	let links = $derived.by((): [string, string][] => {
		if ('node' in target) {
			const q = `?node=${encodeURIComponent(target.node.id)}`;
			return [[`/vms${q}`, t('nav.vms')], [`/tasks${q}`, t('nav.tasks')], ...(can('Sys.Modify') ? [[`/system/options${q}`, t('nav.options')] as [string, string]] : [])];
		}
		const { id } = target.vm;
		const tab = (name: string) => `/vms/${id}?tab=${name}`;
		const out: [string, string][] = [];
		if (can('VM.Console', id)) out.push([tab('consola'), t('tab.console')]);
		out.push([tab('instantaneas'), t('tab.snapshots')], [tab('copias'), t('nav.backups')]);
		if (can('VM.Allocate')) out.push([tab('opciones'), t('vmd.clone')]);
		if (multi && can('VM.Allocate', id)) out.push([tab('migrar'), t('tab.migrate')]);
		return out;
	});

	$effect(() => {
		if (!target || !el) return;
		// `popover` lo saca de la barra lateral, que está transformada y descolocaría un elemento fijo.
		if (!el.matches(':popover-open')) el.showPopover();
		// El foco entra en el menú: así se puede usar sin ratón.
		el.querySelector<HTMLElement>('a, button')?.focus();
	});

	function keydown(e: KeyboardEvent) {
		if (e.key === 'Escape') {
			target.from.focus();
			onclose();
		}
		if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
		e.preventDefault();
		const all = [...(el?.querySelectorAll<HTMLElement>('a, button') ?? [])];
		const i = all.indexOf(document.activeElement as HTMLElement);
		all[(i + (e.key === 'ArrowDown' ? 1 : -1) + all.length) % all.length]?.focus();
	}
</script>

<svelte:window
	onclick={(e) => !el?.contains(e.target as Node) && onclose()}
	oncontextmenu={(e) => !e.defaultPrevented && onclose()}
	onkeydown={keydown}
	onresize={onclose}
/>

<div
	bind:this={el}
	bind:clientHeight={h}
	popover="manual"
	role="group"
	aria-label={title}
	class="fixed right-auto bottom-auto m-0 w-48 text-inherit rounded-md border border-slate-200 bg-white p-1 shadow-lg"
	style:left="{target.x}px"
	style:top="{Math.max(0, Math.min(target.y, window.innerHeight - h - 8))}px"
>
	<p class="truncate px-3 py-1 text-xs font-semibold text-slate-500" {title}>{title}</p>
	{#if 'vm' in target}
		{@const vm = target.vm}
		{#each ACTIONS as a (a)}
			{#if applies(a, vm) && can('VM.PowerMgmt', vm.id)}
				<button
					type="button"
					class={item}
					onclick={() => {
						onclose();
						if (a !== 'reset' || confirm(t('vm.confirmReset', { name: vmLabel(vm) }))) bulk.run(a, [vm]);
					}}>{t(`vm.${a}`)}</button
				>
			{/if}
		{/each}
	{/if}
	{#each links as [href, label] (href)}
		<a {href} class={item} onclick={onclose}>{label}</a>
	{/each}
</div>
