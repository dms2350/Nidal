<script lang="ts">
	import { page } from '$app/state';
	import NodeSsh from '#lib/components/NodeSsh.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
</script>

<svelte:head><title>{t('nav.ssh')} · Nidal</title></svelte:head>

<h1>{t('nav.ssh')}</h1>
{#key node}<NodeSsh {node} />{/key}
