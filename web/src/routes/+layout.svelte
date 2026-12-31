<script lang="ts">
	import '../app.css';
	import favicon from '#lib/assets/favicon.svg';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { api, setUnauthorizedHandler } from '#lib/api/client.ts';
	import { loadSession, session } from '#lib/session.svelte.ts';
	import Nav from '#lib/components/Nav.svelte';
	import UploadStatus from '#lib/components/UploadStatus.svelte';
	import BulkStatus from '#lib/components/BulkStatus.svelte';
	import { panelSpace } from '#lib/stores/panel.svelte.ts';
	import TaskPanel from '#lib/components/TaskPanel.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();
	/** Páginas que se ven sin sesión. */
	const OPEN = ['/login', '/confirm'];
	let onLogin = $derived(OPEN.includes(page.url.pathname));
	// Los paneles y las tablas usan todo el ancho; los formularios, no: serían campos larguísimos.
	let wide = $derived(/^\/(nodes(\/.*)?|vms|tasks|search|storage)?$/.test(page.url.pathname));

	let withPanel = $derived(!page.url.pathname.startsWith('/tasks'));

	// La consola en su propia ventana: sin menú ni panel.
	let bare = $derived(page.url.pathname.startsWith('/console/'));

	setUnauthorizedHandler(() => {
		session.me = null;
		if (!OPEN.includes(location.pathname)) goto('/login');
	});
	onMount(loadSession);

	async function logout() {
		try {
			await api('POST', '/api/auth/logout');
		} finally {
			session.me = null;
			goto('/login');
		}
	}
</script>

<svelte:head>
	<link rel="icon" href={favicon} type="image/svg+xml" />
</svelte:head>

<a href="#main" class="sr-only focus:not-sr-only focus:absolute focus:z-10 focus:bg-white focus:p-2">{t('layout.skip')}</a>
{#if session.me && !bare}
	<Nav username={session.me.username} onlogout={logout} />
{/if}
<div class={session.me && !bare ? 'pt-12 md:pb-[var(--panel)] lg:pl-[26rem]' : ''} style:--panel="{withPanel ? panelSpace() + 16 : 16}px">
	{#if session.me && page.url.pathname !== '/images'}<UploadStatus />{/if}
	{#if session.me}<BulkStatus />{/if}
	<main id="main" class="mx-auto px-4 py-4 {wide || bare ? '' : 'max-w-6xl'}">
		{#if session.ready && (session.me || onLogin)}
			<!-- Al pasar de una VM, nodo o tarea a otra la página se crea de nuevo: sin esto conservaría los datos y formularios de la anterior. -->
			{#key page.url.pathname}{@render children()}{/key}
		{:else if !session.ready}
			<p class="text-slate-600" role="status">{t('layout.loading')}</p>
		{/if}
	</main>
</div>
{#if session.me && withPanel && !bare}<TaskPanel />{/if}
