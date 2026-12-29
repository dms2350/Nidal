<script lang="ts">
	import type { StoreStatus } from '#lib/api/client.ts';
	import { t } from '#lib/i18n/index.svelte.ts';

	let { store }: { store: StoreStatus } = $props();

	const LOOK = {
		disabled: { pill: 'bg-slate-200 text-slate-800', dot: 'bg-slate-500' },
		fails: { pill: 'bg-red-100 text-red-900', dot: 'bg-red-500' },
		ready: { pill: 'bg-green-100 text-green-900', dot: 'bg-green-500' }
	};
	let state = $derived(!store.enabled ? 'disabled' : store.problems.length ? 'fails' : 'ready') as keyof typeof LOOK;
</script>

<span class="inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium {LOOK[state].pill}"><span class="h-1.5 w-1.5 rounded-full {LOOK[state].dot}" aria-hidden="true"></span>{t(`st.${state}`)}</span>
