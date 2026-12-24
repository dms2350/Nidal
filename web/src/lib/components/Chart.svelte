<script lang="ts">
	import { i18n, t } from '#lib/i18n/index.svelte.ts';
	import { ageLabel, axisMax, chartPoints, splitGaps, timeWindow, type Sample } from '#lib/chart.ts';
	import { formatBytes, formatPct, formatRate } from '#lib/format.ts';

	const COLORS = {
		teal: { stroke: 'stroke-teal-500', bg: 'bg-teal-500' },
		sky: { stroke: 'stroke-sky-500', bg: 'bg-sky-500' },
		emerald: { stroke: 'stroke-emerald-500', bg: 'bg-emerald-500' },
		amber: { stroke: 'stroke-amber-500', bg: 'bg-amber-500' },
		violet: { stroke: 'stroke-violet-500', bg: 'bg-violet-500' }
	};

	interface Series {
		label: string;
		samples: Sample[];
		color?: keyof typeof COLORS;
	}
	let {
		title,
		series,
		unit,
		max,
		range
	}: {
		title: string;
		series: Series[];
		unit: 'pct' | 'bytes' | 'rate' | 'number';
		/** Fija el máximo del eje (p. ej. la RAM de la VM); si no, se ajusta a los datos. */
		max?: number;
		/** Periodo entero, hasta ahora, con un punto cada `step` ms. Sin él, lo que haya de la última hora. */
		range?: { span: number; step: number };
	} = $props();

	const W = 720;
	const H = 120;
	const FORMAT = {
		pct: formatPct,
		bytes: formatBytes,
		rate: formatRate,
		number: (v: number) => v.toLocaleString(i18n.lang, { maximumFractionDigits: 2 })
	};
	const fmt = (v: number) => FORMAT[unit](v);
	let win = $derived.by(() => {
		const samples = series.map((s) => s.samples);
		if (!range) return timeWindow(samples);
		// Se recalcula al llegar datos nuevos.
		const end = Math.max(Date.now(), timeWindow(samples).end);
		return { start: end - range.span, end };
	});
	let top = $derived(axisMax(series.flatMap((s) => s.samples.filter((p) => p.ts >= win.start).map((p) => p.v)), unit, max));
	let last = (s: Series) => (s.samples.length ? fmt(s.samples[s.samples.length - 1].v) : t('chart.noData'));
	let summary = $derived(series.map((s) => `${s.label} ${last(s)}`).join(', '));
</script>

<figure class="m-0">
	<figcaption class="mb-1 flex flex-wrap items-baseline justify-between gap-x-3 text-sm">
		<span class="font-medium">{title}</span>
		<span class="flex flex-wrap gap-x-3 text-slate-600">
			{#each series as s (s.label)}
				<span class="whitespace-nowrap">
					<span class="inline-block h-2 w-2 rounded-full {COLORS[s.color ?? 'teal'].bg}" aria-hidden="true"></span>
					{series.length > 1 || s.label !== title ? `${s.label} ` : ''}<strong class="font-semibold text-slate-900">{last(s)}</strong>
				</span>
			{/each}
		</span>
	</figcaption>
	<div class="relative">
		<svg
			viewBox="0 0 {W} {H}"
			preserveAspectRatio="none"
			role="img"
			aria-label="{title}: {summary}"
			class="h-28 w-full rounded border border-slate-200 bg-white"
		>
			{#each [0.25, 0.5, 0.75] as g (g)}
				<line x1="0" y1={H * g} x2={W} y2={H * g} class="stroke-slate-100" stroke-width="1" vector-effect="non-scaling-stroke" />
			{/each}
			{#each series as s (s.label)}
				{#each range ? splitGaps(s.samples, range.step) : [s.samples] as segment, i (i)}
					<polyline
						points={chartPoints(segment, win, W, H, top)}
						fill="none"
						class={COLORS[s.color ?? 'teal'].stroke}
						stroke-width="1.75"
						stroke-linejoin="round"
						stroke-linecap="round"
						vector-effect="non-scaling-stroke"
					/>
				{/each}
			{/each}
		</svg>
		<span class="pointer-events-none absolute top-1 left-1.5 text-[10px] text-slate-500">{fmt(top)}</span>
		<span class="pointer-events-none absolute bottom-1 left-1.5 text-[10px] text-slate-500">0</span>
	</div>
	<div class="mt-0.5 flex justify-between text-[10px] text-slate-500" aria-hidden="true">
		<span>{ageLabel((win.end - win.start) / 1000)}</span>
		<span>{t('chart.now')}</span>
	</div>
</figure>
