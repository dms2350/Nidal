<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type TokenCreated, type TokenInfo, type UserView } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import StateDot from '#lib/components/StateDot.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime, lastDay, lastDayEnd } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can, session } from '#lib/session.svelte.ts';

	let tokens = $state.raw<TokenInfo[]>([]);
	let users = $state.raw<UserView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);
	/** Recién creado: es la única vez que se ve. */
	let created = $state.raw<TokenCreated | null>(null);

	let editing = $state.raw<TokenInfo | null>(null);
	let form = $state<HTMLFormElement>();
	let owner = $state('');
	let name = $state('');
	let comment = $state('');
	let expires = $state('');
	let fieldErr = $state<Record<string, string>>({});

	// Quien gestiona usuarios ve y crea los de todos.
	let all = $derived(can('User.Modify'));

	async function load() {
		try {
			const [list, people] = await Promise.all([
				api<TokenInfo[]>('GET', `/api/tokens?all=${all}`),
				all ? api<UserView[]>('GET', '/api/users') : []
			]);
			tokens = list.filter((x) => !x.revoked_at);
			users = people;
			owner ||= session.me?.id ?? '';
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	function edit(x: TokenInfo | null) {
		editing = x;
		name = '';
		comment = x?.comment ?? '';
		expires = lastDay(x?.expires_at);
		fieldErr = {};
		if (x) form?.scrollIntoView({ block: 'nearest' });
	}

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		fieldErr = {};
		try {
			await f();
			await load();
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) fieldErr = Object.fromEntries(e.fields.map((f) => [f.field, f.message]));
			else error = errorText(e);
		}
		busy = false;
	}

	function save(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			// La hora exacta de una caducidad puesta por la API se conserva si no se cambia el día.
			const same = editing && expires === lastDay(editing.expires_at);
			const details = { comment, expires_at: same ? editing?.expires_at : lastDayEnd(expires) };
			created = null;
			if (editing) await api('PUT', `/api/tokens/${editing.id}`, details);
			else created = await api<TokenCreated>('POST', '/api/tokens', { name: name.trim(), user_id: owner, ...details });
			edit(null);
		});
	}

	function revoke(x: TokenInfo) {
		if (!confirm(t('tok.confirmRevoke', { name: x.name }))) return;
		act(async () => {
			await api('DELETE', `/api/tokens/${x.id}`);
			if (editing?.id === x.id) edit(null);
			if (created?.id === x.id) created = null;
		});
	}

	const expired = (x: TokenInfo) => !!x.expires_at && x.expires_at * 1000 <= Date.now();
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-800">{fieldErr[field]}</p>{/if}
{/snippet}

<svelte:head><title>{t('nav.tokens')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.tokens')}</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-600">{t('tok.intro')}</p>
<ErrorBanner message={error} />

{#if created}
	<section class="card mt-3" role="status">
		<h2>{t('tok.created', { name: created.name })}</h2>
		<p class="text-sm">{t('tok.once')}</p>
		<input class="input mt-2 w-full font-mono" readonly value={created.token} aria-label={t('tok.token')} onfocus={(e) => e.currentTarget.select()} />
		<button type="button" class="btn btn-sm mt-2" onclick={() => (created = null)}>{t('common.close')}</button>
	</section>
{/if}

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('users.fullName')}</th><th>{t('users.user')}</th><th>{t('users.expires')}</th><th>{t('tok.lastUsed')}</th><th>{t('tok.createdAt')}</th><th>{t('nt.comment')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
		<tbody>
			{#each tokens as x (x.id)}
				<tr class={[expired(x) && 'opacity-60']}>
					<td><StateDot state={expired(x) ? 'stopped' : 'running'} text={t(expired(x) ? 'users.expired' : 'nt.on')} /> {x.name}</td>
					<td>{x.username}</td>
					<td>{x.expires_at ? formatTime(x.expires_at - 1) : t('users.never')}</td>
					<td>{x.last_used_at ? formatTime(x.last_used_at) : t('users.never')}</td>
					<td>{formatTime(x.created_at)}</td>
					<td class="text-sm whitespace-normal">{x.comment}</td>
					<td>
						<Actions
							of={x.name}
							items={[
								{ icon: 'edit', label: t('common.edit'), name: t('nt.editLabel', { name: x.name }), run: () => edit(x) },
								{ icon: 'trash', label: t('tok.revoke'), name: t('tok.revokeLabel', { name: x.name }), danger: true, disabled: busy, run: () => revoke(x) }
							]}
						/>
					</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="text-center text-slate-600">{error || loaded ? '–' : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

<form class="card mt-4 grid gap-3 sm:grid-cols-3" bind:this={form} onsubmit={save}>
	<h2 class="sm:col-span-3">{editing ? t('nt.editLabel', { name: editing.name }) : t('tok.new')}</h2>
	{#if !editing}
		<div>
			<label for="tname" class="mb-1 block text-sm font-medium">{t('users.fullName')}</label>
			<input id="tname" class="input" required maxlength="64" autocomplete="off" bind:value={name} aria-describedby="tname-help" aria-invalid={!!fieldErr.name} />
			<p id="tname-help" class="mt-1 text-xs text-slate-600">{t('tok.nameHelp')}</p>
			{@render problem('name')}
		</div>
		{#if all}
			<div>
				<label for="towner" class="mb-1 block text-sm font-medium">{t('users.user')}</label>
				<select id="towner" class="input" required bind:value={owner}>
					{#each users as u (u.id)}<option value={u.id}>{u.username}</option>{/each}
				</select>
			</div>
		{/if}
	{/if}
	<div>
		<label for="texp" class="mb-1 block text-sm font-medium">{t('users.lastDay')}</label>
		<input id="texp" class="input" type="date" bind:value={expires} aria-describedby="texp-help" />
		<p id="texp-help" class="mt-1 text-xs text-slate-600">{t('tok.lastDayHelp')}</p>
	</div>
	<div>
		<label for="tcomment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
		<input id="tcomment" class="input" maxlength="200" bind:value={comment} aria-invalid={!!fieldErr.comment} />
		{@render problem('comment')}
	</div>
	<div class="flex gap-2 sm:col-span-3">
		<button class="btn btn-primary" disabled={busy || !loaded}>{t(editing ? 'common.save' : 'common.create')}</button>
		{#if editing}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
	</div>
</form>
