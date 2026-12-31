<script lang="ts">
	import type { ConfigForm } from '#lib/container.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	/** Lo que comparten el alta y la ficha: IPv6, DNS y anidamiento. */
	let { config = $bindable(), problem }: { config: ConfigForm; problem: (field: string) => string | undefined } = $props();
</script>

<div class="grid gap-3 sm:grid-cols-2">
	<div>
		<label for="ct-ip6" class="mb-1 block text-sm font-medium">IPv6</label>
		<select id="ct-ip6" class="input" bind:value={config.ip6}>
			<option value="auto">{t('ct.ip6Auto')}</option>
			<option value="static">{t('ct.ip6Static')}</option>
			<option value="none">{t('ct.ip6None')}</option>
		</select>
	</div>
	{#if config.ip6 === 'static'}
		<div>
			<label for="ct-ip6a" class="mb-1 block text-sm font-medium">{t('ct.ip6Address')}</label>
			<input id="ct-ip6a" class="input font-mono" placeholder="fd00::10/64" bind:value={config.ip6Address} aria-invalid={!!problem('ip6')} aria-describedby="ct-ip6e" />
			<p id="ct-ip6e" class="mt-1 text-sm text-red-800">{problem('ip6') ?? ''}</p>
		</div>
		<div>
			<label for="ct-gw6" class="mb-1 block text-sm font-medium">{t('ct.gateway6')}</label>
			<input id="ct-gw6" class="input font-mono" placeholder="fd00::1" bind:value={config.gateway6} aria-invalid={!!problem('gateway6')} aria-describedby="ct-gw6e" />
			<p id="ct-gw6e" class="mt-1 text-sm text-red-800">{problem('gateway6') ?? ''}</p>
		</div>
	{/if}
	<div>
		<label for="ct-dns" class="mb-1 block text-sm font-medium">{t('ct.dns')}</label>
		<input id="ct-dns" class="input font-mono" placeholder="192.168.1.1, 1.1.1.1" bind:value={config.dns} aria-invalid={!!problem('dns')} aria-describedby="ct-dnse" />
		<p id="ct-dnse" class="mt-1 text-sm {problem('dns') ? 'text-red-800' : 'text-slate-600'}">{problem('dns') ?? t('ct.dnsHelp')}</p>
	</div>
	<div>
		<label for="ct-search" class="mb-1 block text-sm font-medium">{t('ct.search')}</label>
		<input id="ct-search" class="input font-mono" placeholder="casa.lan" bind:value={config.search} />
	</div>
</div>
<div>
	<label class="flex items-center gap-2 text-sm font-medium"><input type="checkbox" bind:checked={config.nesting} aria-describedby="ct-nest" /> {t('ct.nesting')}</label>
	<p id="ct-nest" class="mt-1 text-sm text-slate-600">{t('ct.nestingHelp')}</p>
</div>
