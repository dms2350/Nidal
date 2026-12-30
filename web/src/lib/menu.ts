import type { Priv } from '#lib/api/client.ts';
import type { Key } from '#lib/i18n/index.svelte.ts';

/** Elemento del árbol elegido: decide qué menú sale en la segunda columna. */
export type Ctx = { kind: 'dc' } | { kind: 'node'; id: string } | { kind: 'vm'; id: string };

export type Icon =
	| 'home' | 'search' | 'notes' | 'tasks' | 'server' | 'users' | 'shield' | 'disk' | 'backup'
	| 'image' | 'net' | 'info' | 'vm' | 'console' | 'chip' | 'sliders' | 'camera' | 'history'
	| 'move' | 'lock' | 'gauge' | 'tag' | 'bell' | 'heart';

// Lo que se usa de la URL (la de `page` es de solo lectura).
type Loc = { pathname: string; searchParams: { get(k: string): string | null } };

export type Item = { href: string; label: Key; icon: Icon; need?: Priv; children?: Item[] };

/** Pestañas de la página de una VM (`?tab=`), en el orden del menú. */
export const VM_TABS = [
	['resumen', 'tab.summary', 'home'],
	['consola', 'tab.console', 'console'],
	['hardware', 'tab.hardware', 'chip'],
	['opciones', 'tab.options', 'sliders'],
	['cortafuegos', 'tab.firewall', 'shield'],
	['instantaneas', 'tab.snapshots', 'camera'],
	['copias', 'nav.backups', 'backup'],
	['historial', 'tab.history', 'history'],
	['permisos', 'nav.permissions', 'lock'],
	['migrar', 'tab.migrate', 'move']
] as const satisfies readonly (readonly [string, Key, Icon])[];

export type VmTab = (typeof VM_TABS)[number][0];

/** «Migrar» solo tiene sentido con más de un nodo y permiso para mover la VM; «Permisos», con el de gestionar usuarios. */
export function vmTabs(canMigrate: boolean, canGrant: boolean) {
	return VM_TABS.filter(([id]) => (id !== 'migrar' || canMigrate) && (id !== 'permisos' || canGrant));
}

/** `/vms/<id>` es una VM, `/nodes/<id>` o cualquier página con `?node=` es un nodo; lo demás, el centro de datos. */
export function context(url: Loc): Ctx {
	const [, kind, id] = url.pathname.split('/');
	if (kind === 'vms' && id && id !== 'new') return { kind: 'vm', id };
	if (kind === 'nodes' && id) return { kind: 'node', id };
	const node = url.searchParams.get('node');
	return node ? { kind: 'node', id: node } : { kind: 'dc' };
}

