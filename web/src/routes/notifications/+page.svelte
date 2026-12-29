<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type NotifyTarget } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';

	const KIND = { webhook: 'Webhook', gotify: 'Gotify', smtp: 'SMTP' } as const;
	const PORT = { starttls: 587, tls: 465, none: 25 } as const;
	const TOPICS = ['backups', 'tasks', 'nodes', 'space'] as const;

	let targets = $state.raw<NotifyTarget[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let done = $state('');
	let busy = $state(false);

	// Destino que se está editando, en el mismo formulario.
	let editing = $state<NotifyTarget | null>(null);
	let form = $state<HTMLFormElement>();
	let name = $state('');
	let kind = $state<NotifyTarget['kind']>('webhook');
	let url = $state('');
	let token = $state('');
	let server = $state('');
	let port = $state<number | null>(587);
	let encryption = $state<keyof typeof PORT>('starttls');
	let username = $state('');
	let from = $state('');
	let to = $state('');
	let comment = $state('');
	let enabled = $state(true);
	let topics = $state<NotifyTarget['topics']>([...TOPICS]);
	let fieldErr = $state<Record<string, string>>({});

	async function load() {
		try {
			targets = await api<NotifyTarget[]>('GET', '/api/notify-targets');
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	function edit(x: NotifyTarget | null) {
		editing = x;
		name = x?.name ?? '';
		kind = x?.kind ?? 'webhook';
		url = token = '';
		server = x?.smtp?.server ?? '';
		encryption = x?.smtp?.encryption ?? 'starttls';
		port = x?.smtp?.port ?? PORT[encryption];
		username = x?.smtp?.username ?? '';
		from = x?.smtp?.from ?? '';
		to = x?.smtp?.to.join(', ') ?? '';
		comment = x?.comment ?? '';
		enabled = x?.enabled ?? true;
		topics = [...(x?.topics ?? TOPICS)];
		fieldErr = {};
		if (x) form?.scrollIntoView({ block: 'nearest' });
	}

	async function act(f: () => Promise<unknown>) {
		error = null;
		done = '';
		fieldErr = {};
		busy = true;
		try {
			await f();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	function save(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			// Sin URL o clave escritas, siguen las que hay.
			const smtp = kind === 'smtp' ? { server, port: port ?? 0, encryption, username, from, to: to.split(',') } : undefined;
			const body = { name, kind, url: url || undefined, token: token || undefined, smtp, comment, enabled, topics };
			if (editing) await api('PUT', `/api/notify-targets/${editing.id}`, body);
			else await api('POST', '/api/notify-targets', body);
			edit(null);
			await load();
		});
	}

	const test = (x: NotifyTarget) =>
		act(async () => {
			await api('POST', `/api/notify-targets/${x.id}/test`);
			done = t('nt.tested', { name: x.name });
		});

	function remove(x: NotifyTarget) {
		if (!confirm(t('nt.confirmRemove', { name: x.name }))) return;
		act(async () => {
			await api('DELETE', `/api/notify-targets/${x.id}`);
			if (editing?.id === x.id) edit(null);
			await load();
		});
	}
</script>

{#snippet secret(label: 'nt.token' | 'nt.password')}
	<div>
		<label for="ntoken" class="mb-1 block text-sm font-medium">{t(label)}</label>
		<input id="ntoken" class="input" type="password" autocomplete="off" bind:value={token} placeholder={editing ? t('nt.keep') : undefined} aria-invalid={!!fieldErr.token} />
		{#if fieldErr.token}<p class="mt-1 text-sm text-red-400">{fieldErr.token}</p>{/if}
	</div>
{/snippet}

<svelte:head><title>{t('nav.notifications')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.notifications')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('nt.intro')}</p>
<ErrorBanner message={error} />
<p role="status" class="text-sm">{done}</p>

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('col.name')}</th><th>{t('bk.kind')}</th><th>{t('nt.address')}</th><th>{t('col.state')}</th><th>{t('nt.topics')}</th><th>{t('nt.comment')}</th>{#if can('Sys.Modify')}<th><span class="sr-only">{t('col.actions')}</span></th>{/if}</tr></thead>
		<tbody>
			{#each targets as x (x.id)}
				<tr class={[!x.enabled && 'opacity-60']}>
					<td>{x.name}</td>
					<td>{KIND[x.kind]}</td>
					<td><code class="text-xs">{x.address}</code></td>
					<td>{t(x.enabled ? 'nt.on' : 'nt.off')}</td>
					<td class="text-sm whitespace-normal">{x.topics.length === TOPICS.length ? t('nt.allTopics') : x.topics.map((k) => t(`nt.topic.${k}`)).join(', ')}</td>
					<td class="text-sm whitespace-normal">{x.fixed ? t('nt.fixed') : x.comment}</td>
					{#if can('Sys.Modify')}
						<td>
							<div class="flex gap-1">
								<button type="button" class="btn btn-sm" disabled={busy} aria-label={t('nt.testLabel', { name: x.name })} onclick={() => test(x)}>{t('nt.test')}</button>
								{#if !x.fixed}
									<button type="button" class="btn btn-sm" aria-label={t('nt.editLabel', { name: x.name })} onclick={() => edit(x)}>{t('common.edit')}</button>
									<button type="button" class="btn btn-sm btn-danger" disabled={busy} aria-label={t('nt.removeLabel', { name: x.name })} onclick={() => remove(x)}>{t('st.remove')}</button>
								{/if}
							</div>
						</td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{error ? '–' : loaded ? t('nt.none') : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

{#if can('Sys.Modify')}
	<form class="card mt-4 grid gap-3 sm:grid-cols-3" bind:this={form} onsubmit={save}>
		<h2 class="sm:col-span-3">{editing ? t('nt.editLabel', { name: editing.name }) : t('nt.add')}</h2>
		{#if editing}<p class="text-sm text-slate-600 sm:col-span-3">{t(kind === 'smtp' ? 'nt.keepMail' : 'nt.keepHelp')}</p>{/if}
		<div>
			<label for="nkind" class="mb-1 block text-sm font-medium">{t('bk.kind')}</label>
			<select id="nkind" class="input" bind:value={kind} disabled={!!editing}>{#each Object.entries(KIND) as [k, label] (k)}<option value={k}>{label}</option>{/each}</select>
		</div>
		<div>
			<label for="nname" class="mb-1 block text-sm font-medium">{t('col.name')}</label>
			<input id="nname" class="input" bind:value={name} maxlength="64" aria-invalid={!!fieldErr.name} />
			{#if fieldErr.name}<p class="mt-1 text-sm text-red-400">{fieldErr.name}</p>{/if}
		</div>
		<div>
			<label for="ncomment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
			<input id="ncomment" class="input" bind:value={comment} maxlength="200" aria-invalid={!!fieldErr.comment} />
			{#if fieldErr.comment}<p class="mt-1 text-sm text-red-400">{fieldErr.comment}</p>{/if}
		</div>
		{#if kind === 'smtp'}
			<div>
				<label for="nserver" class="mb-1 block text-sm font-medium">{t('nt.server')}</label>
				<input id="nserver" class="input" autocomplete="off" bind:value={server} placeholder="smtp.ejemplo.com" aria-invalid={!!fieldErr.server} />
				{#if fieldErr.server}<p class="mt-1 text-sm text-red-400">{fieldErr.server}</p>{/if}
			</div>
			<div>
				<label for="nenc" class="mb-1 block text-sm font-medium">{t('nt.encryption')}</label>
				<select id="nenc" class="input" bind:value={encryption} onchange={() => (port = PORT[encryption])} aria-invalid={!!fieldErr.encryption}>
					<option value="starttls">STARTTLS</option><option value="tls">TLS</option><option value="none">{t('nt.noEncryption')}</option>
				</select>
				{#if fieldErr.encryption}<p class="mt-1 text-sm text-red-400">{fieldErr.encryption}</p>{/if}
			</div>
			<div>
				<label for="nport" class="mb-1 block text-sm font-medium">{t('nt.port')}</label>
				<input id="nport" class="input" autocomplete="off" bind:value={port} type="number" min="1" max="65535" required aria-invalid={!!fieldErr.port} />
				{#if fieldErr.port}<p class="mt-1 text-sm text-red-400">{fieldErr.port}</p>{/if}
			</div>
			<div>
				<label for="nuser" class="mb-1 block text-sm font-medium">{t('nt.username')}</label>
				<input id="nuser" class="input" autocomplete="off" bind:value={username} aria-invalid={!!fieldErr.username} />
				{#if fieldErr.username}<p class="mt-1 text-sm text-red-400">{fieldErr.username}</p>{/if}
			</div>
			{@render secret('nt.password')}
			<div>
				<label for="nfrom" class="mb-1 block text-sm font-medium">{t('nt.from')}</label>
				<input id="nfrom" class="input" autocomplete="off" bind:value={from} placeholder="nidal@ejemplo.com" aria-invalid={!!fieldErr.from} />
				{#if fieldErr.from}<p class="mt-1 text-sm text-red-400">{fieldErr.from}</p>{/if}
			</div>
			<div class="sm:col-span-3">
				<label for="nto" class="mb-1 block text-sm font-medium">{t('nt.to')}</label>
				<input id="nto" class="input" autocomplete="off" bind:value={to} aria-invalid={!!fieldErr.to} />
				{#if fieldErr.to}<p class="mt-1 text-sm text-red-400">{fieldErr.to}</p>{/if}
			</div>
		{:else}
		<div class="sm:col-span-2">
			<label for="nurl" class="mb-1 block text-sm font-medium">{t(kind === 'gotify' ? 'nt.gotifyUrl' : 'nt.url')}</label>
			<input id="nurl" class="input" autocomplete="off" bind:value={url} placeholder={editing ? t('nt.keep') : kind === 'gotify' ? 'https://gotify.lan' : 'https://hooks.lan/nidal'} aria-invalid={!!fieldErr.url} />
			{#if fieldErr.url}<p class="mt-1 text-sm text-red-400">{fieldErr.url}</p>{/if}
		</div>
		{#if kind === 'gotify'}{@render secret('nt.token')}{/if}
		{/if}
		<fieldset class="sm:col-span-3">
			<legend class="mb-1 text-sm font-medium">{t('nt.topics')}</legend>
			<div class="flex flex-wrap gap-3">
				{#each TOPICS as k (k)}<label class="flex items-center gap-1"><input type="checkbox" bind:group={topics} value={k} /> {t(`nt.topic.${k}`)}</label>{/each}
			</div>
			{#if fieldErr.topics}<p class="mt-1 text-sm text-red-400">{fieldErr.topics}</p>{/if}
		</fieldset>
		<label class="flex items-center gap-2 sm:col-span-3"><input type="checkbox" bind:checked={enabled} /> {t('nt.on')}</label>
		<div class="flex gap-2 sm:col-span-3">
			<button class="btn btn-primary" disabled={busy}>{t(editing ? 'common.save' : 'nt.add')}</button>
			{#if editing}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
		</div>
	</form>
{/if}
