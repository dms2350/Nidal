<script lang="ts">
	import { linePoints, niceMax } from '#lib/chart.ts';
	import { formatBytes, formatPct, formatRate } from '#lib/format.ts';

	const COLORS = {
		sky: { stroke: 'stroke-sky-600', bg: 'bg-sky-600' },
		emerald: { stroke: 'stroke-emerald-600', bg: 'bg-emerald-600' },
		amber: { stroke: 'stroke-amber-600', bg: 'bg-amber-600' },
		violet: { stroke: 'stroke-violet-600', bg: 'bg-violet-600' }
	};

	interface Series {
		label: string;
		values: number[];
		color?: keyof typeof COLORS;
	}
	let {
		title,
		series,
		unit,
		max,
		compact = false
	}: {
		title: string;
		series: Series[];
		unit: 'pct' | 'bytes' | 'rate';
		/** Fija el máximo del eje (p. ej. la RAM total); si no, se calcula. */
		max?: number;
		compact?: boolean;
	} = $props();

	const W = 720;
	const H = 100;
	const fmt = (v: number) => (unit === 'pct' ? formatPct(v) : unit === 'bytes' ? formatBytes(v) : formatRate(v));
	let top = $derived(max ?? (unit === 'pct' ? 100 : niceMax(series.flatMap((s) => s.values), 1024)));
	let summary = $derived(
		series.map((s) => `${s.label} ${s.values.length ? fmt(s.values.at(-1)!) : 'sin datos'}`).join(', ')
	);
</script>

<figure class="m-0">
	{#if !compact}
		<figcaption class="mb-1 flex flex-wrap items-baseline justify-between gap-x-3 text-sm">
			<span class="font-medium">{title}</span>
			<span class="text-slate-600">
				{#each series as s, i (s.label)}
					{#if i > 0}·{/if}
					<span class="mr-1"><span class="inline-block h-2 w-2 rounded-full {COLORS[s.color ?? 'sky'].bg}"></span> {s.label}</span>
				{/each}
			</span>
		</figcaption>
	{/if}
	<div class="relative">
		<svg
			viewBox="0 0 {W} {H}"
			preserveAspectRatio="none"
			role="img"
			aria-label="{title}: {summary}"
			class="w-full rounded border border-slate-200 bg-white {compact ? 'h-8' : 'h-24'}"
		>
			{#if !compact}
				<line x1="0" y1={H / 2} x2={W} y2={H / 2} class="stroke-slate-100" stroke-width="1" vector-effect="non-scaling-stroke" />
			{/if}
			{#each series as s (s.label)}
				<polyline
					points={linePoints(s.values, W, H, top)}
					fill="none"
					class={COLORS[s.color ?? 'sky'].stroke}
					stroke-width="1.5"
					stroke-linejoin="round"
					vector-effect="non-scaling-stroke"
				/>
			{/each}
		</svg>
		{#if !compact}
			<span class="pointer-events-none absolute top-0.5 left-1 text-[10px] text-slate-500">{fmt(top)}</span>
		{/if}
	</div>
</figure>
