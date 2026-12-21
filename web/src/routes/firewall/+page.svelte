<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import FirewallEditor from '#lib/components/FirewallEditor.svelte';
</script>

<svelte:head><title>{t('nav.firewall')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('dcfw.title')}</h1>
<section class="card">
	<p class="mb-2 text-sm text-slate-600">{t('dcfw.intro')}</p>
	<FirewallEditor url="/api/firewall" />
</section>
