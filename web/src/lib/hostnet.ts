import type { NetIface } from '#lib/api/client.ts';

export type NetKind = NetIface['kind'];

/** Una interfaz con todos sus campos: la API puede no mandar los vacíos. */
export type Iface = Required<Omit<NetIface, 'bond_mode' | 'hash_policy' | 'vlan' | 'parent' | 'mtu'>> & {
	bond_mode: string | null;
	hash_policy: string | null;
	vlan: number | null;
	parent: string | null;
	mtu: number | null;
};

export const full = (i: Partial<NetIface> & Pick<NetIface, 'name' | 'kind'>): Iface => ({
	name: i.name,
	kind: i.kind,
	dhcp: i.dhcp ?? false,
	addresses: [...(i.addresses ?? [])],
	gateways: [...(i.gateways ?? [])],
	dns: [...(i.dns ?? [])],
	ports: [...(i.ports ?? [])],
	bond_mode: i.bond_mode ?? null,
	hash_policy: i.hash_policy ?? null,
	vlan: i.vlan ?? null,
	parent: i.parent ?? null,
	mtu: i.mtu ?? null,
	comment: i.comment ?? ''
});

export const BOND_MODES = ['active-backup', '802.3ad', 'balance-rr', 'balance-xor', 'broadcast', 'balance-tlb', 'balance-alb'];
export const HASHES = ['layer2', 'layer2+3', 'layer3+4'];
/** Los modos que reparten por el contenido. */
export const usesHash = (mode: string | null) => mode === '802.3ad' || mode === 'balance-xor';

const PREFIX = { nic: 'eth', bridge: 'br', bond: 'bond', vlan: 'vlan' };

/** El primer nombre libre: br0, br1… */
export function freeName(kind: NetKind, all: Pick<Iface, 'name'>[]): string {
	for (let n = 0; ; n++) if (!all.some((i) => i.name === PREFIX[kind] + n)) return PREFIX[kind] + n;
}

/** Texto de un campo con varias direcciones, separadas por espacios, comas o líneas. */
export const words = (s: string) => s.split(/[\s,]+/).filter(Boolean);

/** Quita una interfaz y lo que la nombraba; las VLAN que iban sobre ella, también. */
export function without(all: Iface[], name: string): Iface[] {
	const gone = all.filter((i) => i.parent === name).map((i) => i.name);
	const rest = all.filter((i) => i.name !== name).map((i) => ({ ...i, ports: i.ports.filter((p) => p !== name) }));
	return gone.reduce(without, rest);
}

const bare = (a: string) => a.split('/')[0].toLowerCase();

/**
 * Adónde habrá que entrar después de un cambio: `null` si la dirección de ahora no se pierde; si se pierde, las nuevas que se
 * saben (con DHCP no se sabe ninguna). Con un nombre en vez de una IP no se puede saber y no se dice nada.
 */
export function newHosts(hostname: string, before: Iface[], after: Iface[], live: { name: string; addresses: string[] }[]): string[] | null {
	const host = hostname.replace(/^\[|\]$/g, '').toLowerCase();
	if (!/^[\d.]+$|:/.test(host)) return null;
	const fixed = after.flatMap((i) => i.addresses.map(bare));
	if (fixed.includes(host)) return null;
	const holder = live.find((l) => l.addresses.some((a) => bare(a) === host))?.name;
	// Ni es de este equipo (se entra por otro sitio) ni se puede saber.
	if (!holder) return null;
	const dhcp = (all: Iface[]) => all.some((i) => i.name === holder && i.dhcp);
	return dhcp(before) && dhcp(after) ? null : fixed;
}

/** Dirección de una página en otro equipo, con el mismo puerto. */
export function urlAt(ip: string, port: string, path: string): string {
	return `https://${ip.includes(':') ? `[${ip}]` : ip}${port ? `:${port}` : ''}${path}`;
}
