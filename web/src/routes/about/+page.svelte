<script lang="ts">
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
		if (!confirm(`¿Actualizar Nidal a la ${about.latest}? El servidor se reiniciará unos segundos; las VMs siguen encendidas.`)) return;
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
		error = `La actualización a la ${upgrading} no terminó en 5 minutos. Mira el detalle en el servidor con: journalctl -u nidal-upgrade`;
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

<svelte:head><title>Acerca de · Nidal</title></svelte:head>

<h1 class="mb-4">Acerca de Nidal</h1>
<ErrorBanner message={error} />
{#if about}
	<section class="card max-w-2xl" aria-label="Versión">
		<dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
			<dt class="text-slate-600">Versión instalada</dt>
			<dd>{about.version}</dd>
			<dt class="text-slate-600">Última publicada</dt>
			<dd>
				{#if about.update_available}
					<strong class="text-red-700">{about.latest} (hay una versión nueva)</strong>
				{:else if about.latest}
					{about.latest} · estás al día
				{:else}
					no se pudo consultar (sin Internet o consulta desactivada con <code>NIDAL_UPDATE_CHECK=false</code>)
				{/if}
			</dd>
		</dl>
		{#if about.update_available}
			<div class="mt-3 rounded border border-red-200 bg-red-50 p-3 text-sm">
				<p>
					<a class="font-medium text-red-800 underline" href={about.release_url} target="_blank" rel="noopener noreferrer">Ver las novedades de la {about.latest}</a>.
					Las VMs y los datos se conservan; las VMs en marcha siguen encendidas.
				</p>
				{#if can('Sys.Modify')}
				<button type="button" class="btn btn-primary mt-2" onclick={upgrade} disabled={upgrading !== null}>
					{upgrading ? `Actualizando a la ${upgrading}…` : `Actualizar a la ${about.latest}`}
				</button>
				{/if}
				{#if upgrading}
					<p class="mt-2" role="status">
						Descargando, comprobando e instalando el paquete. El servidor se reiniciará y esta página se recargará sola.
					</p>
				{/if}
				<details class="mt-2">
					<summary class="cursor-pointer">O actualiza a mano en el servidor (como root)</summary>
					<pre class="mt-2 overflow-x-auto rounded bg-white p-2 text-xs"><code>curl -LO https://github.com/dms2350/Nidal/releases/download/v{about.latest}/{deb}
apt install ./{deb}</code></pre>
				</details>
			</div>
		{/if}
	</section>
	<section class="card mt-4 max-w-2xl text-sm" aria-label="Proyecto">
		<p>Plataforma ligera de virtualización con QEMU/KVM. Software libre bajo licencia AGPL-3.0.</p>
		<p class="mt-1"><a class="underline" href="https://github.com/dms2350/Nidal" target="_blank" rel="noopener noreferrer">Código fuente y documentación en GitHub</a></p>
	</section>
{:else if !error}
	<p role="status">Cargando…</p>
{/if}
