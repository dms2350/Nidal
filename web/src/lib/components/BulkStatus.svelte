<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { bulk } from '#lib/stores/bulk.svelte.ts';
</script>

{#if bulk.active}
	<div class="flex items-center gap-3 px-4 pt-3 text-sm" role="status">
		<span>{t('bulk.progress', { done: bulk.done, total: bulk.total })}</span>
		<progress class="w-40" max={bulk.total} value={bulk.done} aria-label={t('bulk.progressLabel')}></progress>
	</div>
{/if}
{#if bulk.errors.length}
	<div class="flex items-start gap-3 px-4 pt-3 text-sm text-red-900" role="alert">
		<div>
			<p>{t('bulk.failed', { n: bulk.errors.length })}</p>
			<ul class="ml-4 list-disc">{#each bulk.errors as e, i (i)}<li>{e}</li>{/each}</ul>
		</div>
		<button type="button" class="btn btn-sm" onclick={() => (bulk.errors = [])}>{t('common.close')}</button>
	</div>
{/if}
