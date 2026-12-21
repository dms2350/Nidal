<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, errorText, type AboutView, type UpgradeStarted } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { can } from '#lib/session.svelte.ts';

	let about = $state<AboutView>();
	let error = $state<string | null>(null);
	/** Versión que se está instalando; mientras no es null el botón queda deshabilitado. */
	let upgrading = $state<string | null>(null);

	/** apt reinicia el servidor: se espera a que /api/health responda con la versión nueva. */
	const WAIT_MS = 5 * 60_000;

	async function serverVersion(): Promise<string | null> {
		try {
			const res = await fetch('/api/health', { cache: 'no-store' });
			return res.ok ? ((await res.json()) as { version: string }).version : null;
		} catch {
			return null; // reiniciándose
		}
	}

	async function upgrade() {
		if (!about?.latest) return;
		if (!confirm(t('about.confirm', { v: about.latest }))) return;
		error = null;
		upgrading = about.latest;
		try {
			upgrading = (await api<UpgradeStarted>('POST', '/api/about/upgrade')).version;
		} catch (e) {
			error = errorText(e);
			upgrading = null;
			return;
		}
		const deadline = Date.now() + WAIT_MS;
		while (Date.now() < deadline) {
			await new Promise((r) => setTimeout(r, 3000));
			if ((await serverVersion()) === upgrading) {
				location.reload();
				return;
			}
		}
		error = t('about.timeout', { v: upgrading });
		upgrading = null;
	}

	onMount(async () => {
		try {
			about = await api<AboutView>('GET', '/api/about');
		} catch (e) {
			error = errorText(e);
		}
	});

	let deb = $derived(about?.latest ? `nidal_${about.latest}-1_amd64.deb` : '');
</script>

<svelte:head><title>{t('nav.about')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('about.title')}</h1>
<ErrorBanner message={error} />
{#if about}
	<section class="card max-w-2xl" aria-label={t('about.version')}>
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			<dt class="text-slate-600">{t('about.installed')}</dt>
			<dd>{about.version}</dd>
			<dt class="text-slate-600">{t('about.latest')}</dt>
			<dd>
				{#if about.update_available}
					<strong class="text-red-700">{about.latest}{t('nav.newVersion')}</strong>
				{:else if about.latest}
					{about.latest} · {t('about.upToDate')}
				{:else}
					{t('about.noCheck')} <code>NIDAL_UPDATE_CHECK=false</code>)
				{/if}
			</dd>
		</dl>
		{#if about.update_available}
			<div class="mt-3 rounded border border-red-200 bg-red-50 p-3 text-sm">
				<p>
					<a class="font-medium text-red-800 underline" href={about.release_url} target="_blank" rel="noopener noreferrer">{t('about.whatsNew', { v: about.latest })}</a>.
					{t('about.keep')}
				</p>
				{#if can('Sys.Modify')}
				<button type="button" class="btn btn-primary mt-2" onclick={upgrade} disabled={upgrading !== null}>
					{upgrading ? t('about.upgrading', { v: upgrading }) : t('about.upgrade', { v: about.latest })}
				</button>
				{/if}
				{#if upgrading}
					<p class="mt-2" role="status">
						{t('about.installing')}
					</p>
				{/if}
				<details class="mt-2">
					<summary class="cursor-pointer">{t('about.manual')}</summary>
					<pre class="mt-2 overflow-x-auto rounded bg-white p-2 text-xs"><code>curl -LO https://github.com/dms2350/Nidal/releases/download/v{about.latest}/{deb}
apt install ./{deb}</code></pre>
				</details>
			</div>
		{/if}
	</section>
	<section class="card mt-4 max-w-2xl text-sm" aria-label={t('about.project')}>
		<p>{t('about.blurb')}</p>
		<p class="mt-1"><a class="underline" href="https://github.com/dms2350/Nidal" target="_blank" rel="noopener noreferrer">{t('about.source')}</a></p>
	</section>
{:else if !error}
	<p role="status">{t('layout.loading')}</p>
{/if}
