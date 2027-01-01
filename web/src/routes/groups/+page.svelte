<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type GroupView, type UserView } from '#lib/api/client.ts';
	import Actions from '#lib/components/Actions.svelte';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let users = $state.raw<UserView[]>([]);
	let groups = $state.raw<GroupView[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);
	let newGroup = $state('');
	/** Usuario elegido para añadir a cada grupo. */
	let newMember = $state<Record<number, string>>({});

	async function load() {
		try {
			[users, groups] = await Promise.all([api<UserView[]>('GET', '/api/users'), api<GroupView[]>('GET', '/api/groups')]);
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

<svelte:head><title>{t('users.groups')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('users.groups')}</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-600">{t('users.groupsIntro')} <a class="link" href="/permissions">{t('nav.grants')}</a></p>
<ErrorBanner message={error} />
{#each groups as g (g.id)}
	<section class="card mt-3" aria-labelledby="g-{g.id}">
		<div class="flex flex-wrap items-center gap-x-3 gap-y-2">
			<h2 id="g-{g.id}">{g.name}</h2>
			<span class="text-sm text-slate-600">{t('users.role')}: {[...new Set(g.grants.map((x) => x.role))].join(', ') || '–'}</span>
			<div class="ml-auto"><Actions of={g.name} items={[{ icon: 'trash', label: t('common.delete'), name: t('users.deleteGroupBtn', { name: g.name }), danger: true, disabled: busy, run: () => removeGroup(g) }]} /></div>
		</div>
		<ul class="mt-2 flex flex-wrap gap-3 text-sm">
			{#each users.filter((u) => g.members.includes(u.id)) as u (u.id)}
				<li class="flex items-center">
					{u.username}
					<Actions of={u.username} items={[{ icon: 'close', label: t('users.remove'), name: t('users.removeMember', { name: u.username, group: g.name }), disabled: busy, run: () => act(() => api('DELETE', `/api/groups/${g.id}/members/${u.id}`)) }]} />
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
	</section>
{/each}

<form class="card mt-3 flex max-w-2xl flex-wrap items-end gap-3" onsubmit={createGroup} aria-labelledby="new-group-h">
	<h2 id="new-group-h" class="w-full">{t('users.newGroup')}</h2>
	<div>
		<label for="new-group" class="block text-sm">{t('col.name')}</label>
		<input id="new-group" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={newGroup} />
	</div>
	<button class="btn btn-primary" disabled={busy}>{t('common.create')}</button>
</form>