export const DC_MENU: Item[] = [
	{ href: '/', label: 'tab.summary', icon: 'home' },
	{ href: '/vms', label: 'nav.vms', icon: 'vm' },
	{ href: '/notes', label: 'nav.notes', icon: 'notes', need: 'Sys.Audit' },
	{ href: '/tasks', label: 'nav.tasks', icon: 'tasks' },
	{ href: '/nodes', label: 'nav.nodes', icon: 'server', need: 'Sys.Audit' },
	{
		href: '',
		label: 'nav.permissions',
		icon: 'lock',
		children: [
			{ href: '/users', label: 'nav.users', icon: 'users', need: 'User.Modify' },
			{ href: '/groups', label: 'users.groups', icon: 'users', need: 'User.Modify' },
			{ href: '/roles', label: 'users.roles', icon: 'tag', need: 'User.Modify' },
			{ href: '/permissions', label: 'nav.grants', icon: 'lock', need: 'User.Modify' },
			{ href: '/tokens', label: 'nav.tokens', icon: 'console' },
			{ href: '/quota', label: 'nav.quota', icon: 'gauge', need: 'Sys.Audit' }
		]
	},
	{
		href: '',
		label: 'nav.firewall',
		icon: 'shield',
		children: [
			{ href: '/firewall', label: 'nav.fwRules', icon: 'shield', need: 'Sys.Audit' },
			{ href: '/firewall-groups', label: 'nav.fwGroups', icon: 'tag', need: 'Sys.Audit' }
		]
	},
	{ href: '/network', label: 'nav.networks', icon: 'net' },
	{
		href: '',
		label: 'nav.storage',
		icon: 'disk',
		children: [
			{ href: '/stores', label: 'nav.stores', icon: 'server', need: 'Datastore.Audit' },
			{ href: '/backups', label: 'nav.backups', icon: 'backup' },
			{ href: '/images', label: 'nav.images', icon: 'image', need: 'Datastore.Audit' },
			{ href: '/storage', label: 'nav.disks', icon: 'disk', need: 'Datastore.Audit' }
		]
	},
	{ href: '/ha', label: 'nav.ha', icon: 'heart', need: 'Sys.Audit' },
	{ href: '/replicas', label: 'nav.replicas', icon: 'move', need: 'Sys.Audit' },
	{ href: '/notifications', label: 'nav.notifications', icon: 'bell', need: 'Sys.Audit' },
	{ href: '/metric-servers', label: 'nav.metricServers', icon: 'gauge', need: 'Sys.Audit' },
	{ href: '/certificate', label: 'nav.certificate', icon: 'lock', need: 'Sys.Audit' },
	{ href: '/options', label: 'nav.options', icon: 'sliders', need: 'Sys.Audit' },
	{ href: '/about', label: 'nav.about', icon: 'info' }
];

export function nodeMenu(id: string): Item[] {
	const q = `?node=${encodeURIComponent(id)}`;
	return [
		{ href: `/nodes/${encodeURIComponent(id)}`, label: 'tab.summary', icon: 'home' },
		{ href: `/vms${q}`, label: 'nav.vms', icon: 'vm' },
		{ href: `/stores${q}`, label: 'nav.stores', icon: 'server', need: 'Datastore.Audit' },
		{ href: `/images${q}`, label: 'nav.images', icon: 'image', need: 'Datastore.Audit' },
		{ href: `/storage${q}`, label: 'nav.disks', icon: 'disk', need: 'Datastore.Audit' },
		{ href: `/disks${q}`, label: 'nav.hostDisks', icon: 'gauge', need: 'Sys.Audit' },
		{ href: `/folders${q}`, label: 'nav.folders', icon: 'notes', need: 'Sys.Audit' },
		{ href: `/pci${q}`, label: 'nav.pci', icon: 'chip', need: 'Sys.Audit' },
		{ href: `/network${q}`, label: 'nav.networks', icon: 'net' },
		{ href: `/system${q}`, label: 'nav.system', icon: 'sliders', need: 'Sys.Audit' },
		{ href: `/updates${q}`, label: 'nav.updates', icon: 'history', need: 'Sys.Audit' },
		{ href: `/tasks${q}`, label: 'nav.tasks', icon: 'tasks' }
	];
}

/** Quita lo que no se puede ver y los grupos que se quedan vacíos. */
export function visible(items: Item[], can: (p: Priv) => boolean): Item[] {
	return items.flatMap((i) => {
		if (i.need && !can(i.need)) return [];
		if (!i.children) return [i];
		const children = visible(i.children, can);
		return children.length ? [{ ...i, children }] : [];
	});
}

/** Un enlace está activo si coincide la ruta o es una subpágina suya (y, si lleva `?tab=`, la pestaña; sin ella, la primera). */
export function isCurrent(href: string, url: Loc): boolean {
	const h = new URL(href, 'http://x');
	const sub = h.pathname !== '/' && url.pathname.startsWith(h.pathname + '/');
	if (h.pathname !== url.pathname && !sub) return false;
	const tab = h.searchParams.get('tab');
	return !tab || tab === (url.searchParams.get('tab') ?? 'resumen');
}
