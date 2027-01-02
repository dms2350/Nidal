<script lang="ts">
	import { clampPct } from '#lib/format.ts';

	/** `calm`: que esté llena no es un problema; ni ámbar ni rojo. */
	let { pct, label, calm = false }: { pct: number; label: string; calm?: boolean } = $props();
	let v = $derived(clampPct(pct));
	let color = $derived(calm ? 'bg-teal-400' : v >= 90 ? 'bg-red-500' : v >= 75 ? 'bg-amber-500' : 'bg-teal-400');
</script>

<div
	class="h-1.5 w-full overflow-hidden rounded-full bg-slate-200"
	role="progressbar"
	aria-label={label}
	aria-valuemin="0"
	aria-valuemax="100"
	aria-valuenow={Math.round(v)}
>
	<div class="h-full {color}" style:width="{v}%"></div>
</div>
