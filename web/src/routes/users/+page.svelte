<script lang="ts">
	import { t, type Key } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, errorText, type GrantView, type GroupView, type Instance, type Priv, type RoleView, type UserView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';


	let users = $state<UserView[]>([]);
	let groups = $state<GroupView[]>([]);
	let roles = $state<RoleView[]>([]);
	let vms = $state<Instance[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);

	let newName = $state('');
	let newPassword = $state('');
	let newGroup = $state('');
	/** Usuario elegido para añadir a cada grupo. */
	let newMember = $state<Record<number, string>>({});
	/** Formulario de permiso por usuario o grupo (su ruta en la API): rol y VM ('' = todo el nodo). */
	let grantRole = $state<Record<string, string>>({});
	let grantVm = $state<Record<string, string>>({});

	/** Formulario de rol propio: `editing` es el rol que se cambia, o `null` si es nuevo. */
	let editing = $state<string | null>(null);
	let roleName = $state('');
	let rolePrivs = $state<Priv[]>([]);
	const allPrivs = $derived(
		(roles.find((r) => r.role === 'Administrator')?.privileges ?? []).filter((p) => p !== 'User.Modify')
	);

	/** Qué permite un rol: su descripción si es predefinido o sus privilegios si es propio. */
	function allows(role: string): string {
		const r = roles.find((x) => x.role === role);
		return !r || r.builtin ? t(`role.${role}` as Key) : r.privileges.join(', ');
	}

	async function load() {
		try {
			[users, groups, roles, vms] = await Promise.all([
				api<UserView[]>('GET', '/api/users'),
				api<GroupView[]>('GET', '/api/groups'),
				api<RoleView[]>('GET', '/api/roles'),
				api<Instance[]>('GET', '/api/instances')
			]);
			error = null;
		} catch (e) {
			error = errorText(e);
		}
	}
	onMount(load);

	async function act(f: () => Promise<unknown>) {
		busy = true;
		error = null;
		try {
			await f();
			await load();
		} catch (e) {
			error = errorText(e);
		}
		busy = false;
	}

	function create(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			await api('POST', '/api/users', { username: newName.trim(), password: newPassword });
			newName = newPassword = '';
		});
	}

	function editRole(r: RoleView | null) {
		editing = r?.role ?? null;
		roleName = r?.role ?? '';
		rolePrivs = r ? [...r.privileges] : [];
	}

	function saveRole(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			if (editing) await api('PUT', `/api/roles/${editing}`, { privileges: rolePrivs });
			else await api('POST', '/api/roles', { role: roleName.trim(), privileges: rolePrivs });
			editRole(null);
		});
	}

	function removeRole(r: RoleView) {
		if (!confirm(t('users.confirmDeleteRole', { role: r.role }))) return;
		act(async () => {
			await api('DELETE', `/api/roles/${r.role}`);
			if (editing === r.role) editRole(null);
		});
	}

	function remove(u: UserView) {
		if (!confirm(t('users.confirmDelete', { name: u.username }))) return;
		act(() => api('DELETE', `/api/users/${u.id}`));
	}

	function resetPassword(u: UserView) {
		const password = prompt(t('users.newPwFor', { name: u.username }));
		if (!password) return;
		act(() => api('PUT', `/api/users/${u.id}/password`, { password }));
	}

	function addGrant(e: SubmitEvent, base: string) {
		e.preventDefault();
		const role = grantRole[base] ?? 'VMUser';
		const vm = grantVm[base] || null;
		act(() => api('POST', `${base}/grants`, { role, vm }));
	}

	function createGroup(e: SubmitEvent) {
		e.preventDefault();
		act(async () => {
			await api('POST', '/api/groups', { name: newGroup.trim() });
			newGroup = '';
		});
	}

	function removeGroup(g: GroupView) {
		if (!confirm(t('users.confirmDeleteGroup', { name: g.name }))) return;
		act(() => api('DELETE', `/api/groups/${g.id}`));
	}

	function addMember(e: SubmitEvent, g: GroupView) {
		e.preventDefault();
		act(async () => {
			await api('PUT', `/api/groups/${g.id}/members/${newMember[g.id]}`);
			newMember[g.id] = '';
		});
	}
</script>

<svelte:head><title>{t('nav.users')} · Nidal</title></svelte:head>

