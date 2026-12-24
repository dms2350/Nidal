<script lang="ts">
	import { i18n, t } from '#lib/i18n/index.svelte.ts';
	import { HELP } from '#lib/help.ts';
</script>

<svelte:head><title>{t('nav.help')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.help')}</h1>
<p class="mb-3 text-sm">{t('help.more')} <a class="link" href="https://github.com/dms2350/Nidal" target="_blank" rel="noreferrer">github.com/dms2350/Nidal</a></p>
{#each Object.entries(HELP) as [id, text] (id)}
	{@const { title, body } = text[i18n.lang]}
	<section class="card mt-3 scroll-mt-16 target:border-teal-400" {id} aria-labelledby="{id}-h">
		<h2 id="{id}-h">{title}</h2>
		{#each body as p, i (i)}<p class="mt-2 text-sm">{p}</p>{/each}
	</section>
{/each}
