<script lang="ts">
	import { afterNavigate } from '$app/navigation';
	import { t } from '#lib/i18n/index.svelte.ts';
	import Icon from './Icon.svelte';
	import LangSelect from './LangSelect.svelte';
	import ThemeToggle from './ThemeToggle.svelte';

	let { username, onlogout }: { username: string; onlogout: () => void } = $props();

	let menu = $state<HTMLDetailsElement>();
	const close = () => menu && (menu.open = false);
	afterNavigate(close);
	const row = 'flex items-center gap-2 rounded px-3 py-1.5';
</script>

<svelte:window
	onclick={(e) => !menu?.contains(e.target as Node) && close()}
	onkeydown={(e) => {
		if (e.key !== 'Escape' || !menu?.open) return;
		close();
		menu.querySelector('summary')?.focus();
	}}
/>

<details bind:this={menu} class="relative">
	<summary class="btn flex cursor-pointer list-none items-center gap-2 whitespace-nowrap" aria-label={t('nav.userMenu', { name: username })}>
		<Icon name="users" size={14} /><span class="hidden max-w-32 truncate md:inline">{username}</span><span class="text-xs text-slate-500" aria-hidden="true">▾</span>
	</summary>
	<div class="absolute top-full right-0 z-50 mt-1 w-56 rounded-md border border-slate-200 bg-white p-1 text-sm shadow-lg">
		<p class="truncate px-3 py-1 text-xs font-semibold text-slate-500">{username}</p>
		<a href="/account" class="{row} hover:bg-slate-100"><Icon name="lock" />{t('nav.accountPw')}</a>
		<div class="{row} justify-between"><span>{t('lang.label')}</span><LangSelect /></div>
		<div class="{row} justify-between"><span>{t('theme.label')}</span><ThemeToggle /></div>
		<div class="my-1 border-t border-slate-200"></div>
		<button type="button" class="{row} w-full text-left hover:bg-slate-100" onclick={onlogout}>{t('nav.logout')}</button>
	</div>
</details>
