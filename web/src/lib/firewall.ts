import type { FirewallRule } from '#lib/api/client.ts';

type Proto = FirewallRule['proto'];

/** Servicios corrientes: cada uno añade las reglas que necesita. */
export const SERVICES: [name: string, ports: [Proto, string][]][] = [
	['SSH', [['tcp', '22']]],
	['HTTP', [['tcp', '80']]],
	['HTTPS', [['tcp', '443']]],
	['Ping', [['icmp', '']]],
	['DNS', [['udp', '53'], ['tcp', '53']]],
	['NTP', [['udp', '123']]],
	['SMTP', [['tcp', '25']]],
	['SMTP (587, 465)', [['tcp', '587'], ['tcp', '465']]],
	['IMAP', [['tcp', '143'], ['tcp', '993']]],
	['SMB', [['tcp', '445']]],
	['NFS', [['tcp', '2049']]],
	['RDP', [['tcp', '3389'], ['udp', '3389']]],
	['VNC', [['tcp', '5900-5999']]],
	['WireGuard', [['udp', '51820']]],
	['OpenVPN', [['udp', '1194']]],
	['MySQL / MariaDB', [['tcp', '3306']]],
	['PostgreSQL', [['tcp', '5432']]],
	['Redis', [['tcp', '6379']]],
	['Minecraft', [['tcp', '25565']]]
];

export function newRule(proto: Proto = 'tcp', port = '', comment = ''): FirewallRule {
	return { enabled: true, direction: 'in', action: 'accept', proto, port, source: '', dest: '', comment };
}

export function serviceRules(name: string): FirewallRule[] {
	return (SERVICES.find(([n]) => n === name)?.[1] ?? []).map(([proto, port]) => newRule(proto, port, name));
}
