<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type Instance, type Options } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import ProxySettings from '#lib/components/ProxySettings.svelte';
	import Tag from '#lib/components/Tag.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { options } from '#lib/options.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	const LIMITS = ['general', 'backup', 'restore', 'migration', 'move_disks'] as const;

	let loaded = $state(false);
	let error = $state<string | null>(null);
	let fieldErr = $state<Record<string, string>>({});
	let busy = $state(false);
	let done = $state(false);

	let notice = $state('');
	let mac = $state('');
	let colors = $state<Record<string, string>>({});
	let tags = $state.raw<string[]>([]);
	let lang = $state<Options['notice_lang']>('es');
	let limits = $state<Partial<Options["limits"] & {}>>({});

	let editable = $derived(can('Sys.Modify'));

	function show(o: Options) {
		options.value = o;
		notice = o.login_notice ?? '';
		mac = o.mac_prefix ?? '';
		colors = { ...o.tag_colors };
		lang = o.notice_lang;
		limits = { ...o.limits };
	}

	onMount(async () => {
		try {
			const [o, vms] = await Promise.all([api<Options>('GET', '/api/options'), api<Instance[]>('GET', '/api/instances')]);
			show(o);
			tags = [...new Set([...vms.flatMap((v) => v.tags), ...Object.keys(colors)])].sort();
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	});

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = null;
		done = false;
		fieldErr = {};
		try {
			show(await api<Options>('PUT', '/api/options', { login_notice: notice, mac_prefix: mac, tag_colors: colors, notice_lang: lang, limits }));
			done = true;
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-800">{fieldErr[field]}</p>{/if}
{/snippet}

<svelte:head><title>{t('nav.options')} · Nidal</title></svelte:head>

<h1 class="mb-3">{t('nav.options')}</h1>
<ErrorBanner message={error} />

<!-- Sin las opciones guardadas a la vista no hay formulario: guardarlo vacío las borraría. -->
{#if loaded}
	<form class="card grid max-w-2xl gap-5" onsubmit={save}>
		<div>
			<label for="o-notice" class="mb-1 block text-sm font-medium">{t('opt.notice')}</label>
			<textarea id="o-notice" class="input h-28 w-full" maxlength="2000" readonly={!editable} bind:value={notice} aria-describedby="o-notice-help"></textarea>
			<p id="o-notice-help" class="mt-1 text-xs text-slate-600">{t('opt.noticeHelp')}</p>
			{@render problem('login_notice')}
		</div>
		<div>
			<label for="o-mac" class="mb-1 block text-sm font-medium">{t('opt.mac')}</label>
			<input id="o-mac" class="input w-40 font-mono" required readonly={!editable} bind:value={mac} aria-describedby="o-mac-help" aria-invalid={!!fieldErr.mac_prefix} />
			<p id="o-mac-help" class="mt-1 text-xs text-slate-600">{t('opt.macHelp')}</p>
			{@render problem('mac_prefix')}
		</div>
		<div>
			<label for="o-lang" class="mb-1 block text-sm font-medium">{t('opt.noticeLang')}</label>
			<select id="o-lang" class="input w-40" disabled={!editable} bind:value={lang} aria-describedby="o-lang-help">
				<option value="es">Español</option>
				<option value="en">English</option>
			</select>
			<p id="o-lang-help" class="mt-1 text-xs text-slate-600">{t('opt.noticeLangHelp')}</p>
		</div>
		<fieldset>
			<legend class="text-sm font-medium">{t('opt.colors')}</legend>
			{#each tags as tag (tag)}
				<div class="mt-2 flex items-center gap-3">
					<input type="color" class="h-8 w-12" disabled={!editable} aria-label={t('opt.colorOf', { tag })} bind:value={() => colors[tag] ?? '#e2e8f0', (c) => (colors[tag] = c)} />
					<Tag {tag} color={colors[tag]} />
					<Actions of={tag} items={[editable && !!colors[tag] && { icon: 'close', label: t('opt.noColor'), name: t('opt.noColorOf', { tag }), run: () => delete colors[tag] }]} />
				</div>
			{:else}
				<p class="text-sm text-slate-600">{t('opt.noTags')}</p>
			{/each}
			{@render problem('tag_colors')}
		</fieldset>
		<fieldset aria-describedby="o-limits-help">
			<legend class="text-sm font-medium">{t('opt.limits')}</legend>
			<p id="o-limits-help" class="mt-1 text-xs text-slate-600">{t('opt.limitsHelp')}</p>
			<div class="mt-2 grid grid-cols-2 gap-3 sm:grid-cols-3">
				{#each LIMITS as k (k)}
					<div>
						<label for="o-limit-{k}" class="mb-1 block text-sm">{t(`opt.limit.${k}`)}</label>
						<input id="o-limit-{k}" type="number" min="0" max="100000" class="input" readonly={!editable} placeholder={t(k === 'general' ? 'opt.noLimit' : 'opt.asGeneral')} bind:value={limits[k]} aria-invalid={!!fieldErr[`limits.${k}`]} />
						{@render problem(`limits.${k}`)}
					</div>
				{/each}
			</div>
		</fieldset>
		{#if editable}
			<div class="flex items-center gap-3">
				<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
				{#if done}<p role="status" class="text-sm text-green-800">{t('common.ok')}</p>{/if}
			</div>
		{/if}
	</form>
	<ProxySettings />
{:else if !error}
	<p>{t('layout.loading')}</p>
{/if}
