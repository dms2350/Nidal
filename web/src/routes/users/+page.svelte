<script lang="ts">
	import { onMount } from 'svelte';
	import { api, ApiError, errorText, type GroupView, type UserView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import UserPermissions from '#lib/components/UserPermissions.svelte';
	import { formatTime, lastDay, lastDayEnd } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

	let users = $state.raw<UserView[]>([]);
	let groups = $state.raw<GroupView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let busy = $state(false);

	// Usuario que se está editando, en el mismo formulario.
	let editing = $state<UserView | null>(null);
	let showing = $state.raw<UserView | null>(null);
	let form = $state<HTMLFormElement>();
	let username = $state('');
	let password = $state('');
	let fullName = $state('');
	let email = $state('');
	let comment = $state('');
	let enabled = $state(true);
	let expires = $state('');
	let fieldErr = $state<Record<string, string>>({});

	let self = $derived(editing?.id === session.me?.id);

	async function load() {
		try {
			[users, groups] = await Promise.all([api<UserView[]>('GET', '/api/users'), api<GroupView[]>('GET', '/api/groups')]);
			loaded = true;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	function edit(u: UserView | null) {
		editing = u;
		username = u?.username ?? '';
		password = '';
		fullName = u?.full_name ?? '';
		email = u?.email ?? '';
		comment = u?.comment ?? '';
		enabled = u?.enabled ?? true;
		expires = lastDay(u?.expires_at);
		fieldErr = {};
		if (u) form?.scrollIntoView({ block: 'nearest' });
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
			const profile = { full_name: fullName, email, comment, enabled, expires_at: same ? editing?.expires_at : lastDayEnd(expires) };
			if (editing) await api('PUT', `/api/users/${editing.id}`, profile);
			else await api('POST', '/api/users', { username: username.trim(), password, ...profile });
			edit(null);
		});
	}

	function remove(u: UserView) {
		if (!confirm(t('users.confirmDelete', { name: u.username }))) return;
		act(async () => {
			await api('DELETE', `/api/users/${u.id}`);
			if (editing?.id === u.id) edit(null);
			if (showing?.id === u.id) showing = null;
		});
	}

	async function resetPassword(u: UserView) {
		const password = prompt(t('users.newPwFor', { name: u.username }));
		if (!password) return;
		await act(() => api('PUT', `/api/users/${u.id}/password`, { password }));
		// No es un campo del formulario.
		if (fieldErr.password) [error, fieldErr] = [fieldErr.password, {}];
	}

	function removeTotp(u: UserView) {
		if (confirm(t('tfa.confirmRemove', { name: u.username }))) act(() => api('DELETE', `/api/users/${u.id}/totp`));
	}

	const groupsOf = (u: UserView) => groups.filter((g) => g.members.includes(u.id));
	const rolesOf = (u: UserView) => [...new Set([...u.grants, ...groupsOf(u).flatMap((g) => g.grants)].map((g) => g.role))];
	const expired = (u: UserView) => !!u.expires_at && u.expires_at * 1000 <= Date.now();
</script>

{#snippet problem(field: string)}
	{#if fieldErr[field]}<p class="mt-1 text-sm text-red-400">{fieldErr[field]}</p>{/if}
{/snippet}

<svelte:head><title>{t('nav.users')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.users')}</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-600">{t('users.usersIntro')} <a class="link" href="/permissions">{t('nav.grants')}</a></p>
<ErrorBanner message={error} />

<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('users.user')}</th><th>{t('users.fullName')}</th><th>{t('col.state')}</th><th>{t('users.expires')}</th><th>{t('tfa.title')}</th><th>{t('users.groups')}</th><th>{t('users.roles')}</th><th>{t('nt.comment')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
		<tbody>
			{#each users as u (u.id)}
				<tr class={[(!u.enabled || expired(u)) && 'opacity-60']}>
					<td>{u.username}</td>
					<td class="whitespace-normal">{u.full_name}{#if u.email}<div class="text-xs text-slate-600">{u.email}</div>{/if}</td>
					<td>{t(!u.enabled ? 'nt.off' : expired(u) ? 'users.expired' : 'nt.on')}</td>
					<td>{u.expires_at ? formatTime(u.expires_at - 1) : t('users.never')}</td>
					<td>{t(u.two_factor ? 'common.yes' : 'common.no')}</td>
					<td class="text-sm whitespace-normal">{groupsOf(u).map((g) => g.name).join(', ') || '–'}</td>
					<td class="text-sm whitespace-normal">{rolesOf(u).join(', ') || t('users.noRoles')}</td>
					<td class="text-sm whitespace-normal">{u.comment}</td>
					<td>
						<div class="flex gap-1">
							<button type="button" class="btn btn-sm" aria-label={t('nt.editLabel', { name: u.username })} onclick={() => edit(u)}>{t('common.edit')}</button>
							<button type="button" class="btn btn-sm" aria-label={t('users.permsLabel', { name: u.username })} onclick={() => (showing = u)}>{t('users.perms')}</button>
							<button type="button" class="btn btn-sm" disabled={busy} aria-label={t('users.pwLabel', { name: u.username })} onclick={() => resetPassword(u)}>{t('login.password')}</button>
							{#if u.two_factor && u.id !== session.me?.id}<button type="button" class="btn btn-sm" disabled={busy} aria-label={t('tfa.removeLabel', { name: u.username })} onclick={() => removeTotp(u)}>{t('tfa.remove')}</button>{/if}
							{#if u.id !== session.me?.id}<button type="button" class="btn btn-sm btn-danger" disabled={busy} aria-label={t('users.deleteLabel', { name: u.username })} onclick={() => remove(u)}>{t('common.delete')}</button>{/if}
						</div>
					</td>
				</tr>
			{:else}
				<tr><td colspan="9" class="text-center text-slate-600">{error || loaded ? '–' : t('layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>

{#if showing}<UserPermissions user={showing} onclose={() => (showing = null)} />{/if}

<form class="card mt-4 grid gap-3 sm:grid-cols-3" bind:this={form} onsubmit={save}>
	<h2 class="sm:col-span-3">{editing ? t('nt.editLabel', { name: editing.username }) : t('users.new')}</h2>
	{#if !editing}
		<div>
			<label for="uname" class="mb-1 block text-sm font-medium">{t('users.user')}</label>
			<input id="uname" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={username} aria-describedby="uname-help" aria-invalid={!!fieldErr.username} />
			<p id="uname-help" class="mt-1 text-xs text-slate-600">{t('users.nameHelp')}</p>
			{@render problem('username')}
		</div>
		<div>
			<label for="upw" class="mb-1 block text-sm font-medium">{t('login.password')}</label>
			<input id="upw" class="input" type="password" required minlength="8" autocomplete="new-password" bind:value={password} aria-invalid={!!fieldErr.password} />
			{@render problem('password')}
		</div>
	{/if}
	<div>
		<label for="ufull" class="mb-1 block text-sm font-medium">{t('users.fullName')}</label>
		<input id="ufull" class="input" maxlength="100" autocomplete="off" bind:value={fullName} aria-invalid={!!fieldErr.full_name} />
		{@render problem('full_name')}
	</div>
	<div>
		<label for="umail" class="mb-1 block text-sm font-medium">{t('users.email')}</label>
		<input id="umail" class="input" autocomplete="off" bind:value={email} aria-invalid={!!fieldErr.email} />
		{@render problem('email')}
	</div>
	<div>
		<label for="ucomment" class="mb-1 block text-sm font-medium">{t('nt.comment')}</label>
		<input id="ucomment" class="input" maxlength="200" bind:value={comment} aria-invalid={!!fieldErr.comment} />
		{@render problem('comment')}
	</div>
	{#if !self}
		<div>
			<label for="uexp" class="mb-1 block text-sm font-medium">{t('users.lastDay')}</label>
			<input id="uexp" class="input" type="date" bind:value={expires} aria-describedby="uexp-help" />
			<p id="uexp-help" class="mt-1 text-xs text-slate-600">{t('users.lastDayHelp')}</p>
		</div>
		<div class="sm:col-span-3">
			<label class="flex items-center gap-2"><input type="checkbox" bind:checked={enabled} aria-describedby="uon-help" /> {t('nt.on')}</label>
			<p id="uon-help" class="mt-1 text-xs text-slate-600">{t('users.enabledHelp')}</p>
		</div>
	{/if}
	<div class="flex gap-2 sm:col-span-3">
		<button class="btn btn-primary" disabled={busy}>{t(editing ? 'common.save' : 'common.create')}</button>
		{#if editing}<button type="button" class="btn" onclick={() => edit(null)}>{t('common.cancel')}</button>{/if}
	</div>
</form>
