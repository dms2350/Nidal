<script lang="ts" module>
	/** Color del punto de cada estado (también lo usa el árbol del menú). */
	export const dot = {
		running: 'bg-green-500',
		stopped: 'bg-slate-400',
		paused: 'bg-amber-500',
		error: 'bg-red-500'
	};
	export const label = { running: 'En marcha', stopped: 'Parada', paused: 'Pausada', error: 'Error' };
</script>

<script lang="ts">
	import type { ObservedState } from '#lib/api/client.ts';

	let { state: value }: { state: ObservedState } = $props();
	const color = {
		running: 'bg-green-100 text-green-900',
		stopped: 'bg-slate-200 text-slate-800',
		paused: 'bg-amber-100 text-amber-900',
		error: 'bg-red-100 text-red-900'
	};
</script>

<span class="inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium {color[value]}">
	<span class="h-1.5 w-1.5 rounded-full {dot[value]}" aria-hidden="true"></span>{label[value]}
</span>
