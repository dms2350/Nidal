<script lang="ts">
	import { onMount } from 'svelte';
	import { api, errorText, type Instance, type Role, type RoleView, type UserView } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { formatTime } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';

	const ROLE_HELP: Record<Role, string> = {
		Administrator: 'todo, también gestionar usuarios',
		VMAdmin: 'crear, configurar y borrar VMs, instantáneas y copias',
		VMUser: 'ver las VMs, abrir la consola, encender y apagar, y hacer copias',
		Auditor: 'ver todo sin cambiar nada',
		DatastoreAdmin: 'subir, importar y borrar imágenes, ISOs y copias'
	};

	let users = $state<UserView[]>([]);
	let roles = $state<RoleView[]>([]);
	let vms = $state<Instance[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);

	let newName = $state('');
	let newPassword = $state('');
	/** Formulario de permiso abierto por usuario: rol y VM ('' = todo el nodo). */
	let grantRole = $state<Record<string, Role>>({});
	let grantVm = $state<Record<string, string>>({});

	async function load() {
		try {
			[users, roles, vms] = await Promise.all([
				api<UserView[]>('GET', '/api/users'),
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

	function remove(u: UserView) {
		if (!confirm(`¿Borrar el usuario ${u.username}? Se cierran sus sesiones y se revocan sus tokens.`)) return;
		act(() => api('DELETE', `/api/users/${u.id}`));
	}

	function resetPassword(u: UserView) {
		const password = prompt(`Contraseña nueva para ${u.username} (al menos 8 caracteres):`);
		if (!password) return;
		act(() => api('PUT', `/api/users/${u.id}/password`, { password }));
	}

	function addGrant(e: SubmitEvent, u: UserView) {
		e.preventDefault();
		const role = grantRole[u.id] ?? 'VMUser';
		const vm = grantVm[u.id] || null;
		act(() => api('POST', `/api/users/${u.id}/grants`, { role, vm }));
	}

	function removeGrant(u: UserView, id: number) {
		act(() => api('DELETE', `/api/users/${u.id}/grants/${id}`));
	}
</script>

<svelte:head><title>Usuarios · Nidal</title></svelte:head>

<h1 class="mb-4">Usuarios</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-600">
	Cada usuario recibe roles para todo el nodo o para una VM concreta, como en Proxmox. Lo que se asigna para todo el nodo vale también para las VMs que se creen después. Un usuario sin roles puede entrar pero no ve nada.
</p>
<ErrorBanner message={error} />

{#each users as u (u.id)}
	<section class="card mt-3" aria-labelledby="u-{u.id}">
		<div class="flex flex-wrap items-baseline gap-x-3 gap-y-2">
			<h2 id="u-{u.id}">{u.username}</h2>
			<span class="text-sm text-slate-600">desde {formatTime(u.created_at)}</span>
			<span class="ml-auto flex gap-2">
				<button type="button" class="btn btn-sm" disabled={busy} onclick={() => resetPassword(u)}>Cambiar contraseña</button>
				{#if u.id !== session.me?.id}
					<button type="button" class="btn btn-sm btn-danger" disabled={busy} onclick={() => remove(u)}>Borrar</button>
				{/if}
			</span>
		</div>
		<div class="table-wrap mt-2">
			<table>
				<thead><tr><th>Rol</th><th>Dónde</th><th>Qué permite</th><th><span class="sr-only">Acciones</span></th></tr></thead>
				<tbody>
					{#each u.grants as g (g.id)}
						<tr>
							<td>{g.role}</td>
							<td>{g.vm_id ? `VM ${g.vm_name ?? g.vm_id}` : 'Todo el nodo'}</td>
							<td class="text-sm">{ROLE_HELP[g.role]}</td>
							<td class="text-right">
								{#if !(u.id === session.me?.id && g.role === 'Administrator' && !g.vm_id)}
									<button type="button" class="btn btn-sm" disabled={busy} onclick={() => removeGrant(u, g.id)} aria-label="Quitar {g.role} de {u.username}">Quitar</button>
								{/if}
							</td>
						</tr>
					{:else}
						<tr><td colspan="4">Sin roles: puede entrar, pero no ve nada.</td></tr>
					{/each}
				</tbody>
			</table>
		</div>
		<form class="mt-3 flex flex-wrap items-end gap-3" onsubmit={(e) => addGrant(e, u)}>
			<div>
				<label for="role-{u.id}" class="block text-sm">Rol</label>
				<select id="role-{u.id}" class="input" value={grantRole[u.id] ?? 'VMUser'} onchange={(e) => (grantRole[u.id] = e.currentTarget.value as Role)}>
					{#each roles as r (r.role)}<option value={r.role}>{r.role}</option>{/each}
				</select>
			</div>
			<div>
				<label for="vm-{u.id}" class="block text-sm">Dónde</label>
				<select id="vm-{u.id}" class="input" value={grantVm[u.id] ?? ''} onchange={(e) => (grantVm[u.id] = e.currentTarget.value)}>
					<option value="">Todo el nodo</option>
					{#each vms as v (v.id)}<option value={v.id}>VM {v.name}</option>{/each}
				</select>
			</div>
			<button class="btn" disabled={busy}>Añadir rol</button>
		</form>
	</section>
{/each}

<form class="card mt-6 flex max-w-2xl flex-wrap items-end gap-3" onsubmit={create} aria-labelledby="new-h">
	<h2 id="new-h" class="w-full">Nuevo usuario</h2>
	<div>
		<label for="new-name" class="block text-sm">Nombre</label>
		<input id="new-name" class="input" required maxlength="32" pattern="[A-Za-z0-9._\-]+" autocomplete="off" bind:value={newName} aria-describedby="new-help" />
	</div>
	<div>
		<label for="new-pw" class="block text-sm">Contraseña</label>
		<input id="new-pw" class="input" type="password" required minlength="8" autocomplete="new-password" bind:value={newPassword} />
	</div>
	<button class="btn btn-primary" disabled={busy}>Crear</button>
	<p id="new-help" class="w-full text-sm text-slate-600">Letras, números, punto, guion y guion bajo. Después dale un rol.</p>
</form>

<section class="card mt-6" aria-labelledby="roles-h">
	<h2 id="roles-h">Roles</h2>
	<div class="table-wrap mt-2">
		<table>
			<thead><tr><th>Rol</th><th>Privilegios</th></tr></thead>
			<tbody>
				{#each roles as r (r.role)}
					<tr><td>{r.role}</td><td class="text-sm">{r.role === 'Administrator' ? 'Todos' : r.privileges.join(', ')}</td></tr>
				{/each}
			</tbody>
		</table>
	</div>
	<p class="mt-2 text-sm text-slate-600">Los privilegios Sys, User y Datastore solo cuentan si el rol se asigna para todo el nodo.</p>
</section>
