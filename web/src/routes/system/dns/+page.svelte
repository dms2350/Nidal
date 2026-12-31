<script lang="ts">
	import { page } from '$app/state';
	import NodeSettings from '#lib/components/NodeSettings.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
</script>

<svelte:head><title>{t('nav.dnsTime')} · Nidal</title></svelte:head>

<h1>{t('nav.dnsTime')}</h1>
{#key node}<NodeSettings {node} />{/key}
