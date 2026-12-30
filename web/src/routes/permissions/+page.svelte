<script lang="ts">
	import Permissions from '#lib/components/Permissions.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
</script>

<svelte:head><title>{t('nav.grants')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.grants')}</h1>
<p class="max-w-3xl text-sm text-slate-600">{t('users.intro')}</p>
<Permissions />
