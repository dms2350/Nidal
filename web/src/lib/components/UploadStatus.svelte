<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { upload } from '#lib/stores/upload.svelte.ts';
</script>

{#if upload.active}
	<div class="mx-auto flex max-w-6xl items-center gap-3 px-4 pt-3 text-sm" role="status">
		<a href="/images" class="underline">{t('upload.uploading', { name: upload.name ?? '' })}</a>
		<progress class="w-40" max="100" value={upload.progress} aria-label={t('upload.progress')}></progress>
		<span>{upload.progress.toFixed(0)} %</span>
		<button type="button" class="btn" onclick={() => upload.abort()}>{t('common.cancel')}</button>
	</div>
{:else if upload.error}
	<div class="mx-auto flex max-w-6xl items-center gap-3 px-4 pt-3 text-sm text-red-900" role="alert">
		<span>{t('upload.failed', { name: upload.error })}</span>
		<button type="button" class="btn" onclick={() => (upload.error = null)}>{t('common.close')}</button>
	</div>
{/if}
