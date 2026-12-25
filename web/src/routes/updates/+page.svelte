<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type HostUpdates } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let path = $derived(`/api/nodes/${encodeURIComponent(node)}/updates`);
	let updates = $state.raw<HostUpdates | null>(null);
	let error = $state<string | null>(null);
	let asking = $state(false);
	/** Al subir, se vuelve a leer ya, sin esperar al temporizador. */
	let round = $state(0);

	let running = $derived(updates?.state === 'running');

	$effect(() => {
		const from = path;
		void round;
		let stale = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const load = async () => {
			let again = false;
			try {
				const read = await api<HostUpdates>('GET', from);
				if (stale) return;
				updates = read;
				again = read.state === 'running';
				if (!again) error = null;
			} catch (e) {
				if (stale) return;
				// A medias de instalar, el propio Nidal o su nodo pueden tardar en contestar.
				again = running;
				if (!again) error = errorText(e);
			}
			if (again) timer = setTimeout(load, 3000);
		};
		load();
		return () => {
			stale = true;
			clearTimeout(timer);
		};
	});
	$effect(() => {
		void path;
		updates = null;
		error = null;
	});

	async function start(action: 'refresh' | 'install') {
		if (action === 'install' && !confirm(t('up.confirm', { n: updates?.packages.length ?? 0 }))) return;
		asking = true;
		error = null;
		try {
			await api('POST', path, { action });
			round++;
		} catch (e) {
			error = errorText(e);
		}
		asking = false;
	}
</script>

<svelte:head><title>{t('nav.updates')} · Nidal</title></svelte:head>

<div class="mb-4 flex flex-wrap items-center gap-4">
	<h1>{t('nav.updates')}</h1>
	{#if can('Sys.Modify')}
		<div class="flex flex-wrap gap-2">
			<button class="btn" disabled={asking || running || !updates} onclick={() => start('refresh')}>{t('up.refresh')}</button>
			<button class="btn btn-primary" disabled={asking || running || !updates?.packages.length} onclick={() => start('install')}>{t('up.install')}</button>
		</div>
	{/if}
</div>
<ErrorBanner message={error} />

{#if updates}
	<p role="status" class="text-sm text-slate-600">
		{running ? t('up.running') : updates.checked_at ? t('up.checked', { when: formatTime(updates.checked_at) }) : ''}
	</p>
	{#if updates.state === 'failed'}<p class="mt-2 text-sm text-red-800">{t('up.failed')} <a class="underline" href="/system?node={encodeURIComponent(node)}">{t('nav.system')}</a></p>{/if}
	{#if updates.reboot_required}<p class="mt-2 text-sm text-amber-800">{t('up.reboot')} <a class="underline" href="/system?node={encodeURIComponent(node)}">{t('nav.system')}</a></p>{/if}
{/if}

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('up.package')}</th><th>{t('up.current')}</th><th>{t('up.new')}</th><th>{t('sys.description')}</th></tr></thead>
		<tbody>
			{#each updates?.packages ?? [] as p (p.name)}
				<tr>
					<td><code>{p.name}</code>{#if p.security}<span class="ml-2 rounded-full bg-amber-100 px-2 py-0.5 text-xs font-medium text-amber-900">{t('up.security')}</span>{/if}</td>
					<td>{p.current ?? t('up.isNew')}</td>
					<td>{p.new}</td>
					<td class="whitespace-normal">{p.summary}</td>
				</tr>
			{:else}
				<tr><td colspan="4" class="text-center text-slate-600">{updates ? t('up.none') : error ? '–' : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
<p class="mt-3 text-sm text-slate-600">{t('up.note')}</p>
