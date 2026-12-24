<script lang="ts">
	import type { Period } from '#lib/chart.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	/** `empty`: el periodo elegido aún no tiene datos guardados. */
	let { period = $bindable(), peaks = $bindable(), empty }: { period: Period; peaks: boolean; empty: boolean } = $props();
</script>

<div class="mt-4 flex flex-wrap items-center gap-3 text-sm">
	<label class="flex items-center gap-2">{t('vmd.period')}
		<select class="input w-auto" bind:value={period}>
			<option value="hour">{t('period.hour')}</option>
			<option value="day">{t('period.day')}</option>
			<option value="week">{t('period.week')}</option>
			<option value="month">{t('period.month')}</option>
			<option value="year">{t('period.year')}</option>
		</select>
	</label>
	{#if period !== 'hour'}
		<label class="flex items-center gap-2"><input type="checkbox" bind:checked={peaks} /> {t('vmd.peaks')}</label>
		{#if empty}<span class="text-slate-600">{t('vmd.noHistory')}</span>{/if}
	{/if}
</div>