<!-- Roles de un usuario o de un grupo; `userId` solo con un usuario. -->
{#snippet grantsOf(base: string, name: string, grants: GrantView[], empty: string, userId?: string)}
	<div class="table-wrap mt-2">
		<table>
			<thead><tr><th>{t('users.role')}</th><th>{t('users.where')}</th><th>{t('users.allows')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				{#each grants as g (g.id)}
					<tr>
						<td>{g.role}</td>
						<td>{g.vm_id ? `VM ${g.vm_name ?? g.vm_id}` : t('users.wholeNode')}</td>
						<td class="text-sm">{allows(g.role)}</td>
						<td class="text-right">
							{#if !(userId === session.me?.id && g.role === 'Administrator' && !g.vm_id)}
								<button type="button" class="btn btn-sm" disabled={busy} onclick={() => act(() => api('DELETE', `${base}/grants/${g.id}`))} aria-label={t('users.removeRole', { role: g.role, name })}>{t('users.remove')}</button>
							{/if}
						</td>
					</tr>
				{:else}
					<tr><td colspan="4">{empty}</td></tr>
				{/each}
			</tbody>
		</table>
	</div>
	<form class="mt-3 flex flex-wrap items-end gap-3" onsubmit={(e) => addGrant(e, base)}>
		<div>
			<label for="role-{base}" class="block text-sm">{t('users.role')}</label>
			<select id="role-{base}" class="input" value={grantRole[base] ?? 'VMUser'} onchange={(e) => (grantRole[base] = e.currentTarget.value)}>
				{#each roles.filter((r) => userId || r.role !== 'Administrator') as r (r.role)}<option value={r.role}>{r.role}</option>{/each}
			</select>
		</div>
		<div>
			<label for="vm-{base}" class="block text-sm">{t('users.where')}</label>
			<select id="vm-{base}" class="input" value={grantVm[base] ?? ''} onchange={(e) => (grantVm[base] = e.currentTarget.value)}>
				<option value="">{t('users.wholeNode')}</option>
				{#each vms as v (v.id)}<option value={v.id}>VM {v.name}</option>{/each}
			</select>
		</div>
		<button class="btn" disabled={busy}>{t('users.addRole')}</button>
	</form>
{/snippet}

<h1 class="mb-4">{t('nav.users')}</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-600">
	{t('users.intro')}
</p>
<ErrorBanner message={error} />

{#each users as u (u.id)}
	<section class="card mt-3" aria-labelledby="u-{u.id}">
		<div class="flex flex-wrap items-baseline gap-x-3 gap-y-2">
			<h2 id="u-{u.id}">{u.username}</h2>
			<span class="text-sm text-slate-600">{t('users.since', { time: formatTime(u.created_at) })}</span>
			<span class="ml-auto flex gap-2">
				<button type="button" class="btn btn-sm" disabled={busy} onclick={() => resetPassword(u)}>{t('account.changePw')}</button>
				{#if u.id !== session.me?.id}
					<button type="button" class="btn btn-sm btn-danger" disabled={busy} onclick={() => remove(u)}>{t('common.delete')}</button>
				{/if}
			</span>
		</div>
		{#if groups.some((g) => g.members.includes(u.id))}
			<p class="mt-2 text-sm">{t('users.inGroups', { groups: groups.filter((g) => g.members.includes(u.id)).map((g) => g.name).join(', ') })}</p>
		{/if}
		{@render grantsOf(`/api/users/${u.id}`, u.username, u.grants, groups.some((g) => g.members.includes(u.id)) ? t('users.noOwnRoles') : t('users.noRoles'), u.id)}
	</section>
{/each}

<form class="card mt-6 flex max-w-2xl flex-wrap items-end gap-3" onsubmit={create} aria-labelledby="new-h">
	<h2 id="new-h" class="w-full">{t('users.new')}</h2>
	<div>
		<label for="new-name" class="block text-sm">{t('col.name')}</label>
		<input id="new-name" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={newName} aria-describedby="new-help" />
	</div>
	<div>
		<label for="new-pw" class="block text-sm">{t('login.password')}</label>
		<input id="new-pw" class="input" type="password" required minlength="8" autocomplete="new-password" bind:value={newPassword} />
	</div>
	<button class="btn btn-primary" disabled={busy}>{t('common.create')}</button>
	<p id="new-help" class="w-full text-sm text-slate-600">{t('users.nameHelp')}</p>
</form>

<h2 class="mt-8">{t('users.groups')}</h2>
<p class="mt-1 max-w-3xl text-sm text-slate-600">{t('users.groupsIntro')}</p>
{#each groups as g (g.id)}
	<section class="card mt-3" aria-labelledby="g-{g.id}">
		<div class="flex flex-wrap items-baseline gap-x-3 gap-y-2">
			<h3 id="g-{g.id}" class="font-semibold">{g.name}</h3>
			<button type="button" class="btn btn-sm btn-danger ml-auto" disabled={busy} onclick={() => removeGroup(g)} aria-label={t('users.deleteGroupBtn', { name: g.name })}>{t('common.delete')}</button>
		</div>
		<ul class="mt-2 flex flex-wrap gap-3 text-sm">
			{#each users.filter((u) => g.members.includes(u.id)) as u (u.id)}
				<li class="flex items-center gap-2">
					{u.username}
					<button type="button" class="btn btn-sm" disabled={busy} onclick={() => act(() => api('DELETE', `/api/groups/${g.id}/members/${u.id}`))} aria-label={t('users.removeMember', { name: u.username, group: g.name })}>{t('users.remove')}</button>
				</li>
			{:else}
				<li>{t('users.noMembers')}</li>
			{/each}
		</ul>
		{#if users.some((u) => !g.members.includes(u.id))}
			<form class="mt-3 flex flex-wrap items-end gap-3" onsubmit={(e) => addMember(e, g)}>
				<div>
					<label for="member-{g.id}" class="block text-sm">{t('users.user')}</label>
					<select id="member-{g.id}" class="input" required value={newMember[g.id] ?? ''} onchange={(e) => (newMember[g.id] = e.currentTarget.value)}>
						<option value="" disabled>{t('users.chooseUser')}</option>
						{#each users.filter((u) => !g.members.includes(u.id)) as u (u.id)}<option value={u.id}>{u.username}</option>{/each}
					</select>
				</div>
				<button class="btn" disabled={busy}>{t('users.addMember')}</button>
			</form>
		{/if}
		{@render grantsOf(`/api/groups/${g.id}`, g.name, g.grants, t('users.groupNoRoles'))}
	</section>
{/each}

<form class="card mt-3 flex max-w-2xl flex-wrap items-end gap-3" onsubmit={createGroup} aria-labelledby="new-group-h">
	<h3 id="new-group-h" class="w-full font-semibold">{t('users.newGroup')}</h3>
	<div>
		<label for="new-group" class="block text-sm">{t('col.name')}</label>
		<input id="new-group" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={newGroup} />
	</div>
	<button class="btn btn-primary" disabled={busy}>{t('common.create')}</button>
</form>

<section class="card mt-6" aria-labelledby="roles-h">
	<h2 id="roles-h">{t('users.roles')}</h2>
	<div class="table-wrap mt-2">
		<table>
			<thead><tr><th>{t('users.role')}</th><th>{t('users.privileges')}</th><th><span class="sr-only">{t('col.actions')}</span></th></tr></thead>
			<tbody>
				{#each roles as r (r.role)}
					<tr><td>{r.role}</td><td class="text-sm">{r.role === 'Administrator' ? t('users.all') : r.privileges.join(', ')}</td>
						<td class="text-right">
							{#if !r.builtin}
								<span class="flex justify-end gap-2">
									<a class="btn btn-sm" href="#role-h" onclick={() => editRole(r)} aria-label={t('users.editRoleBtn', { role: r.role })}>{t('common.edit')}</a>
									<button type="button" class="btn btn-sm btn-danger" disabled={busy} onclick={() => removeRole(r)} aria-label={t('users.deleteRoleBtn', { role: r.role })}>{t('common.delete')}</button>
								</span>
							{/if}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
	<p class="mt-2 text-sm text-slate-600">{t('users.globalOnly')}</p>
</section>

<form class="card mt-6 max-w-3xl" onsubmit={saveRole} aria-labelledby="role-h">
	<h2 id="role-h">{editing ? t('users.editRole', { role: editing }) : t('users.newRole')}</h2>
	{#if !editing}
		<label for="role-name" class="mt-2 block text-sm">{t('col.name')}</label>
		<input id="role-name" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={roleName} aria-describedby="role-help" />
	{/if}
	<fieldset class="mt-3">
		<legend class="text-sm">{t('users.privileges')}</legend>
		{#each allPrivs as p (p)}
			<label class="mt-1 flex items-baseline gap-2 text-sm"><input type="checkbox" bind:group={rolePrivs} value={p} /> <span><strong>{p}</strong>: {t(`priv.${p}` as Key)}</span></label>
		{/each}
	</fieldset>
	<p id="role-help" class="mt-2 text-sm text-slate-600">{t('users.roleHelp')}</p>
	<div class="mt-3 flex gap-2">
		<button class="btn btn-primary" disabled={busy || rolePrivs.length === 0}>{editing ? t('common.save') : t('common.create')}</button>
		{#if editing}<button type="button" class="btn" disabled={busy} onclick={() => editRole(null)}>{t('common.cancel')}</button>{/if}
	</div>
</form>
