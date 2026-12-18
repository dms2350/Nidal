<script lang="ts">
	import { clampPct } from '#lib/format.ts';

	let { pct, label }: { pct: number; label: string } = $props();
	let v = $derived(clampPct(pct));
	let color = $derived(v >= 90 ? 'bg-red-500' : v >= 75 ? 'bg-amber-500' : 'bg-teal-400');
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
