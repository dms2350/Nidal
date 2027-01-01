<script lang="ts" module>
	import type { ObservedState } from '#lib/api/client.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	// Cada estado tiene su forma: se distinguen también sin el color.
	const LOOK: Record<ObservedState, { color: string; path: string; fill: boolean }> = {
		running: { color: 'text-green-500', path: 'M6 1.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9z', fill: true },
		stopped: { color: 'text-slate-400', path: 'M6 2a4 4 0 1 0 0 8 4 4 0 0 0 0-8z', fill: false },
		paused: { color: 'text-amber-500', path: 'M4 2v8M8 2v8', fill: false },
		hibernated: { color: 'text-indigo-500', path: 'M5 1.5a4.5 4.5 0 1 0 5.5 5.5A4.5 4.5 0 0 1 5 1.5z', fill: true },
		error: { color: 'text-red-500', path: 'M2.5 2.5l7 7M9.5 2.5l-7 7', fill: false }
	};
	export const STATES = Object.keys(LOOK) as ObservedState[];
	export const label = (s: ObservedState) => t(`state.${s}`);
</script>

<script lang="ts">
	import { tip } from '#lib/tip.ts';

	/** `text`: para lo que no es una máquina (un nodo, un almacén, un servicio), cómo se llama ahí ese estado. */
	let { state, text = label(state) }: { state: ObservedState; text?: string } = $props();
	let look = $derived(LOOK[state]);
</script>

<span class="inline-flex shrink-0 align-middle {look.color}" role="img" aria-label={text} {@attach tip(text)}>
	<svg width="12" height="12" viewBox="0 0 12 12" fill={look.fill ? 'currentColor' : 'none'} stroke="currentColor" stroke-width={look.fill ? 0 : 2} stroke-linecap="round" aria-hidden="true"><path d={look.path} /></svg>
</span>
