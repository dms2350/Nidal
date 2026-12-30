<script lang="ts">
	import { options, textOn } from '#lib/options.svelte.ts';

	/** Sin `color`, el de las opciones. */
	let { tag, color = options.value.tag_colors?.[tag] }: { tag: string; color?: string } = $props();
</script>

<span class={['rounded px-1.5 py-0.5 text-xs', !color && 'bg-slate-100 text-slate-700']} style={color && `background:${color};color:${textOn(color)}`}>{tag}</span>
