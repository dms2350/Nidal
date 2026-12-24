<script lang="ts" module>
	import type { ObservedState } from '#lib/api/client.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	/** Color del punto de cada estado (también lo usa el árbol del menú). */
	export const dot = {
		running: 'bg-green-500',
		stopped: 'bg-slate-400',
		paused: 'bg-amber-500',
		hibernated: 'bg-indigo-500',
		error: 'bg-red-500'
	};
	export const label = (s: ObservedState) => t(`state.${s}`);
</script>

<script lang="ts">
	let { state: value }: { state: ObservedState } = $props();
	const color = {
		running: 'bg-green-100 text-green-900',
		stopped: 'bg-slate-200 text-slate-800',
		paused: 'bg-amber-100 text-amber-900',
		hibernated: 'bg-indigo-100 text-indigo-900',
		error: 'bg-red-100 text-red-900'
	};
</script>

<span class="inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium {color[value]}">
	<span class="h-1.5 w-1.5 rounded-full {dot[value]}" aria-hidden="true"></span>{label(value)}
</span>
