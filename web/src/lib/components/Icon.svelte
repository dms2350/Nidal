<script lang="ts">
	import type { Icon } from '#lib/menu.ts';

	// Trazos de 24×24 en línea: sin dependencias de iconos.
	const paths: Record<Icon, string> = {
		home: 'M3 11l9-8 9 8M5 10v10h14V10',
		search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM21 21l-5-5',
		notes: 'M6 3h9l4 4v14H6zM9 12h7M9 16h7M14 3v5h5',
		tasks: 'M9 6h11M9 12h11M9 18h11M4 6h1M4 12h1M4 18h1',
		server: 'M3 4h18v7H3zM3 13h18v7H3zM7 7.5h.01M7 16.5h.01',
		users: 'M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM2 21a7 7 0 0 1 14 0M16 3a4 4 0 0 1 0 8M22 21a7 7 0 0 0-4-6.3',
		shield: 'M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z',
		disk: 'M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3',
		backup: 'M3 4h18v4H3zM5 8v12h14V8M10 12h4',
		image: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4z',
		net: 'M12 3v6M5 21v-4h14v4M12 9a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM12 13v4M3 21h4M10 21h4M17 21h4',
		info: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 11v6M12 7.5h.01',
		vm: 'M3 4h18v12H3zM8 20h8M12 16v4',
		box: 'M12 3l9 5v8l-9 5-9-5V8zM3 8l9 5 9-5M12 13v8',
		console: 'M3 4h18v16H3zM7 9l3 3-3 3M12 15h5',
		chip: 'M7 7h10v10H7zM10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4',
		sliders: 'M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12M20 18h0M14 4v4M8 10v4M16 16v4',
		camera: 'M3 8h4l2-3h6l2 3h4v12H3zM12 10a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7z',
		history: 'M3 12a9 9 0 1 0 9-9 9 9 0 0 0-6.4 2.6L3 8M3 3v5h5M12 7v5l4 2',
		move: 'M5 12h14M15 8l4 4-4 4M9 4L5 8l4 4',
		lock: 'M5 11h14v10H5zM8 11V7a4 4 0 0 1 8 0v4',
		gauge: 'M4 18a9 9 0 1 1 16 0M12 14l4-5',
		tag: 'M3 3h9l9 9-9 9-9-9zM7.5 7.5h.01',
		bell: 'M6 16V10a6 6 0 0 1 12 0v6l2 2H4zM10 21h4',
		heart: 'M12 20s-8-5-8-11a4 4 0 0 1 8-1 4 4 0 0 1 8 1c0 6-8 11-8 11z'
	};
	let { name, size = 16 }: { name: Icon; size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="shrink-0"><path d={paths[name]} /></svg>
