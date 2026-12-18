<script lang="ts">
	import type { ObservedState } from '#lib/api/client.ts';

	let { state: value }: { state: ObservedState } = $props();
	const label = { running: 'En marcha', stopped: 'Parada', paused: 'Pausada', error: 'Error' };
	const color = {
		running: 'bg-green-100 text-green-900',
		stopped: 'bg-slate-200 text-slate-800',
		paused: 'bg-amber-100 text-amber-900',
		error: 'bg-red-100 text-red-900'
	};
</script>

<span class="inline-block rounded px-2 py-0.5 text-xs font-medium {color[value]}">{label[value]}</span>
