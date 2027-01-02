<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { api, errorText, type Instance } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import SerialConsole from '#lib/components/SerialConsole.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import VmActions from '#lib/components/VmActions.svelte';
	import VncConsole from '#lib/components/VncConsole.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { vmLabel } from '#lib/format.ts';

	// La consola sola, sin menús, para tenerla en su propia ventana. `?kind=serial`: la de texto.
	const serial = page.url.searchParams.get('kind') === 'serial';
	let vm = $state<Instance>();
	let error = $state<string | null>(null);
	let loadError = $state<string | null>(null);
	let alive = $derived(vm?.observed_state === 'running' || vm?.observed_state === 'paused');

	async function load() {
		try {
			vm = await api<Instance>('GET', `/api/instances/${page.params.id}`);
			loadError = null;
		} catch (e) {
			loadError = errorText(e);
		}
	}

	onMount(() => {
		load();
		const timer = setInterval(load, 5000);
		return () => clearInterval(timer);
	});
</script>

<svelte:head><title>{vm?.name ?? 'VM'} · {t('tab.console')}</title></svelte:head>

<ErrorBanner message={error ?? loadError} />
{#if vm}
	<div class="mb-3 flex flex-wrap items-center gap-3">
		<div class="flex items-center gap-2"><StateDot state={vm.observed_state} /><h1><a href="/vms/{vm.id}">{vmLabel(vm)}</a></h1></div>
		<VmActions {vm} powerOnly onchange={() => { error = null; load(); }} onerror={(m) => (error = m)} />
	</div>
	{#if !alive}
		<p class="text-sm text-slate-600">{t('vmd.consoleNeedsRun')}</p>
	{:else if serial}
		<SerialConsole id={vm.id} />
	{:else}
		<VncConsole id={vm.id} tall windows={vm.rtc_local} />
	{/if}
{/if}
