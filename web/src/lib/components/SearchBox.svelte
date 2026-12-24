<script lang="ts">
	import { goto } from '$app/navigation';
	import type { SearchRow } from '#lib/search.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import Icon from './Icon.svelte';
	import { dot, label } from './StateBadge.svelte';

	let { find }: { find: (q: string) => SearchRow[] } = $props();

	const MAX = 10;
	const ICON = { node: 'server', vm: 'vm', net: 'net', store: 'disk' } as const;
	let query = $state('');
	let open = $state(false);
	let form = $state<HTMLFormElement>();
	let rows = $derived(query.trim() ? find(query) : []);

	function close() {
		open = false;
	}
	function keydown(e: KeyboardEvent) {
		if (e.key === 'Escape' && open) {
			form?.querySelector('input')?.focus();
			close();
		}
		if (!open || (e.key !== 'ArrowDown' && e.key !== 'ArrowUp')) return;
		e.preventDefault();
		const all = [...(form?.querySelectorAll<HTMLElement>('input, a') ?? [])];
		const i = all.indexOf(document.activeElement as HTMLElement) + (e.key === 'ArrowDown' ? 1 : -1);
		all[(i + all.length) % all.length]?.focus();
	}
</script>

<!-- El foco dentro del buscador lo mantiene abierto; al salir, se cierra. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions (las flechas y Escape llegan desde el campo y los enlaces) -->
<form
	bind:this={form}
	role="search"
	class="relative hidden items-center sm:flex"
	onsubmit={(e) => {
		e.preventDefault();
		close();
		goto(`/search?q=${encodeURIComponent(query)}`);
	}}
	onkeydown={keydown}
	onfocusout={(e) => !form?.contains(e.relatedTarget as Node | null) && close()}
>
	<label class="relative">
		<span class="sr-only">{t('nav.search')}</span>
		<span class="pointer-events-none absolute top-1/2 left-2 -translate-y-1/2 text-slate-500"><Icon name="search" size={14} /></span>
		<input
			type="search"
			bind:value={query}
			placeholder={t('nav.search')}
			autocomplete="off"
			class="w-48 rounded border border-slate-300 bg-white py-1 pr-2 pl-7 text-sm md:w-64"
			oninput={() => (open = true)}
			onfocus={() => (open = true)}
		/>
	</label>
	{#if open && query.trim()}
		<div class="absolute top-full left-0 z-50 mt-1 w-80 rounded-md border border-slate-200 bg-white p-1 text-sm shadow-lg">
			<p class="sr-only" role="status">{t('search.count', { n: rows.length })}</p>
			<ul>
				{#each rows.slice(0, MAX) as r (r.kind + r.id)}
					<li>
						<a href={r.href} class="flex items-center gap-2 rounded px-2 py-1.5 hover:bg-slate-100 focus:bg-slate-100" onclick={close}>
							<Icon name={ICON[r.kind]} size={14} /><span class="truncate">{r.name}</span>
							{#if r.vm}<span class="h-2 w-2 shrink-0 rounded-full {dot[r.vm.observed_state]}" title={label(r.vm.observed_state)}></span>{/if}
							<span class="ml-auto shrink-0 text-xs text-slate-500">{t(`search.kind.${r.kind}`)}{r.vm && r.node ? ` · ${r.node}` : ''}</span>
						</a>
					</li>
				{:else}
					<li class="px-2 py-1.5 text-slate-600">{t('search.none')}</li>
				{/each}
			</ul>
			{#if rows.length > MAX}<a href="/search?q={encodeURIComponent(query)}" class="link block px-2 py-1.5" onclick={close}>{t('search.all', { n: rows.length })}</a>{/if}
		</div>
	{/if}
</form>
